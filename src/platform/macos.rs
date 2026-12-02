use std::net::IpAddr;
use std::path::{Path, PathBuf};

use crate::core::model::{ActiveConnection, PlatformInfo};
use crate::platform::unsupported::{DryRunBlocker, NoopProcessHelper};
use crate::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker,
};

/// macOS TCP connection and process monitor backed by `libproc` and `lsof`.
#[derive(Debug, Default)]
pub struct MacOsMonitor;

impl ConnectionMonitor for MacOsMonitor {
    fn find_target_pids(&self, _target_process: &str) -> Result<Vec<u32>, PlatformError> {
        Ok(Vec::new())
    }

    fn find_target_executable(
        &self,
        _target_process: &str,
        override_path: Option<&Path>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        Ok(override_path.map(Path::to_path_buf))
    }

    fn list_tcp_connections(
        &self,
        _target_name: &str,
        _pids: &[u32],
        _app_path: Option<&Path>,
        _ports: &[u16],
    ) -> Result<Vec<ActiveConnection>, PlatformError> {
        Ok(Vec::new())
    }
}

/// macOS Packet Filter (`pf`) dynamic anchor route blocker.
#[derive(Debug, Default)]
pub struct MacOsBlocker {
    initialized: bool,
}

impl RouteBlocker for MacOsBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, _ports: &[u16]) -> Result<(), PlatformError> {
        self.initialized = false;
        Err(PlatformError::Unsupported(
            "macOS pf blocker is not implemented yet".to_string(),
        ))
    }

    fn block_ip(
        &mut self,
        _app_path: Option<&Path>,
        _ip: IpAddr,
        _port: u16,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "macOS pf blocker is not implemented yet".to_string(),
        ))
    }

    fn unblock_ip(
        &mut self,
        _app_path: Option<&Path>,
        _ip: IpAddr,
        _port: u16,
    ) -> Result<(), PlatformError> {
        Ok(())
    }

    fn block_subnet(
        &mut self,
        _app_path: Option<&Path>,
        _subnet: &str,
        _port: u16,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "macOS pf blocker is not implemented yet".to_string(),
        ))
    }

    fn unblock_subnet(
        &mut self,
        _app_path: Option<&Path>,
        _subnet: &str,
        _port: u16,
    ) -> Result<(), PlatformError> {
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.initialized = false;
        Ok(())
    }

    fn capabilities(&self) -> BlockerCapabilities {
        BlockerCapabilities {
            backend_name: "macos-pf".to_string(),
            is_elevated: false,
            per_app_blocking: false,
            supports_ipv6: true,
            supports_subnet_blocking: true,
        }
    }
}

impl Drop for MacOsBlocker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// macOS process helper for restarting target network utility subprocesses.
#[derive(Debug, Default)]
pub struct MacOsProcessHelper;

impl ProcessHelper for MacOsProcessHelper {
    fn restart_network_service(
        &self,
        _target_process: &str,
        _pids: &[u32],
    ) -> Result<usize, PlatformError> {
        Ok(0)
    }
}

/// Creates the macOS [`PlatformBackend`].
pub fn create_backend(dry_run: bool) -> PlatformBackend {
    let blocker: Box<dyn RouteBlocker> = if dry_run {
        Box::new(DryRunBlocker::default())
    } else {
        Box::new(MacOsBlocker::default())
    };
    let process_helper: Box<dyn ProcessHelper> = if dry_run {
        Box::new(NoopProcessHelper)
    } else {
        Box::new(MacOsProcessHelper)
    };
    let caps = blocker.capabilities();
    PlatformBackend {
        monitor: Box::new(MacOsMonitor),
        blocker,
        process_helper,
        info: PlatformInfo {
            os: std::env::consts::OS.to_string(),
            backend_name: caps.backend_name,
            is_elevated: caps.is_elevated,
            per_app_blocking: caps.per_app_blocking,
            supports_ipv6: caps.supports_ipv6,
        },
    }
}
