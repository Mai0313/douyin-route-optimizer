use std::collections::HashMap;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use douyin_route_optimizer::config::{
    AppConfig, PersistedState, load_config, load_state, save_state,
};
use douyin_route_optimizer::engine::{EngineHandle, EngineOptions, spawn_engine_with_prober};
use douyin_route_optimizer::model::{
    ActiveConnection, EngineCommand, EngineSnapshot, EventLevel, IpFamily, NodeRecord, NodeStatus,
    PlatformInfo, ProbeMetrics, SubnetRecord, subnet_prefix,
};
use douyin_route_optimizer::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker,
};

static TEST_DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "dro-engine-test-{label}-{}-{id}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Default)]
struct MockMonitorState {
    pids: Vec<u32>,
    executable: Option<PathBuf>,
    connections: Vec<ActiveConnection>,
}

struct MockMonitor {
    state: Arc<Mutex<MockMonitorState>>,
}

impl ConnectionMonitor for MockMonitor {
    fn find_target_pids(&self, _target_process: &str) -> Result<Vec<u32>, PlatformError> {
        Ok(self.state.lock().expect("monitor lock").pids.clone())
    }

    fn find_target_executable(
        &self,
        _target_process: &str,
        override_path: Option<&Path>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        if let Some(path) = override_path
            && path.is_file()
        {
            return Ok(Some(path.to_path_buf()));
        }
        Ok(self.state.lock().expect("monitor lock").executable.clone())
    }

    fn list_tcp_connections(&self, _pids: &[u32]) -> Result<Vec<ActiveConnection>, PlatformError> {
        Ok(self.state.lock().expect("monitor lock").connections.clone())
    }
}

#[derive(Default)]
struct SpyBlockerState {
    init_calls: Vec<Option<PathBuf>>,
    blocked_ips: Vec<IpAddr>,
    unblocked_ips: Vec<IpAddr>,
    blocked_subnets: Vec<String>,
    unblocked_subnets: Vec<String>,
    clear_all_calls: usize,
    shutdown_calls: usize,
    deny_initialize: bool,
    supports_subnet_blocking: bool,
}

struct SpyBlocker {
    state: Arc<Mutex<SpyBlockerState>>,
}

impl RouteBlocker for SpyBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, app_path: Option<&Path>) -> Result<(), PlatformError> {
        let mut guard = self.state.lock().expect("blocker lock");
        guard.init_calls.push(app_path.map(Path::to_path_buf));
        if guard.deny_initialize {
            return Err(PlatformError::PermissionDenied(
                "administrator privileges required".to_string(),
            ));
        }
        Ok(())
    }

    fn block_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        self.state
            .lock()
            .expect("blocker lock")
            .blocked_ips
            .push(ip);
        Ok(())
    }

    fn unblock_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        self.state
            .lock()
            .expect("blocker lock")
            .unblocked_ips
            .push(ip);
        Ok(())
    }

    fn block_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        self.state
            .lock()
            .expect("blocker lock")
            .blocked_subnets
            .push(subnet.to_string());
        Ok(())
    }

    fn unblock_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        self.state
            .lock()
            .expect("blocker lock")
            .unblocked_subnets
            .push(subnet.to_string());
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), PlatformError> {
        self.state.lock().expect("blocker lock").clear_all_calls += 1;
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.state.lock().expect("blocker lock").shutdown_calls += 1;
        Ok(())
    }

    fn capabilities(&self) -> BlockerCapabilities {
        let guard = self.state.lock().expect("blocker lock");
        BlockerCapabilities {
            backend_name: "SpyFirewall".to_string(),
            is_elevated: !guard.deny_initialize,
            per_app_blocking: true,
            supports_ipv6: true,
            supports_subnet_blocking: guard.supports_subnet_blocking,
        }
    }
}

struct SpyProcessHelper {
    restart_calls: Arc<AtomicUsize>,
}

impl ProcessHelper for SpyProcessHelper {
    fn restart_network_service(
        &self,
        _target_process: &str,
        _pids: &[u32],
    ) -> Result<usize, PlatformError> {
        self.restart_calls.fetch_add(1, Ordering::SeqCst);
        Ok(1)
    }
}

struct TestHarness {
    monitor_state: Arc<Mutex<MockMonitorState>>,
    blocker_state: Arc<Mutex<SpyBlockerState>>,
    restart_calls: Arc<AtomicUsize>,
    platform: PlatformBackend,
}

fn build_harness(supports_subnet: bool, deny_init: bool) -> TestHarness {
    let monitor_state = Arc::new(Mutex::new(MockMonitorState {
        pids: vec![1001],
        executable: Some(PathBuf::from("/mock/douyin")),
        connections: Vec::new(),
    }));
    let blocker_state = Arc::new(Mutex::new(SpyBlockerState {
        deny_initialize: deny_init,
        supports_subnet_blocking: supports_subnet,
        ..SpyBlockerState::default()
    }));
    let restart_calls = Arc::new(AtomicUsize::new(0));

    let platform = PlatformBackend {
        monitor: Box::new(MockMonitor {
            state: Arc::clone(&monitor_state),
        }),
        blocker: Box::new(SpyBlocker {
            state: Arc::clone(&blocker_state),
        }),
        process_helper: Box::new(SpyProcessHelper {
            restart_calls: Arc::clone(&restart_calls),
        }),
        info: PlatformInfo {
            os: "test-os".to_string(),
            backend_name: "SpyFirewall".to_string(),
            is_elevated: true,
            per_app_blocking: true,
            supports_ipv6: true,
            target_process: "douyin".to_string(),
        },
    };

    TestHarness {
        monitor_state,
        blocker_state,
        restart_calls,
        platform,
    }
}

fn fast_config() -> AppConfig {
    AppConfig {
        poll_interval_ms: 20,
        subnet_quarantine: true,
        restart_network_service: true,
        ..AppConfig::default()
    }
}

fn conn(pid: u32, local_port: u16, ip: &str, remote_port: u16) -> ActiveConnection {
    let remote_ip: IpAddr = ip.parse().expect("valid test IP");
    ActiveConnection {
        pid,
        local_port,
        remote_ip,
        remote_port,
        is_ipv6: remote_ip.is_ipv6(),
    }
}

fn metrics_ok(median_ms: f64, jitter_ms: f64) -> ProbeMetrics {
    ProbeMetrics {
        success: 5,
        total: 5,
        median_ms: Some(median_ms),
        avg_ms: Some(median_ms),
        jitter_ms: Some(jitter_ms),
    }
}

fn metrics_dead() -> ProbeMetrics {
    ProbeMetrics {
        success: 0,
        total: 5,
        median_ms: None,
        avg_ms: None,
        jitter_ms: None,
    }
}

fn wait_for_snapshot<F>(handle: &EngineHandle, timeout: Duration, predicate: F) -> EngineSnapshot
where
    F: Fn(&EngineSnapshot) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let snap = handle.snapshot();
        if predicate(&snap) {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for snapshot condition; last snapshot: {snap:?}"
        );
        thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn classifies_good_normal_bad_nodes_and_filters_private_or_non_443() {
    let dir = TempDirGuard::new("classify");
    let harness = build_harness(true, false);

    let good_ip: IpAddr = "1.1.1.1".parse().unwrap();
    let normal_ip: IpAddr = "8.8.8.8".parse().unwrap();
    let bad_ip: IpAddr = "9.9.9.9".parse().unwrap();

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 50001, "1.1.1.1", 443),
        conn(1001, 50002, "1.1.1.1", 443),
        conn(1001, 50003, "8.8.8.8", 443),
        conn(1001, 50004, "9.9.9.9", 443),
        conn(1001, 50005, "192.168.1.5", 443),
        conn(1001, 50006, "127.0.0.1", 443),
        conn(1001, 50007, "4.4.4.4", 80),
    ];

    let probe_table = Arc::new(HashMap::from([
        (good_ip, metrics_ok(25.0, 4.0)),
        (normal_ip, metrics_ok(100.0, 10.0)),
        (bad_ip, metrics_dead()),
    ]));
    let table_clone = Arc::clone(&probe_table);

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        move |ip, _port, _cfg, _cancel| table_clone.get(&ip).copied().unwrap_or_else(metrics_dead),
    )
    .expect("spawn engine");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.nodes.len() == 3);

    // Deterministic sort: Blocked first, then active connections descending, then IP.
    assert_eq!(snap.nodes[0].ip, bad_ip);
    assert_eq!(snap.nodes[0].status, NodeStatus::Blocked);
    assert_eq!(snap.nodes[1].ip, good_ip);
    assert_eq!(snap.nodes[1].status, NodeStatus::Good);
    assert_eq!(snap.nodes[1].active_connections, 2);
    assert_eq!(snap.nodes[2].ip, normal_ip);
    assert_eq!(snap.nodes[2].status, NodeStatus::Normal);
    assert_eq!(snap.active_block_count, 1);

    let blocker = harness.blocker_state.lock().unwrap();
    assert_eq!(blocker.blocked_ips, vec![bad_ip]);
    drop(blocker);

    handle.shutdown();
    assert!(!handle.snapshot().running);
}

#[test]
fn suspect_node_reprobes_to_confirm_or_recover() {
    let dir = TempDirGuard::new("reprobe");
    let harness = build_harness(true, false);

    let flaky_bad: IpAddr = "1.2.3.10".parse().unwrap();
    let flaky_recover: IpAddr = "1.2.3.11".parse().unwrap();

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 51001, "1.2.3.10", 443),
        conn(1001, 51002, "1.2.3.11", 443),
    ];

    let counts = Arc::new(Mutex::new(HashMap::<IpAddr, usize>::new()));
    let counts_clone = Arc::clone(&counts);

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        move |ip, _port, _cfg, _cancel| {
            let mut map = counts_clone.lock().unwrap();
            let call_idx = *map.entry(ip).and_modify(|c| *c += 1).or_insert(1);
            if ip == flaky_bad {
                // Suspect (180ms >= 150ms, < 300ms) both times -> confirmed bad.
                metrics_ok(180.0, 20.0)
            } else if call_idx == 1 {
                // Suspect first time, healthy on re-probe -> recovers to Good.
                metrics_ok(180.0, 20.0)
            } else {
                metrics_ok(25.0, 5.0)
            }
        },
    )
    .expect("spawn engine");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.nodes.len() == 2);

    let bad_node = snap.nodes.iter().find(|n| n.ip == flaky_bad).unwrap();
    let ok_node = snap.nodes.iter().find(|n| n.ip == flaky_recover).unwrap();
    assert_eq!(bad_node.status, NodeStatus::Blocked);
    assert_eq!(ok_node.status, NodeStatus::Good);

    let blocker = harness.blocker_state.lock().unwrap();
    assert_eq!(blocker.blocked_ips, vec![flaky_bad]);
    drop(blocker);

    let calls = counts.lock().unwrap();
    assert_eq!(calls.get(&flaky_bad).copied(), Some(2));
    assert_eq!(calls.get(&flaky_recover).copied(), Some(2));

    handle.shutdown();
}

#[test]
fn restores_and_expires_blocked_node_and_quarantined_subnet() {
    let dir = TempDirGuard::new("expire");
    let harness = build_harness(true, false);

    let ip: IpAddr = "110.242.68.10".parse().unwrap();
    let prefix = subnet_prefix(ip);
    let now = Utc::now();
    let soon = now + chrono::Duration::milliseconds(150);

    let persisted = PersistedState {
        nodes: vec![NodeRecord {
            ip,
            family: IpFamily::V4,
            subnet: prefix.clone(),
            port: 443,
            status: NodeStatus::Blocked,
            metrics: Some(metrics_dead()),
            consecutive_bad: 1,
            active_connections: 0,
            first_seen: now,
            last_seen: now,
            last_probed: Some(now),
            blocked_at: Some(now),
            blocked_until: Some(soon),
            block_reason: Some("unreachable 0/5".to_string()),
        }],
        subnets: vec![SubnetRecord {
            prefix: prefix.clone(),
            family: IpFamily::V4,
            bad_node_count: 3,
            quarantined: true,
            quarantined_at: Some(now),
            quarantined_until: Some(soon),
            reason: Some("3 unreachable nodes".to_string()),
        }],
        updated_at: Some(now),
    };
    save_state(dir.path(), &persisted).expect("seed state");

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_ok(20.0, 2.0),
    )
    .expect("spawn engine");

    // Restored immediately on startup.
    {
        let blocker = harness.blocker_state.lock().unwrap();
        assert_eq!(blocker.blocked_ips, vec![ip]);
        assert_eq!(blocker.blocked_subnets, vec![prefix.clone()]);
    }

    // Expires once the short deadline passes.
    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.active_block_count == 0
            && s.nodes
                .iter()
                .any(|n| n.ip == ip && n.status == NodeStatus::Expired)
            && s.subnets
                .iter()
                .any(|sub| sub.prefix == prefix && !sub.quarantined)
    });
    assert_eq!(snap.active_block_count, 0);

    let blocker = harness.blocker_state.lock().unwrap();
    assert!(blocker.unblocked_ips.contains(&ip));
    assert!(blocker.unblocked_subnets.contains(&prefix));
    drop(blocker);

    handle.shutdown();
}

#[test]
fn escalates_ipv4_and_ipv6_subnet_quarantine_and_restarts_network_service_with_rate_limit() {
    let dir = TempDirGuard::new("subnet-on");
    let harness = build_harness(true, false);

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 52001, "110.242.68.1", 443),
        conn(1001, 52002, "110.242.68.2", 443),
        conn(1001, 52003, "110.242.68.3", 443),
        conn(1001, 52004, "2408:8000:1234::1", 443),
        conn(1001, 52005, "2408:8000:1234::2", 443),
        conn(1001, 52006, "2408:8000:1234::3", 443),
    ];

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("spawn engine");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.subnets.iter().filter(|sub| sub.quarantined).count() == 2
    });

    assert!(
        snap.subnets
            .iter()
            .any(|s| s.prefix == "110.242.68.0/24" && s.quarantined && s.bad_node_count == 3)
    );
    assert!(
        snap.subnets
            .iter()
            .any(|s| s.prefix == "2408:8000:1234::/48" && s.quarantined && s.bad_node_count == 3)
    );
    // 6 blocked nodes + 2 quarantined subnets.
    assert_eq!(snap.active_block_count, 8);

    {
        let blocker = harness.blocker_state.lock().unwrap();
        assert!(
            blocker
                .blocked_subnets
                .contains(&"110.242.68.0/24".to_string())
        );
        assert!(
            blocker
                .blocked_subnets
                .contains(&"2408:8000:1234::/48".to_string())
        );
    }

    // Open a new socket hitting the quarantined IPv4 subnet -> triggers network service restart.
    harness
        .monitor_state
        .lock()
        .unwrap()
        .connections
        .push(conn(1001, 52099, "110.242.68.4", 443));

    wait_for_snapshot(&handle, Duration::from_secs(3), |_| {
        harness.restart_calls.load(Ordering::SeqCst) == 1
    });

    // Another new socket immediately within 5s should be rate-limited.
    harness
        .monitor_state
        .lock()
        .unwrap()
        .connections
        .push(conn(1001, 52100, "110.242.68.5", 443));
    thread::sleep(Duration::from_millis(80));
    assert_eq!(harness.restart_calls.load(Ordering::SeqCst), 1);

    handle.shutdown();
}

#[test]
fn skips_subnet_quarantine_when_disabled() {
    let dir = TempDirGuard::new("subnet-off");
    let harness = build_harness(true, false);

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 53001, "110.242.68.1", 443),
        conn(1001, 53002, "110.242.68.2", 443),
        conn(1001, 53003, "110.242.68.3", 443),
    ];

    let mut cfg = fast_config();
    cfg.subnet_quarantine = false;

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: cfg,
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("spawn engine");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.nodes.len() == 3);
    assert_eq!(snap.active_block_count, 3);
    assert!(snap.subnets.iter().all(|s| !s.quarantined));

    let blocker = harness.blocker_state.lock().unwrap();
    assert_eq!(blocker.blocked_ips.len(), 3);
    assert!(blocker.blocked_subnets.is_empty());
    drop(blocker);

    handle.shutdown();
}

#[test]
fn handles_all_engine_commands() {
    let dir = TempDirGuard::new("commands");
    let harness = build_harness(true, false);

    let v4_1: IpAddr = "110.242.68.1".parse().unwrap();
    let v6_1: IpAddr = "2408:8000:1234::1".parse().unwrap();

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 54001, "110.242.68.1", 443),
        conn(1001, 54002, "110.242.68.2", 443),
        conn(1001, 54003, "110.242.68.3", 443),
        conn(1001, 54004, "110.242.69.1", 443),
        conn(1001, 54005, "110.242.69.2", 443),
        conn(1001, 54006, "110.242.69.3", 443),
        conn(1001, 54007, "2408:8000:1234::1", 443),
        conn(1001, 54008, "2408:8000:1234::2", 443),
        conn(1001, 54009, "2408:8000:1234::3", 443),
    ];

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("spawn engine");

    // Wait for all three subnets to quarantine.
    wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.subnets.iter().filter(|sub| sub.quarantined).count() == 3
    });

    // Clear active connections so unblocked nodes stay Expired instead of immediately re-probing.
    harness.monitor_state.lock().unwrap().connections.clear();
    thread::sleep(Duration::from_millis(50));

    // Pause / Resume / Toggle auto-block.
    handle.send(EngineCommand::PauseAutoBlock).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.auto_block);
    assert!(!load_config(dir.path()).unwrap().auto_block);

    handle.send(EngineCommand::ResumeAutoBlock).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.auto_block);
    assert!(load_config(dir.path()).unwrap().auto_block);

    handle.send(EngineCommand::ToggleAutoBlock).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.auto_block);

    // AdjustMaxLatency clamping.
    handle.send(EngineCommand::AdjustMaxLatency(50.0)).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        (s.config.max_latency_ms - 200.0).abs() < f64::EPSILON
    });
    handle
        .send(EngineCommand::AdjustMaxLatency(-5000.0))
        .unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        (s.config.max_latency_ms - 20.0).abs() < f64::EPSILON
    });
    handle
        .send(EngineCommand::AdjustMaxLatency(5000.0))
        .unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        (s.config.max_latency_ms - 2000.0).abs() < f64::EPSILON
    });
    assert!((load_config(dir.path()).unwrap().max_latency_ms - 2000.0).abs() < f64::EPSILON);

    // UnblockNode.
    handle.send(EngineCommand::UnblockNode(v4_1)).unwrap();
    let snap = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        s.nodes
            .iter()
            .any(|n| n.ip == v4_1 && n.status == NodeStatus::Expired && n.blocked_until.is_none())
    });
    assert!(
        snap.nodes
            .iter()
            .any(|n| n.ip == v4_1 && n.block_reason.is_none())
    );

    // ToggleIpv6 off unblocks active IPv6 nodes & subnets.
    handle.send(EngineCommand::ToggleIpv6).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        !s.config.enable_ipv6
            && s.nodes
                .iter()
                .any(|n| n.ip == v6_1 && n.status == NodeStatus::Expired)
            && s.subnets
                .iter()
                .any(|sub| sub.prefix == "2408:8000:1234::/48" && !sub.quarantined)
    });

    // UnblockSubnet on IPv4 subnet.
    handle
        .send(EngineCommand::UnblockSubnet("110.242.68.0/24".to_string()))
        .unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        s.subnets
            .iter()
            .any(|sub| sub.prefix == "110.242.68.0/24" && !sub.quarantined)
    });

    // ToggleSubnetQuarantine off unblocks remaining active quarantined subnets.
    handle.send(EngineCommand::ToggleSubnetQuarantine).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        !s.config.subnet_quarantine
            && s.subnets
                .iter()
                .any(|sub| sub.prefix == "110.242.69.0/24" && !sub.quarantined)
    });

    // ClearAll wipes nodes, subnets, and session firewall rules.
    handle.send(EngineCommand::ClearAll).unwrap();
    let snap = wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        s.nodes.is_empty() && s.subnets.is_empty() && s.active_block_count == 0
    });
    assert!(snap.nodes.is_empty());
    assert!(load_state(dir.path()).unwrap().nodes.is_empty());

    {
        let blocker = harness.blocker_state.lock().unwrap();
        assert!(blocker.unblocked_ips.contains(&v4_1));
        assert!(blocker.unblocked_ips.contains(&v6_1));
        assert!(
            blocker
                .unblocked_subnets
                .contains(&"2408:8000:1234::/48".to_string())
        );
        assert!(
            blocker
                .unblocked_subnets
                .contains(&"110.242.68.0/24".to_string())
        );
        assert!(
            blocker
                .unblocked_subnets
                .contains(&"110.242.69.0/24".to_string())
        );
        assert_eq!(blocker.clear_all_calls, 1);
    }

    // Shutdown command stops worker cleanly.
    handle.send(EngineCommand::Shutdown).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| !s.running);
    handle.shutdown();
}

#[test]
fn permission_denied_falls_back_to_observe_only_mode() {
    let dir = TempDirGuard::new("perm-denied");
    let harness = build_harness(true, true);

    harness.monitor_state.lock().unwrap().connections = vec![conn(1001, 55001, "1.1.1.1", 443)];

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("startup must not fail on PermissionDenied");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.nodes.len() == 1);
    assert!(!snap.platform.is_elevated);
    assert!(snap.events.iter().any(|e| {
        e.level == EventLevel::Warn
            && (e.message.to_lowercase().contains("admin")
                || e.message.to_lowercase().contains("sudo"))
    }));
    assert_eq!(snap.nodes[0].status, NodeStatus::Blocked);

    let blocker = harness.blocker_state.lock().unwrap();
    assert!(blocker.blocked_ips.is_empty());
    assert!(blocker.blocked_subnets.is_empty());
    drop(blocker);

    handle.shutdown();
}

#[test]
fn reinitializes_blocker_when_executable_is_discovered_later() {
    let dir = TempDirGuard::new("lazy-scope");
    let harness = build_harness(true, false);

    {
        let mut mon = harness.monitor_state.lock().unwrap();
        mon.pids.clear();
        mon.executable = None;
    }

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_ok(20.0, 2.0),
    )
    .expect("spawn engine");

    assert_eq!(harness.blocker_state.lock().unwrap().init_calls, vec![None]);
    assert_eq!(handle.snapshot().douyin_path, None);

    let discovered = PathBuf::from("/opt/douyin/douyin.exe");
    {
        let mut mon = harness.monitor_state.lock().unwrap();
        mon.pids = vec![4242];
        mon.executable = Some(discovered.clone());
    }

    wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.douyin_path.as_ref() == Some(&discovered)
    });

    let init_calls = harness.blocker_state.lock().unwrap().init_calls.clone();
    assert_eq!(init_calls, vec![None, Some(discovered)]);

    handle.shutdown();
}

#[test]
fn corrupt_state_file_starts_empty_with_warn_event() {
    let dir = TempDirGuard::new("corrupt-state");
    fs::write(dir.path().join("state.json"), "{ invalid json").expect("write corrupt state");

    let harness = build_harness(true, false);
    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: true,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_ok(20.0, 2.0),
    )
    .expect("spawn engine");

    let snap = handle.snapshot();
    assert!(snap.nodes.is_empty());
    assert!(snap.subnets.is_empty());
    assert!(snap.events.iter().any(|e| e.level == EventLevel::Warn));

    handle.shutdown();
}

#[test]
fn shutdown_and_drop_cancel_inflight_probes_and_release_blocker() {
    // 1. Explicit shutdown cancels a slow in-flight probe quickly (< 300ms) and calls blocker.shutdown().
    {
        let dir = TempDirGuard::new("shutdown-cancel");
        let harness = build_harness(true, false);
        harness.monitor_state.lock().unwrap().connections = vec![conn(1001, 56001, "1.1.1.1", 443)];

        let probe_started = Arc::new(AtomicBool::new(false));
        let started_clone = Arc::clone(&probe_started);

        let mut handle = spawn_engine_with_prober(
            EngineOptions {
                config: fast_config(),
                config_dir: dir.path().to_path_buf(),
                dry_run: false,
            },
            harness.platform,
            move |_ip, _port, _cfg, cancel| {
                started_clone.store(true, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
                metrics_dead()
            },
        )
        .expect("spawn engine");

        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while !probe_started.load(Ordering::SeqCst) && Instant::now() < wait_deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(probe_started.load(Ordering::SeqCst));

        let start = Instant::now();
        handle.shutdown();
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_millis(300),
            "shutdown took too long: {elapsed:?}"
        );
        assert!(!handle.snapshot().running);
        assert!(harness.blocker_state.lock().unwrap().shutdown_calls >= 1);
    }

    // 2. Dropping EngineHandle without calling shutdown() still invokes blocker.shutdown().
    {
        let dir = TempDirGuard::new("drop-shutdown");
        let harness = build_harness(true, false);
        let blocker_state = Arc::clone(&harness.blocker_state);

        let handle = spawn_engine_with_prober(
            EngineOptions {
                config: fast_config(),
                config_dir: dir.path().to_path_buf(),
                dry_run: false,
            },
            harness.platform,
            |_ip, _port, _cfg, _cancel| metrics_ok(15.0, 1.0),
        )
        .expect("spawn engine");

        drop(handle);
        assert!(blocker_state.lock().unwrap().shutdown_calls >= 1);
    }
}

#[test]
fn cancel_flag_cancels_inflight_probes_and_signals_shutdown() {
    let dir = TempDirGuard::new("cancel-flag");
    let harness = build_harness(true, false);
    harness.monitor_state.lock().unwrap().connections = vec![conn(1001, 57001, "1.1.1.1", 443)];

    let probe_started = Arc::new(AtomicBool::new(false));
    let started_clone = Arc::clone(&probe_started);

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: fast_config(),
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        move |_ip, _port, _cfg, cancel| {
            started_clone.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !cancel.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(10));
            }
            metrics_dead()
        },
    )
    .expect("spawn engine");

    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while !probe_started.load(Ordering::SeqCst) && Instant::now() < wait_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(probe_started.load(Ordering::SeqCst));
    assert!(!handle.is_cancelled());

    let start = Instant::now();
    let cancel_flag = handle.cancel_flag();
    cancel_flag.store(true, Ordering::SeqCst);
    let _ = handle.command_sender().send(EngineCommand::Shutdown);

    assert!(handle.is_cancelled());
    wait_for_snapshot(&handle, Duration::from_millis(300), |s| !s.running);
    assert!(start.elapsed() < Duration::from_millis(300));
    assert!(harness.blocker_state.lock().unwrap().shutdown_calls >= 1);

    handle.shutdown();
}

#[test]
fn enabling_runtime_toggles_reconciles_firewall_rules_and_subnet_escalation() {
    let dir = TempDirGuard::new("toggle-reconcile");
    let harness = build_harness(true, false);

    let v4_1: IpAddr = "110.242.68.1".parse().unwrap();
    let v4_2: IpAddr = "110.242.68.2".parse().unwrap();
    let v4_3: IpAddr = "110.242.68.3".parse().unwrap();
    let v6_persisted: IpAddr = "2408:8000:1234::9".parse().unwrap();
    let now = Utc::now();

    // Seed a non-expired blocked IPv6 node so toggling IPv6 on must reconcile it.
    let seeded = PersistedState {
        nodes: vec![NodeRecord {
            ip: v6_persisted,
            family: IpFamily::V6,
            subnet: subnet_prefix(v6_persisted),
            port: 443,
            status: NodeStatus::Blocked,
            metrics: Some(metrics_dead()),
            consecutive_bad: 1,
            active_connections: 0,
            first_seen: now,
            last_seen: now,
            last_probed: Some(now),
            blocked_at: Some(now),
            blocked_until: Some(now + chrono::Duration::minutes(30)),
            block_reason: Some("unreachable 0/5".to_string()),
        }],
        subnets: Vec::new(),
        updated_at: Some(now),
    };
    save_state(dir.path(), &seeded).expect("seed state");

    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 58001, "110.242.68.1", 443),
        conn(1001, 58002, "110.242.68.2", 443),
        conn(1001, 58003, "110.242.68.3", 443),
    ];

    let mut cfg = fast_config();
    cfg.auto_block = false;
    cfg.enable_ipv6 = false;
    cfg.subnet_quarantine = false;

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: cfg,
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("spawn engine");

    // 3 IPv4 nodes marked Blocked while auto-block and subnet quarantine are off.
    wait_for_snapshot(&handle, Duration::from_secs(3), |s| s.nodes.len() == 4);
    {
        let blocker = harness.blocker_state.lock().unwrap();
        assert!(blocker.blocked_ips.is_empty());
        assert!(blocker.blocked_subnets.is_empty());
    }

    // ResumeAutoBlock immediately applies the 3 IPv4 node blocks (not IPv6 yet).
    handle.send(EngineCommand::ResumeAutoBlock).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.auto_block);
    {
        let blocker = harness.blocker_state.lock().unwrap();
        assert!(blocker.blocked_ips.contains(&v4_1));
        assert!(blocker.blocked_ips.contains(&v4_2));
        assert!(blocker.blocked_ips.contains(&v4_3));
        assert!(!blocker.blocked_ips.contains(&v6_persisted));
        assert!(blocker.blocked_subnets.is_empty());
    }

    // ToggleSubnetQuarantine ON re-evaluates existing dead nodes and quarantines /24 immediately.
    handle.send(EngineCommand::ToggleSubnetQuarantine).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        s.config.subnet_quarantine
            && s.subnets
                .iter()
                .any(|sub| sub.prefix == "110.242.68.0/24" && sub.quarantined)
    });
    assert!(
        harness
            .blocker_state
            .lock()
            .unwrap()
            .blocked_subnets
            .contains(&"110.242.68.0/24".to_string())
    );

    // ToggleIpv6 ON reconciles the persisted non-expired IPv6 block immediately.
    handle.send(EngineCommand::ToggleIpv6).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| s.config.enable_ipv6);
    assert!(
        harness
            .blocker_state
            .lock()
            .unwrap()
            .blocked_ips
            .contains(&v6_persisted)
    );

    handle.shutdown();
}

#[test]
fn canonicalizes_ipv4_mapped_ipv6_connections_and_unblock_commands() {
    let dir = TempDirGuard::new("ipv4-mapped");
    let harness = build_harness(true, false);

    // Dual-stack AF_INET6 socket connections carrying IPv4-mapped addresses.
    harness.monitor_state.lock().unwrap().connections = vec![
        conn(1001, 59001, "::ffff:110.242.68.1", 443),
        conn(1001, 59002, "::ffff:110.242.68.2", 443),
        conn(1001, 59003, "::ffff:110.242.68.3", 443),
    ];

    // Even with IPv6 disabled, IPv4-mapped connections represent IPv4 traffic.
    let mut cfg = fast_config();
    cfg.enable_ipv6 = false;

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: cfg,
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_dead(),
    )
    .expect("spawn engine");

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.subnets
            .iter()
            .any(|sub| sub.prefix == "110.242.68.0/24" && sub.quarantined)
    });

    let canonical_1: IpAddr = "110.242.68.1".parse().unwrap();
    assert_eq!(snap.nodes.len(), 3);
    assert!(snap.nodes.iter().all(|n| n.family == IpFamily::V4));
    assert!(snap.nodes.iter().all(|n| n.subnet == "110.242.68.0/24"));
    assert!(snap.subnets.iter().all(|s| s.prefix != "::/48"));

    // Clear active connections before unblocking via mapped IPv6 form.
    harness.monitor_state.lock().unwrap().connections.clear();
    thread::sleep(Duration::from_millis(50));

    let mapped_1: IpAddr = "::ffff:110.242.68.1".parse().unwrap();
    handle.send(EngineCommand::UnblockNode(mapped_1)).unwrap();
    wait_for_snapshot(&handle, Duration::from_secs(2), |s| {
        s.nodes
            .iter()
            .any(|n| n.ip == canonical_1 && n.status == NodeStatus::Expired)
    });

    let blocker = harness.blocker_state.lock().unwrap();
    assert!(blocker.blocked_ips.contains(&canonical_1));
    assert!(blocker.unblocked_ips.contains(&canonical_1));
    assert_eq!(blocker.blocked_subnets, vec!["110.242.68.0/24".to_string()]);
    drop(blocker);

    handle.shutdown();
}

#[test]
fn clears_invalid_configured_executable_override_and_discovers_on_launch() {
    let dir = TempDirGuard::new("invalid-override");
    let harness = build_harness(true, false);

    {
        let mut mon = harness.monitor_state.lock().unwrap();
        mon.pids.clear();
        mon.executable = None;
    }

    let mut cfg = fast_config();
    cfg.douyin_path = Some(dir.path().join("missing-douyin.exe"));

    let mut handle = spawn_engine_with_prober(
        EngineOptions {
            config: cfg,
            config_dir: dir.path().to_path_buf(),
            dry_run: false,
        },
        harness.platform,
        |_ip, _port, _cfg, _cancel| metrics_ok(20.0, 2.0),
    )
    .expect("spawn engine");

    let initial = handle.snapshot();
    assert_eq!(initial.douyin_path, None);
    assert!(initial.events.iter().any(|e| e.level == EventLevel::Warn));
    assert_eq!(harness.blocker_state.lock().unwrap().init_calls, vec![None]);

    let discovered = PathBuf::from("/valid/douyin.exe");
    {
        let mut mon = harness.monitor_state.lock().unwrap();
        mon.pids = vec![7777];
        mon.executable = Some(discovered.clone());
    }

    let snap = wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.douyin_path.as_ref() == Some(&discovered)
    });
    assert!(
        snap.events
            .iter()
            .any(|e| e.level == EventLevel::Info && e.message.contains("Detected target process"))
    );
    assert_eq!(
        harness.blocker_state.lock().unwrap().init_calls,
        vec![None, Some(discovered)]
    );

    // Target exit emits a concise Info lifecycle event.
    harness.monitor_state.lock().unwrap().pids.clear();
    wait_for_snapshot(&handle, Duration::from_secs(3), |s| {
        s.douyin_pids.is_empty()
            && s.events
                .iter()
                .any(|e| e.level == EventLevel::Info && e.message.contains("exited"))
    });

    handle.shutdown();
}
