use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{NodeRecord, SubnetRecord};

const APP_DIR_NAME: &str = "douyin-route-optimizer";
const CONFIG_FILE_NAME: &str = "config.json";
const STATE_FILE_NAME: &str = "state.json";

/// Errors returned when loading or saving configuration and state files.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("unable to determine default configuration directory")]
    ConfigDirUnavailable,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Persistent user configuration for the optimizer engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub target_process: String,
    pub douyin_path: Option<PathBuf>,
    pub auto_block: bool,
    pub enable_ipv6: bool,
    pub subnet_quarantine: bool,
    pub cooldown_minutes: u64,
    pub max_latency_ms: f64,
    pub immediate_bad_latency_ms: f64,
    pub max_jitter_ms: f64,
    pub immediate_bad_jitter_ms: f64,
    pub min_success_rate: f64,
    pub probe_count: usize,
    pub probe_timeout_ms: u64,
    pub poll_interval_ms: u64,
    pub restart_network_service: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            target_process: "douyin".to_string(),
            douyin_path: None,
            auto_block: true,
            enable_ipv6: true,
            // Default to per-app subnet quarantine on Windows WFP, off on macOS global pf.
            subnet_quarantine: cfg!(windows),
            cooldown_minutes: 30,
            max_latency_ms: 150.0,
            immediate_bad_latency_ms: 300.0,
            max_jitter_ms: 100.0,
            immediate_bad_jitter_ms: 150.0,
            min_success_rate: 0.8,
            probe_count: 5,
            probe_timeout_ms: 900,
            poll_interval_ms: 1000,
            restart_network_service: cfg!(windows),
        }
    }
}

/// Serializable node and subnet history saved between sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub nodes: Vec<NodeRecord>,
    pub subnets: Vec<SubnetRecord>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Returns the platform-standard configuration directory for `douyin-route-optimizer`.
pub fn default_config_dir() -> Result<PathBuf, ConfigError> {
    let base = dirs::config_dir().ok_or(ConfigError::ConfigDirUnavailable)?;
    Ok(base.join(APP_DIR_NAME))
}

/// Loads `config.json` from `dir`, returning [`AppConfig::default`] when absent.
pub fn load_config(dir: &Path) -> Result<AppConfig, ConfigError> {
    let path = dir.join(CONFIG_FILE_NAME);
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let content = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&content)?)
}

/// Saves `config` to `config.json` inside `dir`, creating parent directories as needed.
pub fn save_config(dir: &Path, config: &AppConfig) -> Result<(), ConfigError> {
    fs::create_dir_all(dir)?;
    let path = dir.join(CONFIG_FILE_NAME);
    let content = serde_json::to_string_pretty(config)?;
    fs::write(path, content)?;
    Ok(())
}

/// Loads `state.json` from `dir`, returning [`PersistedState::default`] when absent.
pub fn load_state(dir: &Path) -> Result<PersistedState, ConfigError> {
    let path = dir.join(STATE_FILE_NAME);
    if !path.exists() {
        return Ok(PersistedState::default());
    }
    let content = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&content)?)
}

/// Saves `state` to `state.json` inside `dir`, creating parent directories as needed.
pub fn save_state(dir: &Path, state: &PersistedState) -> Result<(), ConfigError> {
    fs::create_dir_all(dir)?;
    let path = dir.join(STATE_FILE_NAME);
    let content = serde_json::to_string_pretty(state)?;
    fs::write(path, content)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        std::env::temp_dir().join(format!(
            "dro-config-test-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    mod defaults {
        use super::*;

        #[test]
        fn matches_expected_thresholds() {
            let cfg = AppConfig::default();
            assert_eq!(cfg.target_process, "douyin");
            assert_eq!(cfg.douyin_path, None);
            assert!(cfg.auto_block);
            assert!(cfg.enable_ipv6);
            assert_eq!(cfg.subnet_quarantine, cfg!(windows));
            assert_eq!(cfg.cooldown_minutes, 30);
            assert_eq!(cfg.max_latency_ms, 150.0);
            assert_eq!(cfg.immediate_bad_latency_ms, 300.0);
            assert_eq!(cfg.max_jitter_ms, 100.0);
            assert_eq!(cfg.immediate_bad_jitter_ms, 150.0);
            assert_eq!(cfg.min_success_rate, 0.8);
            assert_eq!(cfg.probe_count, 5);
            assert_eq!(cfg.probe_timeout_ms, 900);
            assert_eq!(cfg.poll_interval_ms, 1000);
            assert_eq!(cfg.restart_network_service, cfg!(windows));
        }
    }

    mod persistence {
        use super::*;

        #[test]
        fn loads_defaults_when_files_missing() {
            let dir = unique_temp_dir("missing");
            let cfg = load_config(&dir).unwrap();
            let state = load_state(&dir).unwrap();
            assert_eq!(cfg, AppConfig::default());
            assert_eq!(state, PersistedState::default());
        }

        #[test]
        fn round_trips_config_and_state() {
            let dir = unique_temp_dir("roundtrip");
            let cfg = AppConfig {
                max_latency_ms: 120.0,
                cooldown_minutes: 45,
                ..AppConfig::default()
            };
            save_config(&dir, &cfg).unwrap();
            let loaded_cfg = load_config(&dir).unwrap();
            assert_eq!(loaded_cfg, cfg);

            let state = PersistedState {
                nodes: Vec::new(),
                subnets: Vec::new(),
                updated_at: Some(Utc::now()),
            };
            save_state(&dir, &state).unwrap();
            let loaded_state = load_state(&dir).unwrap();
            assert_eq!(loaded_state, state);

            let _ = fs::remove_dir_all(&dir);
        }
    }
}
