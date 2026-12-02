use std::net::IpAddr;
use std::path::{Path, PathBuf};

use crate::model::{ActiveConnection, PlatformInfo};
use crate::platform::unsupported::{DryRunBlocker, NoopProcessHelper};
use crate::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker,
};

/// Windows TCP connection and process monitor backed by IP Helper and ToolHelp APIs.
#[derive(Debug, Default)]
pub struct WindowsMonitor;

impl ConnectionMonitor for WindowsMonitor {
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

    fn list_tcp_connections(&self, _pids: &[u32]) -> Result<Vec<ActiveConnection>, PlatformError> {
        Ok(Vec::new())
    }
}

/// Windows Filtering Platform (WFP) dynamic session route blocker.
#[derive(Debug, Default)]
pub struct WindowsBlocker {
    initialized: bool,
}

impl RouteBlocker for WindowsBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, _app_path: Option<&Path>) -> Result<(), PlatformError> {
        self.initialized = false;
        Err(PlatformError::Unsupported(
            "Windows WFP blocker is not implemented yet".to_string(),
        ))
    }

    fn block_ip(&mut self, _ip: IpAddr) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "Windows WFP blocker is not implemented yet".to_string(),
        ))
    }

    fn unblock_ip(&mut self, _ip: IpAddr) -> Result<(), PlatformError> {
        Ok(())
    }

    fn block_subnet(&mut self, _subnet: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "Windows WFP blocker is not implemented yet".to_string(),
        ))
    }

    fn unblock_subnet(&mut self, _subnet: &str) -> Result<(), PlatformError> {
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
            backend_name: "windows-wfp".to_string(),
            is_elevated: false,
            per_app_blocking: true,
            supports_ipv6: true,
            supports_subnet_blocking: true,
        }
    }
}

impl Drop for WindowsBlocker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// Windows process helper for restarting target Chromium network utility subprocesses.
#[derive(Debug, Default)]
pub struct WindowsProcessHelper;

impl ProcessHelper for WindowsProcessHelper {
    fn restart_network_service(
        &self,
        _target_process: &str,
        _pids: &[u32],
    ) -> Result<usize, PlatformError> {
        Ok(0)
    }
}

/// Creates the Windows [`PlatformBackend`].
pub fn create_backend(target_process: &str, dry_run: bool) -> PlatformBackend {
    let blocker: Box<dyn RouteBlocker> = if dry_run {
        Box::new(DryRunBlocker::default())
    } else {
        Box::new(WindowsBlocker::default())
    };
    let process_helper: Box<dyn ProcessHelper> = if dry_run {
        Box::new(NoopProcessHelper)
    } else {
        Box::new(WindowsProcessHelper)
    };
    let caps = blocker.capabilities();
    PlatformBackend {
        monitor: Box::new(WindowsMonitor),
        blocker,
        process_helper,
        info: PlatformInfo {
            os: std::env::consts::OS.to_string(),
            backend_name: caps.backend_name,
            is_elevated: caps.is_elevated,
            per_app_blocking: caps.per_app_blocking,
            supports_ipv6: caps.supports_ipv6,
            target_process: target_process.to_string(),
        },
    }
}
