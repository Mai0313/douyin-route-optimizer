use std::collections::HashSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use crate::core::model::{ActiveConnection, PlatformInfo, parse_subnet_prefix};
use crate::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker,
};

/// No-op connection monitor used on unsupported operating systems.
#[derive(Debug, Default)]
pub struct UnsupportedMonitor;

impl ConnectionMonitor for UnsupportedMonitor {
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

/// Stub route blocker used on unsupported operating systems.
#[derive(Debug, Default)]
pub struct UnsupportedBlocker;

impl RouteBlocker for UnsupportedBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, _ports: &[u16]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!(
            "live firewall blocking is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn block_ip(
        &mut self,
        _app_path: Option<&Path>,
        _ip: IpAddr,
        _port: u16,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!(
            "block_ip is not supported on {}",
            std::env::consts::OS
        )))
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
        Err(PlatformError::Unsupported(format!(
            "block_subnet is not supported on {}",
            std::env::consts::OS
        )))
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
        Ok(())
    }

    fn capabilities(&self) -> BlockerCapabilities {
        BlockerCapabilities {
            backend_name: "unsupported".to_string(),
            is_elevated: false,
            per_app_blocking: false,
            supports_ipv6: false,
            supports_subnet_blocking: false,
        }
    }
}

impl Drop for UnsupportedBlocker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// In-memory route blocker used for `--dry-run` mode and automated tests.
#[derive(Debug, Default)]
pub struct DryRunBlocker {
    initialized: bool,
    ports: Vec<u16>,
    blocked_ips: HashSet<(Option<PathBuf>, IpAddr, u16)>,
    blocked_subnets: HashSet<(Option<PathBuf>, String, u16)>,
}

impl DryRunBlocker {
    /// Returns the currently blocked `(app_path, ip, port)` tuples tracked in memory.
    pub fn blocked_ips(&self) -> &HashSet<(Option<PathBuf>, IpAddr, u16)> {
        &self.blocked_ips
    }

    /// Returns the currently blocked `(app_path, subnet, port)` tuples tracked in memory.
    pub fn blocked_subnets(&self) -> &HashSet<(Option<PathBuf>, String, u16)> {
        &self.blocked_subnets
    }

    /// Returns the ports registered via [`RouteBlocker::initialize`].
    pub fn initialized_ports(&self) -> &[u16] {
        &self.ports
    }
}

impl RouteBlocker for DryRunBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, ports: &[u16]) -> Result<(), PlatformError> {
        self.ports = ports.to_vec();
        self.initialized = true;
        Ok(())
    }

    fn block_ip(
        &mut self,
        app_path: Option<&Path>,
        ip: IpAddr,
        port: u16,
    ) -> Result<(), PlatformError> {
        self.blocked_ips
            .insert((app_path.map(Path::to_path_buf), ip.to_canonical(), port));
        Ok(())
    }

    fn unblock_ip(
        &mut self,
        app_path: Option<&Path>,
        ip: IpAddr,
        port: u16,
    ) -> Result<(), PlatformError> {
        self.blocked_ips
            .remove(&(app_path.map(Path::to_path_buf), ip.to_canonical(), port));
        Ok(())
    }

    fn block_subnet(
        &mut self,
        app_path: Option<&Path>,
        subnet: &str,
        port: u16,
    ) -> Result<(), PlatformError> {
        if parse_subnet_prefix(subnet).is_none() {
            return Err(PlatformError::InvalidInput(format!(
                "invalid CIDR subnet: {subnet}"
            )));
        }
        self.blocked_subnets
            .insert((app_path.map(Path::to_path_buf), subnet.to_string(), port));
        Ok(())
    }

    fn unblock_subnet(
        &mut self,
        app_path: Option<&Path>,
        subnet: &str,
        port: u16,
    ) -> Result<(), PlatformError> {
        self.blocked_subnets
            .remove(&(app_path.map(Path::to_path_buf), subnet.to_string(), port));
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), PlatformError> {
        self.blocked_ips.clear();
        self.blocked_subnets.clear();
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.clear_all()?;
        self.ports.clear();
        self.initialized = false;
        Ok(())
    }

    fn capabilities(&self) -> BlockerCapabilities {
        BlockerCapabilities {
            backend_name: "dry-run".to_string(),
            is_elevated: true,
            per_app_blocking: false,
            supports_ipv6: true,
            supports_subnet_blocking: true,
        }
    }
}

impl Drop for DryRunBlocker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// No-op process helper used for `--dry-run` mode and unsupported platforms.
#[derive(Debug, Default)]
pub struct NoopProcessHelper;

impl ProcessHelper for NoopProcessHelper {
    fn restart_network_service(
        &self,
        _target_process: &str,
        _pids: &[u32],
    ) -> Result<usize, PlatformError> {
        Ok(0)
    }
}

/// Creates a fallback [`PlatformBackend`] for unsupported operating systems.
pub fn create_backend(dry_run: bool) -> PlatformBackend {
    let blocker: Box<dyn RouteBlocker> = if dry_run {
        Box::new(DryRunBlocker::default())
    } else {
        Box::new(UnsupportedBlocker)
    };
    let caps = blocker.capabilities();
    PlatformBackend {
        monitor: Box::new(UnsupportedMonitor),
        blocker,
        process_helper: Box::new(NoopProcessHelper),
        info: PlatformInfo {
            os: std::env::consts::OS.to_string(),
            backend_name: caps.backend_name,
            is_elevated: caps.is_elevated,
            per_app_blocking: caps.per_app_blocking,
            supports_ipv6: caps.supports_ipv6,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod dry_run_blocker {
        use super::*;

        #[test]
        fn tracks_and_clears_ip_and_subnet_blocks() {
            let mut blocker = DryRunBlocker::default();
            blocker.initialize(&[443, 8443]).unwrap();
            assert_eq!(blocker.initialized_ports(), &[443, 8443]);

            let app = PathBuf::from("/usr/bin/demo");
            let ip: IpAddr = "1.1.1.1".parse().unwrap();
            blocker.block_ip(Some(&app), ip, 443).unwrap();
            blocker
                .block_subnet(Some(&app), "1.1.1.0/24", 8443)
                .unwrap();
            assert!(
                blocker
                    .blocked_ips()
                    .contains(&(Some(app.clone()), ip, 443))
            );
            assert!(blocker.blocked_subnets().contains(&(
                Some(app.clone()),
                "1.1.1.0/24".to_string(),
                8443
            )));

            blocker.unblock_ip(Some(&app), ip, 443).unwrap();
            assert!(!blocker.blocked_ips().contains(&(Some(app), ip, 443)));

            blocker.shutdown().unwrap();
            assert!(blocker.blocked_subnets().is_empty());
            assert!(blocker.initialized_ports().is_empty());
        }

        #[test]
        fn rejects_invalid_subnet() {
            let mut blocker = DryRunBlocker::default();
            let err = blocker.block_subnet(None, "not-a-cidr", 443).unwrap_err();
            assert!(matches!(err, PlatformError::InvalidInput(_)));
        }
    }
}
