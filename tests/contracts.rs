//! Integration tests for the headless `routeopt` library contract surface.

use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use routeopt::core::config::{AppConfig, load_config, save_config};
use routeopt::core::engine::{EngineOptions, spawn_engine};
use routeopt::core::model::{IpFamily, is_public_ip, parse_subnet_prefix, subnet_prefix};
use routeopt::platform::create_platform;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "routeopt-contract-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create contract test temp dir");
        Self(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ip_helpers_classify_public_families_and_subnets() {
    let v4: IpAddr = "110.242.68.66".parse().unwrap();
    let v6: IpAddr = "2408:8000:1234::99".parse().unwrap();
    let mapped_v4: IpAddr = "::ffff:110.242.68.66".parse().unwrap();
    let private_v4: IpAddr = "192.168.1.10".parse().unwrap();

    assert!(is_public_ip(v4));
    assert!(is_public_ip(v6));
    assert!(is_public_ip(mapped_v4));
    assert!(!is_public_ip(private_v4));

    assert_eq!(IpFamily::from_ip(v4), IpFamily::V4);
    assert_eq!(IpFamily::from_ip(mapped_v4), IpFamily::V4);
    assert_eq!(IpFamily::from_ip(v6), IpFamily::V6);

    assert_eq!(subnet_prefix(v4), "110.242.68.0/24");
    assert_eq!(subnet_prefix(v6), "2408:8000:1234::/48");
    assert_eq!(subnet_prefix(mapped_v4), "110.242.68.0/24");
    assert_eq!(
        parse_subnet_prefix("110.242.68.0/24"),
        Some(("110.242.68.0".parse().unwrap(), 24))
    );
}

#[test]
fn config_defaults_are_generic_and_persist_only_config_json() {
    let dir = TempDirGuard::new("config");
    let config = AppConfig::default();
    assert!(config.targets.is_empty());
    assert!(config.app_paths.is_empty());
    assert_eq!(config.ports, vec![443]);

    save_config(&dir.0, &config).unwrap();
    assert_eq!(load_config(&dir.0).unwrap(), config);
    assert!(dir.0.join("config.json").exists());
    assert!(!dir.0.join("state.json").exists());
}

#[test]
fn dry_run_engine_starts_and_shuts_down_cleanly() {
    let dir = TempDirGuard::new("dry-run");
    let config = AppConfig::default();
    let platform = create_platform(true);
    let options = EngineOptions {
        config,
        config_dir: dir.0.clone(),
        dry_run: true,
    };

    let mut engine = spawn_engine(options, platform).unwrap();
    let snap = engine.snapshot();
    assert!(snap.running);
    assert!(snap.dry_run);
    assert!(!engine.is_cancelled());

    engine.shutdown();
    assert!(!engine.snapshot().running);
    assert!(engine.is_cancelled());
}
