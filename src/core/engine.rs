use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use thiserror::Error;

use crate::core::config::{AppConfig, ConfigError};
use crate::core::model::{EngineCommand, EngineSnapshot, ProbeMetrics, TargetInfo};
use crate::core::probe::{ProbeConfig, probe_tcp_endpoint_cancellable};
use crate::platform::{PlatformBackend, PlatformError};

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
    mut platform: PlatformBackend,
    prober: F,
) -> Result<EngineHandle, EngineError>
where
    F: Fn(IpAddr, u16, &ProbeConfig, &AtomicBool) -> ProbeMetrics + Send + Sync + 'static,
{
    let _ = prober;
    let cancel = Arc::new(AtomicBool::new(false));
    let targets = options
        .config
        .targets
        .iter()
        .map(|name| TargetInfo {
            name: name.clone(),
            pids: Vec::new(),
            executable: options.config.app_paths.get(name).cloned(),
        })
        .collect();

    let initial_snapshot = EngineSnapshot {
        running: true,
        auto_block: options.config.auto_block,
        dry_run: options.dry_run,
        platform: platform.info.clone(),
        config: options.config.clone(),
        targets,
        nodes: Vec::new(),
        subnets: Vec::new(),
        active_block_count: 0,
        events: Vec::new(),
    };

    let snapshot = Arc::new(RwLock::new(initial_snapshot));
    let worker_snapshot = Arc::clone(&snapshot);
    let worker_cancel = Arc::clone(&cancel);
    let (command_tx, command_rx) = mpsc::channel();

    let join_handle = thread::Builder::new()
        .name("routeopt-engine".to_string())
        .spawn(move || {
            while let Ok(cmd) = command_rx.recv() {
                if matches!(cmd, EngineCommand::Shutdown) {
                    break;
                }
            }
            let _ = platform.blocker.shutdown();
            if let Ok(mut guard) = worker_snapshot.write() {
                guard.running = false;
            }
        })
        .map_err(|err| EngineError::Platform(PlatformError::Io(err)))?;

    Ok(EngineHandle {
        command_tx,
        snapshot,
        cancel: worker_cancel,
        join_handle: Some(join_handle),
    })
}
