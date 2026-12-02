use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::config::{AppConfig, ConfigError, PersistedState, load_state, save_config, save_state};
use crate::model::{
    EngineCommand, EngineEvent, EngineSnapshot, EventLevel, IpFamily, NodeRecord, NodeStatus,
    ProbeMetrics, SubnetRecord, is_public_ip, subnet_prefix,
};
use crate::platform::{PlatformBackend, PlatformError};
use crate::probe::{ProbeConfig, probe_tcp_endpoint_cancellable, sleep_cancellable};

const MAX_EVENTS: usize = 200;
const COMMAND_WAIT_SLICE: Duration = Duration::from_millis(100);
const REPROBE_DELAY: Duration = Duration::from_millis(400);
const REPROBE_STALE_MINUTES: i64 = 10;
const PROBE_CONCURRENCY: usize = 8;
const SUBNET_ESCALATION_THRESHOLD: usize = 3;
const NETWORK_RESTART_COOLDOWN: Duration = Duration::from_secs(5);
const DEFAULT_BASELINE_MS: f64 = 30.0;
const MIN_LATENCY_THRESHOLD_MS: f64 = 20.0;
const MAX_LATENCY_THRESHOLD_MS: f64 = 2000.0;
const TARGET_CDN_PORT: u16 = 443;

/// Errors returned by engine startup or command dispatch.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("engine command channel is closed")]
    ChannelClosed,
    #[error("platform error: {0}")]
    Platform(#[from] PlatformError),
    #[error("configuration error: {0}")]
    Config(#[from] ConfigError),
}

/// Startup options for the headless optimizer engine.
#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub config: AppConfig,
    pub config_dir: PathBuf,
    pub dry_run: bool,
}

/// Handle to a running headless optimizer engine thread.
///
/// Dropping `EngineHandle` signals shutdown and waits for the worker thread to exit
/// so session firewall rules are always released.
pub struct EngineHandle {
    command_tx: mpsc::Sender<EngineCommand>,
    snapshot: Arc<RwLock<EngineSnapshot>>,
    cancel: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl EngineHandle {
    /// Returns the latest immutable snapshot of engine state.
    pub fn snapshot(&self) -> EngineSnapshot {
        self.snapshot
            .read()
            .expect("engine snapshot lock poisoned")
            .clone()
    }

    /// Sends a control command to the running engine.
    pub fn send(&self, cmd: EngineCommand) -> Result<(), EngineError> {
        if matches!(cmd, EngineCommand::Shutdown) {
            self.cancel.store(true, Ordering::SeqCst);
        }
        self.command_tx
            .send(cmd)
            .map_err(|_| EngineError::ChannelClosed)
    }

    /// Returns a cloned command sender for signal handlers or auxiliary controllers.
    pub fn command_sender(&self) -> mpsc::Sender<EngineCommand> {
        self.command_tx.clone()
    }

    /// Returns the shared cancellation flag for signal handlers and frontends.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Returns `true` once engine shutdown has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Requests engine shutdown and waits for the engine thread to finish cleanup.
    pub fn shutdown(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        let _ = self.command_tx.send(EngineCommand::Shutdown);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawns the headless route optimizer engine on a dedicated worker thread.
pub fn spawn_engine(
    options: EngineOptions,
    platform: PlatformBackend,
) -> Result<EngineHandle, EngineError> {
    spawn_engine_with_prober(options, platform, probe_tcp_endpoint_cancellable)
}

/// Spawns the headless route optimizer engine with a custom probe function.
pub fn spawn_engine_with_prober<F>(
    options: EngineOptions,
    platform: PlatformBackend,
    prober: F,
) -> Result<EngineHandle, EngineError>
where
    F: Fn(IpAddr, u16, &ProbeConfig, &AtomicBool) -> ProbeMetrics + Send + Sync + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let mut state = EngineState::initialize(options, platform, Arc::clone(&cancel), prober);
    let initial_snapshot = state.build_snapshot(true);

    let snapshot = Arc::new(RwLock::new(initial_snapshot));
    let worker_snapshot = Arc::clone(&snapshot);
    let worker_cancel = Arc::clone(&cancel);
    let (command_tx, command_rx) = mpsc::channel();

    let join_handle = thread::Builder::new()
        .name("dro-engine".to_string())
        .spawn(move || {
            state.run(command_rx, &worker_snapshot);
            state.finish(&worker_snapshot);
        })
        .map_err(|err| EngineError::Platform(PlatformError::Io(err)))?;

    Ok(EngineHandle {
        command_tx,
        snapshot,
        cancel: worker_cancel,
        join_handle: Some(join_handle),
    })
}

struct EngineState<F> {
    config: AppConfig,
    config_dir: PathBuf,
    dry_run: bool,
    auto_block: bool,
    platform: PlatformBackend,
    blocker_active: bool,
    blocker_scoped_path: Option<PathBuf>,
    applied_ips: HashSet<IpAddr>,
    applied_subnets: HashSet<String>,
    douyin_pids: Vec<u32>,
    douyin_path: Option<PathBuf>,
    nodes: HashMap<IpAddr, NodeRecord>,
    subnets: HashMap<String, SubnetRecord>,
    events: Vec<EngineEvent>,
    known_sockets: HashSet<(u32, u16, IpAddr)>,
    last_restart_by_subnet: HashMap<String, Instant>,
    last_monitor_error: Option<String>,
    cancel: Arc<AtomicBool>,
    prober: F,
}

impl<F> EngineState<F>
where
    F: Fn(IpAddr, u16, &ProbeConfig, &AtomicBool) -> ProbeMetrics + Send + Sync + 'static,
{
    fn initialize(
        options: EngineOptions,
        platform: PlatformBackend,
        cancel: Arc<AtomicBool>,
        prober: F,
    ) -> Self {
        let mut state = Self {
            auto_block: options.config.auto_block,
            douyin_path: options.config.douyin_path.clone(),
            config: options.config,
            config_dir: options.config_dir,
            dry_run: options.dry_run,
            platform,
            blocker_active: false,
            blocker_scoped_path: None,
            applied_ips: HashSet::new(),
            applied_subnets: HashSet::new(),
            douyin_pids: Vec::new(),
            nodes: HashMap::new(),
            subnets: HashMap::new(),
            events: Vec::new(),
            known_sockets: HashSet::new(),
            last_restart_by_subnet: HashMap::new(),
            last_monitor_error: None,
            cancel,
            prober,
        };

        state.load_persisted_state();
        state.resolve_initial_executable();
        state.initialize_blocker_if_needed();

        let now = Utc::now();
        let expired_any = state.expire_stale(now, false);
        state.restore_active_rules(now);
        if expired_any {
            state.persist_state();
        }

        state
    }

    fn load_persisted_state(&mut self) {
        let persisted = match load_state(&self.config_dir) {
            Ok(loaded) => loaded,
            Err(err) => {
                self.push_event(
                    EventLevel::Warn,
                    format!("Failed to load saved state ({err}); starting with empty history"),
                );
                PersistedState::default()
            }
        };

        for mut node in persisted.nodes {
            node.ip = node.ip.to_canonical();
            node.family = IpFamily::from_ip(node.ip);
            node.subnet = subnet_prefix(node.ip);
            node.active_connections = 0;
            self.nodes.insert(node.ip, node);
        }
        for subnet in persisted.subnets {
            self.subnets.insert(subnet.prefix.clone(), subnet);
        }
    }

    fn resolve_initial_executable(&mut self) {
        let configured_override = self.douyin_path.clone();
        match self
            .platform
            .monitor
            .find_target_executable(&self.config.target_process, self.douyin_path.as_deref())
        {
            Ok(Some(path)) => {
                self.douyin_path = Some(path.clone());
                self.push_event(
                    EventLevel::Info,
                    format!("Resolved target executable: {}", path.display()),
                );
            }
            Ok(None) => {
                if let Some(invalid_path) = configured_override {
                    self.douyin_path = None;
                    self.push_event(
                        EventLevel::Warn,
                        format!(
                            "Configured target executable {} was not found; will auto-discover when '{}' starts",
                            invalid_path.display(),
                            self.config.target_process
                        ),
                    );
                }
            }
            Err(_) => {}
        }
    }

    fn initialize_blocker_if_needed(&mut self) {
        if self.dry_run {
            return;
        }

        match self
            .platform
            .blocker
            .initialize(self.douyin_path.as_deref())
        {
            Ok(()) => {
                self.blocker_active = true;
                self.blocker_scoped_path = self.douyin_path.clone();
            }
            Err(PlatformError::PermissionDenied(reason)) => {
                self.blocker_active = false;
                self.platform.info.is_elevated = false;
                self.push_event(
                    EventLevel::Warn,
                    format!(
                        "Administrator/sudo privileges required to manage firewall rules ({reason}); continuing in observe-only mode"
                    ),
                );
            }
            Err(PlatformError::Unsupported(reason)) => {
                self.blocker_active = false;
                self.push_event(
                    EventLevel::Warn,
                    format!(
                        "Firewall blocking is unsupported on this platform ({reason}); continuing in observe-only mode"
                    ),
                );
            }
            Err(err) => {
                self.blocker_active = false;
                self.push_event(
                    EventLevel::Error,
                    format!(
                        "Failed to initialize firewall backend ({err}); continuing in observe-only mode"
                    ),
                );
            }
        }
    }

    fn restore_active_rules(&mut self, now: DateTime<Utc>) {
        if !self.auto_block || self.dry_run || !self.blocker_active {
            return;
        }

        let mut ips_to_restore: Vec<IpAddr> = self
            .nodes
            .values()
            .filter(|node| {
                node.status == NodeStatus::Blocked
                    && node.blocked_until.is_some_and(|until| until > now)
                    && (self.config.enable_ipv6 || node.family == IpFamily::V4)
                    && !self.applied_ips.contains(&node.ip)
            })
            .map(|node| node.ip)
            .collect();
        ips_to_restore.sort_unstable();

        let mut restored_ips = 0usize;
        for ip in ips_to_restore {
            match self.platform.blocker.block_ip(ip) {
                Ok(()) => {
                    self.applied_ips.insert(ip);
                    restored_ips += 1;
                }
                Err(err) => self.push_event(
                    EventLevel::Warn,
                    format!("Failed to restore IP block for {ip}: {err}"),
                ),
            }
        }

        let mut restored_subnets = 0usize;
        if self.config.subnet_quarantine
            && self
                .platform
                .blocker
                .capabilities()
                .supports_subnet_blocking
        {
            let mut prefixes_to_restore: Vec<String> = self
                .subnets
                .values()
                .filter(|subnet| {
                    subnet.quarantined
                        && subnet.quarantined_until.is_some_and(|until| until > now)
                        && (self.config.enable_ipv6 || subnet.family == IpFamily::V4)
                        && !self.applied_subnets.contains(&subnet.prefix)
                })
                .map(|subnet| subnet.prefix.clone())
                .collect();
            prefixes_to_restore.sort();

            for prefix in prefixes_to_restore {
                match self.platform.blocker.block_subnet(&prefix) {
                    Ok(()) => {
                        self.applied_subnets.insert(prefix);
                        restored_subnets += 1;
                    }
                    Err(err) => self.push_event(
                        EventLevel::Warn,
                        format!("Failed to restore subnet quarantine for {prefix}: {err}"),
                    ),
                }
            }
        }

        if restored_ips > 0 || restored_subnets > 0 {
            self.push_event(
                EventLevel::Info,
                format!(
                    "Restored {restored_ips} blocked node(s) and {restored_subnets} quarantined subnet(s)"
                ),
            );
        }
    }

    fn run(
        &mut self,
        command_rx: mpsc::Receiver<EngineCommand>,
        snapshot_lock: &Arc<RwLock<EngineSnapshot>>,
    ) {
        let mut next_poll_at = Instant::now();

        loop {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }

            let now_instant = Instant::now();
            if now_instant >= next_poll_at {
                self.poll_once();
                if self.cancel.load(Ordering::SeqCst) {
                    break;
                }
                self.publish_snapshot(snapshot_lock, true);
                let poll_interval = Duration::from_millis(self.config.poll_interval_ms.max(10));
                next_poll_at = Instant::now() + poll_interval;
                continue;
            }

            let wait = next_poll_at
                .saturating_duration_since(now_instant)
                .min(COMMAND_WAIT_SLICE);

            match command_rx.recv_timeout(wait) {
                Ok(cmd) => {
                    let should_stop = self.handle_command(cmd);
                    if should_stop || self.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    while let Ok(next_cmd) = command_rx.try_recv() {
                        if self.handle_command(next_cmd) || self.cancel.load(Ordering::SeqCst) {
                            return;
                        }
                    }
                    self.publish_snapshot(snapshot_lock, true);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn finish(&mut self, snapshot_lock: &Arc<RwLock<EngineSnapshot>>) {
        let _ = self.platform.blocker.shutdown();
        self.persist_state();
        self.publish_snapshot(snapshot_lock, false);
    }

    fn handle_command(&mut self, cmd: EngineCommand) -> bool {
        match cmd {
            EngineCommand::PauseAutoBlock => {
                self.auto_block = false;
                self.config.auto_block = false;
                self.persist_config();
                self.push_event(EventLevel::Action, "Auto-block paused".to_string());
                false
            }
            EngineCommand::ResumeAutoBlock => {
                self.auto_block = true;
                self.config.auto_block = true;
                self.persist_config();
                self.push_event(EventLevel::Action, "Auto-block resumed".to_string());
                let now = Utc::now();
                if self.expire_stale(now, true) {
                    self.persist_state();
                }
                self.restore_active_rules(now);
                false
            }
            EngineCommand::ToggleAutoBlock => {
                self.auto_block = !self.auto_block;
                self.config.auto_block = self.auto_block;
                self.persist_config();
                let status = if self.auto_block { "enabled" } else { "paused" };
                self.push_event(EventLevel::Action, format!("Auto-block {status}"));
                if self.auto_block {
                    let now = Utc::now();
                    if self.expire_stale(now, true) {
                        self.persist_state();
                    }
                    self.restore_active_rules(now);
                }
                false
            }
            EngineCommand::UnblockNode(raw_ip) => {
                let ip = raw_ip.to_canonical();
                if !self.dry_run
                    && self.blocker_active
                    && let Err(err) = self.platform.blocker.unblock_ip(ip)
                {
                    self.push_event(
                        EventLevel::Warn,
                        format!("Failed to unblock node {ip}: {err}"),
                    );
                }
                self.applied_ips.remove(&ip);
                if let Some(node) = self.nodes.get_mut(&ip) {
                    node.status = NodeStatus::Expired;
                    node.blocked_at = None;
                    node.blocked_until = None;
                    node.block_reason = None;
                    node.consecutive_bad = 0;
                    self.refresh_subnet_counts();
                    self.persist_state();
                }
                self.push_event(EventLevel::Action, format!("Unblocked node {ip}"));
                false
            }
            EngineCommand::UnblockSubnet(prefix) => {
                if !self.dry_run
                    && self.blocker_active
                    && let Err(err) = self.platform.blocker.unblock_subnet(&prefix)
                {
                    self.push_event(
                        EventLevel::Warn,
                        format!("Failed to unblock subnet {prefix}: {err}"),
                    );
                }
                self.applied_subnets.remove(&prefix);
                if let Some(subnet) = self.subnets.get_mut(&prefix) {
                    subnet.quarantined = false;
                    subnet.quarantined_at = None;
                    subnet.quarantined_until = None;
                    subnet.reason = None;
                    self.persist_state();
                }
                self.push_event(EventLevel::Action, format!("Unblocked subnet {prefix}"));
                false
            }
            EngineCommand::ClearAll => {
                if !self.dry_run
                    && self.blocker_active
                    && let Err(err) = self.platform.blocker.clear_all()
                {
                    self.push_event(
                        EventLevel::Warn,
                        format!("Failed to clear firewall rules: {err}"),
                    );
                }
                self.nodes.clear();
                self.subnets.clear();
                self.applied_ips.clear();
                self.applied_subnets.clear();
                self.last_restart_by_subnet.clear();
                self.persist_state();
                self.push_event(
                    EventLevel::Action,
                    "Cleared all tracked nodes, subnets, and session firewall rules".to_string(),
                );
                false
            }
            EngineCommand::AdjustMaxLatency(delta) => {
                self.config.max_latency_ms = (self.config.max_latency_ms + delta)
                    .clamp(MIN_LATENCY_THRESHOLD_MS, MAX_LATENCY_THRESHOLD_MS);
                self.persist_config();
                self.push_event(
                    EventLevel::Action,
                    format!(
                        "Adjusted max latency threshold to {:.0} ms",
                        self.config.max_latency_ms
                    ),
                );
                false
            }
            EngineCommand::ToggleIpv6 => {
                self.config.enable_ipv6 = !self.config.enable_ipv6;
                let mut state_changed = false;
                if !self.config.enable_ipv6 {
                    let ipv6_nodes: Vec<IpAddr> = self
                        .nodes
                        .values()
                        .filter(|n| n.family == IpFamily::V6 && n.status == NodeStatus::Blocked)
                        .map(|n| n.ip)
                        .collect();
                    for ip in ipv6_nodes {
                        if !self.dry_run
                            && self.blocker_active
                            && let Err(err) = self.platform.blocker.unblock_ip(ip)
                        {
                            self.push_event(
                                EventLevel::Warn,
                                format!("Failed to unblock IPv6 node {ip}: {err}"),
                            );
                        }
                        self.applied_ips.remove(&ip);
                        if let Some(node) = self.nodes.get_mut(&ip) {
                            node.status = NodeStatus::Expired;
                            node.blocked_at = None;
                            node.blocked_until = None;
                            node.block_reason = None;
                            node.consecutive_bad = 0;
                            state_changed = true;
                        }
                    }

                    let ipv6_subnets: Vec<String> = self
                        .subnets
                        .values()
                        .filter(|s| s.family == IpFamily::V6 && s.quarantined)
                        .map(|s| s.prefix.clone())
                        .collect();
                    for prefix in ipv6_subnets {
                        if !self.dry_run
                            && self.blocker_active
                            && let Err(err) = self.platform.blocker.unblock_subnet(&prefix)
                        {
                            self.push_event(
                                EventLevel::Warn,
                                format!("Failed to unblock IPv6 subnet {prefix}: {err}"),
                            );
                        }
                        self.applied_subnets.remove(&prefix);
                        if let Some(subnet) = self.subnets.get_mut(&prefix) {
                            subnet.quarantined = false;
                            subnet.quarantined_at = None;
                            subnet.quarantined_until = None;
                            subnet.reason = None;
                            state_changed = true;
                        }
                    }
                }
                if state_changed {
                    self.refresh_subnet_counts();
                    self.persist_state();
                }
                self.persist_config();
                let status = if self.config.enable_ipv6 {
                    "enabled"
                } else {
                    "disabled"
                };
                self.push_event(EventLevel::Action, format!("IPv6 monitoring {status}"));
                if self.config.enable_ipv6 {
                    let now = Utc::now();
                    if self.expire_stale(now, true) {
                        self.persist_state();
                    }
                    self.restore_active_rules(now);
                }
                false
            }
            EngineCommand::ToggleSubnetQuarantine => {
                self.config.subnet_quarantine = !self.config.subnet_quarantine;
                let mut state_changed = false;
                if !self.config.subnet_quarantine {
                    let active_subnets: Vec<String> = self
                        .subnets
                        .values()
                        .filter(|s| s.quarantined)
                        .map(|s| s.prefix.clone())
                        .collect();
                    for prefix in active_subnets {
                        if !self.dry_run
                            && self.blocker_active
                            && let Err(err) = self.platform.blocker.unblock_subnet(&prefix)
                        {
                            self.push_event(
                                EventLevel::Warn,
                                format!("Failed to unblock subnet {prefix}: {err}"),
                            );
                        }
                        self.applied_subnets.remove(&prefix);
                        if let Some(subnet) = self.subnets.get_mut(&prefix) {
                            subnet.quarantined = false;
                            subnet.quarantined_at = None;
                            subnet.quarantined_until = None;
                            subnet.reason = None;
                            state_changed = true;
                        }
                    }
                }
                self.persist_config();
                let status = if self.config.subnet_quarantine {
                    "enabled"
                } else {
                    "disabled"
                };
                self.push_event(EventLevel::Action, format!("Subnet quarantine {status}"));
                if self.config.subnet_quarantine {
                    let now = Utc::now();
                    state_changed |= self.expire_stale(now, true);
                    state_changed |= self.reevaluate_all_subnet_escalations(now);
                    self.restore_active_rules(now);
                }
                if state_changed {
                    self.persist_state();
                }
                false
            }
            EngineCommand::Shutdown => {
                self.cancel.store(true, Ordering::SeqCst);
                true
            }
        }
    }

    fn poll_once(&mut self) {
        if self.cancel.load(Ordering::SeqCst) {
            return;
        }
        let now = Utc::now();
        let mut state_dirty = self.expire_stale(now, true);

        let had_pids = !self.douyin_pids.is_empty();
        match self
            .platform
            .monitor
            .find_target_pids(&self.config.target_process)
        {
            Ok(mut pids) => {
                pids.sort_unstable();
                pids.dedup();
                let has_pids = !pids.is_empty();
                self.douyin_pids = pids;
                self.last_monitor_error = None;
                if !had_pids && has_pids {
                    self.push_event(
                        EventLevel::Info,
                        format!(
                            "Detected target process '{}' (PIDs: {:?})",
                            self.config.target_process, self.douyin_pids
                        ),
                    );
                } else if had_pids && !has_pids {
                    self.push_event(
                        EventLevel::Info,
                        format!("Target process '{}' exited", self.config.target_process),
                    );
                }
            }
            Err(err) => {
                let message = format!("Failed to inspect target processes: {err}");
                if self.last_monitor_error.as_deref() != Some(&message) {
                    self.push_event(EventLevel::Warn, message.clone());
                    self.last_monitor_error = Some(message);
                }
                if state_dirty {
                    self.persist_state();
                }
                return;
            }
        }

        if self.cancel.load(Ordering::SeqCst) {
            return;
        }

        self.maybe_discover_and_scope_executable(now);

        let connections = if self.douyin_pids.is_empty() {
            Vec::new()
        } else {
            match self
                .platform
                .monitor
                .list_tcp_connections(&self.douyin_pids)
            {
                Ok(conns) => conns,
                Err(err) => {
                    let message = format!("Failed to list TCP connections: {err}");
                    if self.last_monitor_error.as_deref() != Some(&message) {
                        self.push_event(EventLevel::Warn, message.clone());
                        self.last_monitor_error = Some(message);
                    }
                    if state_dirty {
                        self.persist_state();
                    }
                    return;
                }
            }
        };

        let mut active_counts: HashMap<IpAddr, usize> = HashMap::new();
        let mut current_sockets: HashSet<(u32, u16, IpAddr)> = HashSet::new();
        let mut new_ips: HashSet<IpAddr> = HashSet::new();

        for conn in connections {
            let remote_ip = conn.remote_ip.to_canonical();
            if conn.remote_port != TARGET_CDN_PORT || !is_public_ip(remote_ip) {
                continue;
            }
            if !self.config.enable_ipv6 && remote_ip.is_ipv6() {
                continue;
            }

            *active_counts.entry(remote_ip).or_insert(0) += 1;
            let socket_key = (conn.pid, conn.local_port, remote_ip);
            if !self.known_sockets.contains(&socket_key) {
                new_ips.insert(remote_ip);
            }
            current_sockets.insert(socket_key);
        }
        self.known_sockets = current_sockets;

        for node in self.nodes.values_mut() {
            node.active_connections = 0;
        }
        for (&ip, &count) in &active_counts {
            if let Some(node) = self.nodes.get_mut(&ip) {
                node.active_connections = count;
                node.last_seen = now;
            }
        }

        self.handle_quarantined_subnet_traffic(&active_counts, &new_ips);

        let stale_cutoff = now - chrono::Duration::minutes(REPROBE_STALE_MINUTES);
        let mut candidates: Vec<IpAddr> = active_counts
            .keys()
            .copied()
            .filter(|ip| match self.nodes.get(ip) {
                None => true,
                Some(node) => {
                    node.status == NodeStatus::Expired
                        || (node.status != NodeStatus::Blocked
                            && node.last_probed.is_none_or(|probed| probed <= stale_cutoff))
                }
            })
            .collect();
        candidates.sort_unstable();

        if !candidates.is_empty() && !self.cancel.load(Ordering::SeqCst) {
            let probed_any = self.probe_and_evaluate_candidates(&candidates, &active_counts);
            state_dirty |= probed_any;
        }

        if state_dirty {
            self.refresh_subnet_counts();
            self.persist_state();
        }
    }

    fn maybe_discover_and_scope_executable(&mut self, now: DateTime<Utc>) {
        if self.douyin_path.is_some() || self.douyin_pids.is_empty() {
            return;
        }

        let Ok(Some(path)) = self
            .platform
            .monitor
            .find_target_executable(&self.config.target_process, None)
        else {
            return;
        };

        self.douyin_path = Some(path.clone());
        if self.dry_run || !self.blocker_active || self.blocker_scoped_path.is_some() {
            self.push_event(
                EventLevel::Info,
                format!("Discovered target executable: {}", path.display()),
            );
            return;
        }

        match self.platform.blocker.initialize(Some(&path)) {
            Ok(()) => {
                self.blocker_scoped_path = Some(path.clone());
                self.applied_ips.clear();
                self.applied_subnets.clear();
                self.push_event(
                    EventLevel::Info,
                    format!(
                        "Scoped firewall session to discovered executable {}",
                        path.display()
                    ),
                );
                self.restore_active_rules(now);
            }
            Err(PlatformError::PermissionDenied(reason)) => {
                self.blocker_active = false;
                self.platform.info.is_elevated = false;
                self.push_event(
                    EventLevel::Warn,
                    format!(
                        "Administrator/sudo privileges required to scope firewall rules ({reason}); continuing in observe-only mode"
                    ),
                );
            }
            Err(err) => {
                self.push_event(
                    EventLevel::Warn,
                    format!(
                        "Failed to re-initialize firewall backend for {}: {err}",
                        path.display()
                    ),
                );
            }
        }
    }

    fn handle_quarantined_subnet_traffic(
        &mut self,
        active_counts: &HashMap<IpAddr, usize>,
        new_ips: &HashSet<IpAddr>,
    ) {
        let mut quarantined_hits: HashMap<String, bool> = HashMap::new();
        for &ip in active_counts.keys() {
            let prefix = subnet_prefix(ip);
            if self.subnets.get(&prefix).is_some_and(|s| s.quarantined) {
                let entry = quarantined_hits.entry(prefix).or_insert(false);
                if new_ips.contains(&ip) {
                    *entry = true;
                }
            }
        }

        if quarantined_hits.is_empty() {
            return;
        }

        let supports_subnet = self
            .platform
            .blocker
            .capabilities()
            .supports_subnet_blocking;
        for (prefix, had_new_socket) in quarantined_hits {
            if self.auto_block
                && !self.dry_run
                && self.blocker_active
                && self.config.subnet_quarantine
                && supports_subnet
                && !self.applied_subnets.contains(&prefix)
            {
                match self.platform.blocker.block_subnet(&prefix) {
                    Ok(()) => {
                        self.applied_subnets.insert(prefix.clone());
                    }
                    Err(err) => {
                        self.push_event(
                            EventLevel::Warn,
                            format!("Failed to apply subnet quarantine for {prefix}: {err}"),
                        );
                    }
                }
            }

            if had_new_socket && self.config.restart_network_service && !self.dry_run {
                let rate_limited = self
                    .last_restart_by_subnet
                    .get(&prefix)
                    .is_some_and(|last| last.elapsed() < NETWORK_RESTART_COOLDOWN);
                if !rate_limited {
                    self.last_restart_by_subnet
                        .insert(prefix.clone(), Instant::now());
                    match self
                        .platform
                        .process_helper
                        .restart_network_service(&self.config.target_process, &self.douyin_pids)
                    {
                        Ok(count) => {
                            self.push_event(
                                EventLevel::Action,
                                format!(
                                    "Restarted {count} network service process(es) after new connection hit quarantined subnet {prefix}"
                                ),
                            );
                        }
                        Err(err) => {
                            self.push_event(
                                EventLevel::Warn,
                                format!(
                                    "Failed to restart network service for quarantined subnet {prefix}: {err}"
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    fn probe_and_evaluate_candidates(
        &mut self,
        candidates: &[IpAddr],
        active_counts: &HashMap<IpAddr, usize>,
    ) -> bool {
        let probe_cfg = ProbeConfig {
            count: self.config.probe_count,
            timeout: Duration::from_millis(self.config.probe_timeout_ms),
        };
        let mut changed = false;

        for chunk in candidates.chunks(PROBE_CONCURRENCY) {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }

            let config = &self.config;
            let cancel = &self.cancel;
            let prober = &self.prober;

            let results: Vec<Option<(IpAddr, ProbeMetrics, bool)>> = thread::scope(|scope| {
                let mut handles = Vec::with_capacity(chunk.len());
                for &ip in chunk {
                    handles.push(scope.spawn(move || {
                        if cancel.load(Ordering::SeqCst) {
                            return None;
                        }
                        let first = prober(ip, TARGET_CDN_PORT, &probe_cfg, cancel);
                        if cancel.load(Ordering::SeqCst) {
                            return None;
                        }

                        let immediate_bad = is_immediate_bad(&first, config);
                        let suspect = is_suspect(&first, config);

                        if suspect && !immediate_bad {
                            if !sleep_cancellable(REPROBE_DELAY, cancel) {
                                return None;
                            }
                            let second = prober(ip, TARGET_CDN_PORT, &probe_cfg, cancel);
                            if cancel.load(Ordering::SeqCst) {
                                return None;
                            }
                            let confirmed =
                                is_immediate_bad(&second, config) || is_suspect(&second, config);
                            Some((ip, second, confirmed))
                        } else {
                            Some((ip, first, immediate_bad))
                        }
                    }));
                }

                handles
                    .into_iter()
                    .map(|handle| handle.join().ok().flatten())
                    .collect()
            });

            if self.cancel.load(Ordering::SeqCst) {
                break;
            }

            let baseline_ms = self.baseline_latency_ms();
            for outcome in results.into_iter().flatten() {
                let (ip, metrics, confirmed_bad) = outcome;
                let active = active_counts.get(&ip).copied().unwrap_or(0);
                self.apply_probe_outcome(ip, metrics, confirmed_bad, active, baseline_ms);
                changed = true;
            }
        }

        changed
    }

    fn apply_probe_outcome(
        &mut self,
        ip: IpAddr,
        metrics: ProbeMetrics,
        confirmed_bad: bool,
        active_connections: usize,
        baseline_ms: f64,
    ) {
        let now = Utc::now();
        let prefix = subnet_prefix(ip);

        let entry = self.nodes.entry(ip).or_insert_with(|| NodeRecord {
            ip,
            family: IpFamily::from_ip(ip),
            subnet: prefix.clone(),
            port: TARGET_CDN_PORT,
            status: NodeStatus::Normal,
            metrics: None,
            consecutive_bad: 0,
            active_connections,
            first_seen: now,
            last_seen: now,
            last_probed: None,
            blocked_at: None,
            blocked_until: None,
            block_reason: None,
        });

        entry.active_connections = active_connections;
        entry.last_seen = now;
        entry.last_probed = Some(now);
        entry.metrics = Some(metrics);

        if confirmed_bad {
            entry.consecutive_bad = entry.consecutive_bad.saturating_add(1);
            entry.status = NodeStatus::Blocked;
            let cooldown = chrono::Duration::minutes(self.config.cooldown_minutes as i64);
            let reason = format_block_reason(&metrics);
            entry.blocked_at = Some(now);
            entry.blocked_until = Some(now + cooldown);
            entry.block_reason = Some(reason.clone());

            if self.auto_block && !self.dry_run && self.blocker_active {
                match self.platform.blocker.block_ip(ip) {
                    Ok(()) => {
                        self.applied_ips.insert(ip);
                        self.push_event(
                            EventLevel::Action,
                            format!("Blocked node {ip} ({reason})"),
                        );
                    }
                    Err(err) => {
                        self.push_event(
                            EventLevel::Warn,
                            format!("Failed to block node {ip} ({reason}): {err}"),
                        );
                    }
                }
            } else {
                let mode = if self.dry_run {
                    "dry-run"
                } else if !self.auto_block {
                    "auto-block paused"
                } else {
                    "observe-only"
                };
                self.push_event(
                    EventLevel::Action,
                    format!("Marked node {ip} bad [{mode}] ({reason})"),
                );
            }

            let _ = self.evaluate_subnet_escalation(ip, &prefix, now);
        } else {
            entry.consecutive_bad = 0;
            entry.blocked_at = None;
            entry.blocked_until = None;
            entry.block_reason = None;

            let is_good = metrics.median_ms.is_some_and(|median| {
                median <= (baseline_ms * 2.5).max(80.0) && median < self.config.max_latency_ms * 0.7
            });
            entry.status = if is_good {
                NodeStatus::Good
            } else {
                NodeStatus::Normal
            };
        }
    }

    fn reevaluate_all_subnet_escalations(&mut self, now: DateTime<Utc>) -> bool {
        let mut subnet_representatives: HashMap<String, IpAddr> = HashMap::new();
        for node in self.nodes.values() {
            if node.status == NodeStatus::Blocked
                && node.metrics.is_some_and(|m| m.success == 0)
                && (self.config.enable_ipv6 || node.family == IpFamily::V4)
            {
                subnet_representatives
                    .entry(node.subnet.clone())
                    .or_insert(node.ip);
            }
        }

        let mut prefixes: Vec<(String, IpAddr)> = subnet_representatives.into_iter().collect();
        prefixes.sort_by(|a, b| a.0.cmp(&b.0));

        let mut changed = false;
        for (prefix, rep_ip) in prefixes {
            changed |= self.evaluate_subnet_escalation(rep_ip, &prefix, now);
        }
        changed
    }

    fn evaluate_subnet_escalation(&mut self, ip: IpAddr, prefix: &str, now: DateTime<Utc>) -> bool {
        if !self.config.subnet_quarantine
            || !self
                .platform
                .blocker
                .capabilities()
                .supports_subnet_blocking
        {
            return false;
        }

        let dead_count = self
            .nodes
            .values()
            .filter(|node| {
                node.subnet == prefix
                    && node.status == NodeStatus::Blocked
                    && node.metrics.is_some_and(|m| m.success == 0)
            })
            .count();

        if dead_count < SUBNET_ESCALATION_THRESHOLD {
            if let Some(subnet) = self.subnets.get_mut(prefix) {
                subnet.bad_node_count = dead_count;
            }
            return false;
        }

        let already_quarantined = self.subnets.get(prefix).is_some_and(|s| s.quarantined);
        let cooldown = chrono::Duration::minutes(self.config.cooldown_minutes as i64);
        let reason = format!("{dead_count} unreachable nodes in {prefix}");

        let record = self
            .subnets
            .entry(prefix.to_string())
            .or_insert_with(|| SubnetRecord {
                prefix: prefix.to_string(),
                family: IpFamily::from_ip(ip),
                bad_node_count: dead_count,
                quarantined: false,
                quarantined_at: None,
                quarantined_until: None,
                reason: None,
            });
        record.bad_node_count = dead_count;

        if already_quarantined {
            return false;
        }

        record.quarantined = true;
        record.quarantined_at = Some(now);
        record.quarantined_until = Some(now + cooldown);
        record.reason = Some(reason.clone());

        if self.auto_block && !self.dry_run && self.blocker_active {
            match self.platform.blocker.block_subnet(prefix) {
                Ok(()) => {
                    self.applied_subnets.insert(prefix.to_string());
                    self.push_event(
                        EventLevel::Action,
                        format!("Quarantined subnet {prefix} ({reason})"),
                    );
                }
                Err(err) => {
                    self.push_event(
                        EventLevel::Warn,
                        format!("Failed to quarantine subnet {prefix}: {err}"),
                    );
                }
            }
        } else {
            self.push_event(
                EventLevel::Action,
                format!("Marked subnet {prefix} quarantined ({reason})"),
            );
        }
        true
    }

    fn expire_stale(&mut self, now: DateTime<Utc>, notify_blocker: bool) -> bool {
        let mut changed = false;

        let expired_ips: Vec<IpAddr> = self
            .nodes
            .values()
            .filter(|node| {
                node.status == NodeStatus::Blocked
                    && node.blocked_until.is_some_and(|until| until <= now)
            })
            .map(|node| node.ip)
            .collect();

        for ip in expired_ips {
            if notify_blocker
                && !self.dry_run
                && self.blocker_active
                && let Err(err) = self.platform.blocker.unblock_ip(ip)
            {
                self.push_event(
                    EventLevel::Warn,
                    format!("Failed to expire block for node {ip}: {err}"),
                );
            }
            self.applied_ips.remove(&ip);
            if let Some(node) = self.nodes.get_mut(&ip) {
                node.status = NodeStatus::Expired;
                node.blocked_at = None;
                node.blocked_until = None;
                node.block_reason = None;
                node.consecutive_bad = 0;
                changed = true;
            }
            self.push_event(EventLevel::Info, format!("Cooldown expired for node {ip}"));
        }

        let expired_subnets: Vec<String> = self
            .subnets
            .values()
            .filter(|subnet| {
                subnet.quarantined && subnet.quarantined_until.is_some_and(|until| until <= now)
            })
            .map(|subnet| subnet.prefix.clone())
            .collect();

        for prefix in expired_subnets {
            if notify_blocker
                && !self.dry_run
                && self.blocker_active
                && let Err(err) = self.platform.blocker.unblock_subnet(&prefix)
            {
                self.push_event(
                    EventLevel::Warn,
                    format!("Failed to expire quarantine for subnet {prefix}: {err}"),
                );
            }
            self.applied_subnets.remove(&prefix);
            if let Some(subnet) = self.subnets.get_mut(&prefix) {
                subnet.quarantined = false;
                subnet.quarantined_at = None;
                subnet.quarantined_until = None;
                subnet.reason = None;
                changed = true;
            }
            self.push_event(
                EventLevel::Info,
                format!("Quarantine expired for subnet {prefix}"),
            );
        }

        if changed {
            self.refresh_subnet_counts();
        }
        changed
    }

    fn refresh_subnet_counts(&mut self) {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for node in self.nodes.values() {
            if node.status == NodeStatus::Blocked && node.metrics.is_some_and(|m| m.success == 0) {
                *counts.entry(node.subnet.as_str()).or_insert(0) += 1;
            }
        }
        for subnet in self.subnets.values_mut() {
            subnet.bad_node_count = counts.get(subnet.prefix.as_str()).copied().unwrap_or(0);
        }
    }

    fn baseline_latency_ms(&self) -> f64 {
        let mut medians: Vec<f64> = self
            .nodes
            .values()
            .filter(|node| node.status == NodeStatus::Good)
            .filter_map(|node| node.metrics.and_then(|m| m.median_ms))
            .collect();

        if medians.is_empty() {
            return DEFAULT_BASELINE_MS;
        }
        medians.sort_by(f64::total_cmp);
        medians[(medians.len() - 1) / 2]
    }

    fn push_event(&mut self, level: EventLevel, message: String) {
        self.events.push(EngineEvent {
            timestamp: Utc::now(),
            level,
            message,
        });
        if self.events.len() > MAX_EVENTS {
            let excess = self.events.len() - MAX_EVENTS;
            self.events.drain(..excess);
        }
    }

    fn persist_config(&mut self) {
        if let Err(err) = save_config(&self.config_dir, &self.config) {
            self.push_event(
                EventLevel::Warn,
                format!("Failed to persist configuration: {err}"),
            );
        }
    }

    fn persist_state(&mut self) {
        let state = PersistedState {
            nodes: self.sorted_nodes(),
            subnets: self.sorted_subnets(),
            updated_at: Some(Utc::now()),
        };
        if let Err(err) = save_state(&self.config_dir, &state) {
            self.push_event(EventLevel::Warn, format!("Failed to persist state: {err}"));
        }
    }

    fn sorted_nodes(&self) -> Vec<NodeRecord> {
        let mut nodes: Vec<NodeRecord> = self.nodes.values().cloned().collect();
        nodes.sort_by(|a, b| {
            let a_rank = usize::from(a.status != NodeStatus::Blocked);
            let b_rank = usize::from(b.status != NodeStatus::Blocked);
            a_rank
                .cmp(&b_rank)
                .then_with(|| b.active_connections.cmp(&a.active_connections))
                .then_with(|| a.ip.cmp(&b.ip))
        });
        nodes
    }

    fn sorted_subnets(&self) -> Vec<SubnetRecord> {
        let mut subnets: Vec<SubnetRecord> = self.subnets.values().cloned().collect();
        subnets.sort_by(|a, b| {
            b.quarantined
                .cmp(&a.quarantined)
                .then_with(|| b.bad_node_count.cmp(&a.bad_node_count))
                .then_with(|| a.prefix.cmp(&b.prefix))
        });
        subnets
    }

    fn build_snapshot(&self, running: bool) -> EngineSnapshot {
        let nodes = self.sorted_nodes();
        let subnets = self.sorted_subnets();
        let blocked_nodes = nodes
            .iter()
            .filter(|n| n.status == NodeStatus::Blocked)
            .count();
        let quarantined_subnets = subnets.iter().filter(|s| s.quarantined).count();

        EngineSnapshot {
            running,
            auto_block: self.auto_block,
            dry_run: self.dry_run,
            platform: self.platform.info.clone(),
            config: self.config.clone(),
            douyin_pids: self.douyin_pids.clone(),
            douyin_path: self.douyin_path.clone(),
            nodes,
            subnets,
            active_block_count: blocked_nodes + quarantined_subnets,
            events: self.events.clone(),
        }
    }

    fn publish_snapshot(&self, snapshot_lock: &Arc<RwLock<EngineSnapshot>>, running: bool) {
        let next = self.build_snapshot(running);
        if let Ok(mut guard) = snapshot_lock.write() {
            *guard = next;
        }
    }
}

fn is_immediate_bad(metrics: &ProbeMetrics, config: &AppConfig) -> bool {
    metrics.success == 0
        || metrics.success_rate() <= 0.25
        || metrics
            .median_ms
            .is_some_and(|median| median >= config.immediate_bad_latency_ms)
        || metrics
            .jitter_ms
            .is_some_and(|jitter| jitter >= config.immediate_bad_jitter_ms)
}

fn is_suspect(metrics: &ProbeMetrics, config: &AppConfig) -> bool {
    metrics.success_rate() < config.min_success_rate
        || metrics
            .median_ms
            .is_some_and(|median| median >= config.max_latency_ms)
        || metrics
            .jitter_ms
            .is_some_and(|jitter| jitter > config.max_jitter_ms)
}

fn format_block_reason(metrics: &ProbeMetrics) -> String {
    if metrics.success == 0 {
        return format!("unreachable {}/{}", metrics.success, metrics.total);
    }

    let median = metrics
        .median_ms
        .map(|v| format!("{v:.1}ms"))
        .unwrap_or_else(|| "-".to_string());
    let jitter = metrics
        .jitter_ms
        .map(|v| format!("{v:.1}ms"))
        .unwrap_or_else(|| "-".to_string());
    format!(
        "ok {}/{}, median {median}, jitter {jitter}",
        metrics.success, metrics.total
    )
}
