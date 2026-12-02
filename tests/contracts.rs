//! Integration tests for the headless library contract surface.

use std::net::IpAddr;

use douyin_route_optimizer::{
    AppConfig, EngineOptions, create_platform, is_public_ip, spawn_engine, subnet_prefix,
};

#[test]
fn ip_helpers_classify_public_and_subnets() {
    let v4: IpAddr = "110.242.68.66".parse().unwrap();
    let v6: IpAddr = "2408:8000:1234::99".parse().unwrap();
    let private_v4: IpAddr = "192.168.1.10".parse().unwrap();

    assert!(is_public_ip(v4));
    assert!(is_public_ip(v6));
    assert!(!is_public_ip(private_v4));
    assert_eq!(subnet_prefix(v4), "110.242.68.0/24");
    assert_eq!(subnet_prefix(v6), "2408:8000:1234::/48");
}

#[test]
fn dry_run_engine_starts_and_shuts_down_cleanly() {
    let config = AppConfig::default();
    let platform = create_platform(&config.target_process, true);
    let options = EngineOptions {
        config,
        config_dir: std::env::temp_dir().join("dro-integration-contract-test"),
        dry_run: true,
    };

    let mut engine = spawn_engine(options, platform).unwrap();
    let snap = engine.snapshot();
    assert!(snap.running);
    assert!(snap.dry_run);

    engine.shutdown();
    assert!(!engine.snapshot().running);
}
