pub mod cli;
pub mod core;
pub mod platform;
pub mod tui;

pub use crate::core::config::{
    AppConfig, ConfigError, default_config_dir, load_config, save_config,
};
pub use crate::core::engine::{
    EngineError, EngineHandle, EngineOptions, spawn_engine, spawn_engine_with_prober,
};
pub use crate::core::model::{
    ActiveConnection, EngineCommand, EngineEvent, EngineSnapshot, EventLevel, IpFamily, NodeRecord,
    NodeStatus, PlatformInfo, ProbeMetrics, SubnetRecord, TargetInfo, is_public_ip,
    parse_subnet_prefix, subnet_prefix,
};
pub use crate::core::probe::{
    ProbeConfig, compute_metrics, probe_tcp_endpoint, probe_tcp_endpoint_cancellable,
};
pub use crate::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker, create_platform,
};

/// Returns the build version string including git metadata.
pub fn version() -> &'static str {
    env!("BUILD_VERSION")
}

/// Returns the Rust version used to compile this crate.
pub fn rust_version() -> &'static str {
    env!("BUILD_RUST_VERSION")
}

/// Returns the Cargo version used to compile this crate.
pub fn cargo_version() -> &'static str {
    env!("BUILD_CARGO_VERSION")
}

#[cfg(test)]
mod tests {
    mod version_info {
        use super::super::*;

        #[test]
        fn version_is_populated() {
            assert!(!version().is_empty());
        }

        #[test]
        fn rust_version_is_populated() {
            assert!(!rust_version().is_empty());
        }

        #[test]
        fn cargo_version_is_populated() {
            assert!(!cargo_version().is_empty());
        }
    }
}
