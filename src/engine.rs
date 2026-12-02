use std::path::PathBuf;
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use thiserror::Error;

use crate::config::{AppConfig, ConfigError};
use crate::model::{EngineCommand, EngineSnapshot};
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
        self.command_tx
            .send(cmd)
            .map_err(|_| EngineError::ChannelClosed)
    }

    /// Returns a cloned command sender for signal handlers or auxiliary controllers.
    pub fn command_sender(&self) -> mpsc::Sender<EngineCommand> {
        self.command_tx.clone()
    }

    /// Requests engine shutdown and waits for the engine thread to finish cleanup.
    pub fn shutdown(&mut self) {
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
    mut platform: PlatformBackend,
) -> Result<EngineHandle, EngineError> {
    let initial_snapshot = EngineSnapshot {
        running: true,
        auto_block: options.config.auto_block,
        dry_run: options.dry_run,
        platform: platform.info.clone(),
        config: options.config.clone(),
        douyin_pids: Vec::new(),
        douyin_path: options.config.douyin_path.clone(),
        nodes: Vec::new(),
        subnets: Vec::new(),
        active_block_count: 0,
        events: Vec::new(),
    };

    let snapshot = Arc::new(RwLock::new(initial_snapshot));
    let worker_snapshot = Arc::clone(&snapshot);
    let (command_tx, command_rx) = mpsc::channel();

    let join_handle = thread::Builder::new()
        .name("dro-engine".to_string())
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
        join_handle: Some(join_handle),
    })
}
