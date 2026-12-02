use std::net::IpAddr;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::core::model::ProbeMetrics;

/// Parameters controlling active TCP endpoint latency probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeConfig {
    pub count: usize,
    pub timeout: Duration,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            count: 5,
            timeout: Duration::from_millis(900),
        }
    }
}

/// Computes summary latency and jitter statistics from successful RTT samples.
pub fn compute_metrics(samples_ms: &[f64], total: usize) -> ProbeMetrics {
    let _ = samples_ms;
    ProbeMetrics {
        success: 0,
        total,
        median_ms: None,
        avg_ms: None,
        jitter_ms: None,
    }
}

/// Probes a remote TCP endpoint `config.count` times and returns aggregated metrics.
pub fn probe_tcp_endpoint(ip: IpAddr, port: u16, config: &ProbeConfig) -> ProbeMetrics {
    let cancel = AtomicBool::new(false);
    probe_tcp_endpoint_cancellable(ip, port, config, &cancel)
}

/// Probes a remote TCP endpoint `config.count` times while honoring `cancel`.
pub fn probe_tcp_endpoint_cancellable(
    ip: IpAddr,
    port: u16,
    config: &ProbeConfig,
    cancel: &AtomicBool,
) -> ProbeMetrics {
    let _ = (ip, port, cancel);
    compute_metrics(&[], config.count)
}
