pub mod config;
pub mod engine;
pub mod model;
pub mod platform;
pub mod probe;
pub mod tui;

pub use config::{
    AppConfig, ConfigError, PersistedState, default_config_dir, load_config, load_state,
    save_config, save_state,
};
pub use engine::{EngineError, EngineHandle, EngineOptions, spawn_engine};
pub use model::{
    ActiveConnection, EngineCommand, EngineEvent, EngineSnapshot, EventLevel, IpFamily, NodeRecord,
    NodeStatus, PlatformInfo, ProbeMetrics, SubnetRecord, is_public_ip, parse_subnet_prefix,
    subnet_prefix,
};
pub use platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker, create_platform,
};
pub use probe::{ProbeConfig, compute_metrics, probe_tcp_endpoint};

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
