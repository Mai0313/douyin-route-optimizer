use std::collections::HashSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use crate::model::{ActiveConnection, PlatformInfo, parse_subnet_prefix};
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

    fn list_tcp_connections(&self, _pids: &[u32]) -> Result<Vec<ActiveConnection>, PlatformError> {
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

    fn initialize(&mut self, _app_path: Option<&Path>) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!(
            "live firewall blocking is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn block_ip(&mut self, _ip: IpAddr) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!(
            "block_ip is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn unblock_ip(&mut self, _ip: IpAddr) -> Result<(), PlatformError> {
        Ok(())
    }

    fn block_subnet(&mut self, _subnet: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!(
            "block_subnet is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn unblock_subnet(&mut self, _subnet: &str) -> Result<(), PlatformError> {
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
    blocked_ips: HashSet<IpAddr>,
    blocked_subnets: HashSet<String>,
}

impl DryRunBlocker {
    /// Returns the currently blocked IPs tracked in memory.
    pub fn blocked_ips(&self) -> &HashSet<IpAddr> {
        &self.blocked_ips
    }

    /// Returns the currently blocked CIDR subnets tracked in memory.
    pub fn blocked_subnets(&self) -> &HashSet<String> {
        &self.blocked_subnets
    }
}

impl RouteBlocker for DryRunBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        Ok(self.capabilities())
    }

    fn initialize(&mut self, _app_path: Option<&Path>) -> Result<(), PlatformError> {
        self.initialized = true;
        Ok(())
    }

    fn block_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        self.blocked_ips.insert(ip);
        Ok(())
    }

    fn unblock_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        self.blocked_ips.remove(&ip);
        Ok(())
    }

    fn block_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        if parse_subnet_prefix(subnet).is_none() {
            return Err(PlatformError::InvalidInput(format!(
                "invalid CIDR subnet: {subnet}"
            )));
        }
        self.blocked_subnets.insert(subnet.to_string());
        Ok(())
    }

    fn unblock_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        self.blocked_subnets.remove(subnet);
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), PlatformError> {
        self.blocked_ips.clear();
        self.blocked_subnets.clear();
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.clear_all()?;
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
pub fn create_backend(target_process: &str, dry_run: bool) -> PlatformBackend {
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
            target_process: target_process.to_string(),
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
            blocker.initialize(None).unwrap();

            let ip: IpAddr = "1.1.1.1".parse().unwrap();
            blocker.block_ip(ip).unwrap();
            blocker.block_subnet("1.1.1.0/24").unwrap();
            assert!(blocker.blocked_ips().contains(&ip));
            assert!(blocker.blocked_subnets().contains("1.1.1.0/24"));

            blocker.unblock_ip(ip).unwrap();
            assert!(!blocker.blocked_ips().contains(&ip));

            blocker.shutdown().unwrap();
            assert!(blocker.blocked_subnets().is_empty());
        }

        #[test]
        fn rejects_invalid_subnet() {
            let mut blocker = DryRunBlocker::default();
            let err = blocker.block_subnet("not-a-cidr").unwrap_err();
            assert!(matches!(err, PlatformError::InvalidInput(_)));
        }
    }
}
