#[cfg(target_os = "macos")]
pub mod macos;
pub mod unsupported;
#[cfg(windows)]
pub mod windows;

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{ActiveConnection, PlatformInfo};

/// Errors produced by OS-specific monitoring, firewall, or process operations.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("unsupported platform operation: {0}")]
    Unsupported(String),
    #[error("insufficient privileges: {0}")]
    PermissionDenied(String),
    #[error("invalid platform input: {0}")]
    InvalidInput(String),
    #[error("external command failed: {0}")]
    CommandFailed(String),
    #[error("OS error: {0}")]
    OsError(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Static and runtime capabilities reported by a [`RouteBlocker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockerCapabilities {
    pub backend_name: String,
    pub is_elevated: bool,
    pub per_app_blocking: bool,
    pub supports_ipv6: bool,
    pub supports_subnet_blocking: bool,
}

/// Discovers target application processes and their active outbound TCP connections.
pub trait ConnectionMonitor: Send {
    /// Returns active process IDs matching `target_process`.
    fn find_target_pids(&self, target_process: &str) -> Result<Vec<u32>, PlatformError>;

    /// Resolves the target application's executable path, preferring `override_path` when valid.
    fn find_target_executable(
        &self,
        target_process: &str,
        override_path: Option<&Path>,
    ) -> Result<Option<PathBuf>, PlatformError>;

    /// Lists active TCP connections belonging to the specified `pids`.
    fn list_tcp_connections(&self, pids: &[u32]) -> Result<Vec<ActiveConnection>, PlatformError>;
}

/// Dynamic OS firewall blocker scoped to the current foreground session.
///
/// Implementations must release all firewall rules both in [`RouteBlocker::shutdown`]
/// and inside `Drop`.
pub trait RouteBlocker: Send {
    /// Checks backend availability and elevation status without mutating OS firewall state.
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError>;

    /// Initializes the dynamic firewall session or anchor.
    ///
    /// On Windows, `app_path` scopes WFP filters to the target executable when known.
    fn initialize(&mut self, app_path: Option<&Path>) -> Result<(), PlatformError>;

    /// Blocks outbound traffic to a single remote IP address.
    fn block_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError>;

    /// Removes a previously added IP block rule.
    fn unblock_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError>;

    /// Blocks outbound traffic to a CIDR subnet prefix (for example `1.2.3.0/24` or `2408:8000:1234::/48`).
    fn block_subnet(&mut self, subnet: &str) -> Result<(), PlatformError>;

    /// Removes a previously added subnet block rule.
    fn unblock_subnet(&mut self, subnet: &str) -> Result<(), PlatformError>;

    /// Clears all IP and subnet rules created during this session.
    fn clear_all(&mut self) -> Result<(), PlatformError>;

    /// Releases all rules and tears down the dynamic firewall session or anchor.
    fn shutdown(&mut self) -> Result<(), PlatformError>;

    /// Returns backend capabilities.
    fn capabilities(&self) -> BlockerCapabilities;
}

/// Platform helper for nudging target application network subprocesses to reconnect.
pub trait ProcessHelper: Send {
    /// Restarts matching network utility subprocesses and returns the count restarted.
    fn restart_network_service(
        &self,
        target_process: &str,
        pids: &[u32],
    ) -> Result<usize, PlatformError>;
}

/// Bundled platform components constructed by [`create_platform`].
///
/// Dropping `PlatformBackend` invokes [`RouteBlocker::shutdown`] so session firewall
/// rules are released even on early exits.
pub struct PlatformBackend {
    pub monitor: Box<dyn ConnectionMonitor>,
    pub blocker: Box<dyn RouteBlocker>,
    pub process_helper: Box<dyn ProcessHelper>,
    pub info: PlatformInfo,
}

impl Drop for PlatformBackend {
    fn drop(&mut self) {
        let _ = self.blocker.shutdown();
    }
}

/// Creates the platform backend for the current operating system.
///
/// When `dry_run` is `true`, live OS connection monitoring stays active while firewall
/// mutations and process restarts use in-memory/no-op implementations.
pub fn create_platform(target_process: &str, dry_run: bool) -> PlatformBackend {
    #[cfg(windows)]
    {
        windows::create_backend(target_process, dry_run)
    }
    #[cfg(target_os = "macos")]
    {
        macos::create_backend(target_process, dry_run)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        unsupported::create_backend(target_process, dry_run)
    }
}
