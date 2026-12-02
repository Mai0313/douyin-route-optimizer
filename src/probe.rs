use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::model::ProbeMetrics;

const INTER_ATTEMPT_DELAY: Duration = Duration::from_millis(50);
const CANCEL_POLL_STEP: Duration = Duration::from_millis(20);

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

fn round_tenths(value: f64) -> f64 {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Sleeps for `duration` in short increments, returning `false` immediately if `cancel` is set.
pub(crate) fn sleep_cancellable(duration: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(remaining.min(CANCEL_POLL_STEP));
    }
}

/// Computes summary latency and jitter statistics from successful RTT samples.
pub fn compute_metrics(samples_ms: &[f64], total: usize) -> ProbeMetrics {
    let mut valid: Vec<f64> = samples_ms
        .iter()
        .copied()
        .filter(|sample| sample.is_finite() && *sample >= 0.0)
        .collect();

    if valid.is_empty() {
        return ProbeMetrics {
            success: 0,
            total,
            median_ms: None,
            avg_ms: None,
            jitter_ms: None,
        };
    }

    valid.sort_by(f64::total_cmp);
    let success = valid.len();
    let lower_median = valid[(success - 1) / 2];
    let avg = valid.iter().sum::<f64>() / success as f64;
    let jitter = valid[success - 1] - valid[0];

    ProbeMetrics {
        success,
        total,
        median_ms: Some(round_tenths(lower_median)),
        avg_ms: Some(round_tenths(avg)),
        jitter_ms: Some(round_tenths(jitter)),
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
    if config.count == 0 {
        return compute_metrics(&[], 0);
    }

    let addr = SocketAddr::new(ip, port);
    let mut samples_ms = Vec::with_capacity(config.count);
    let mut attempted = 0usize;

    for attempt in 0..config.count {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        attempted += 1;
        let start = Instant::now();
        if let Ok(stream) = TcpStream::connect_timeout(&addr, config.timeout) {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            samples_ms.push(elapsed_ms);
            let _ = stream.shutdown(Shutdown::Both);
        }

        if attempt + 1 < config.count && !sleep_cancellable(INTER_ATTEMPT_DELAY, cancel) {
            break;
        }
    }

    compute_metrics(&samples_ms, attempted)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Arc;

    use super::*;

    mod compute_metrics_tests {
        use super::*;

        #[test]
        fn returns_none_for_empty_samples() {
            let metrics = compute_metrics(&[], 5);
            assert_eq!(metrics.success, 0);
            assert_eq!(metrics.total, 5);
            assert_eq!(metrics.median_ms, None);
            assert_eq!(metrics.avg_ms, None);
            assert_eq!(metrics.jitter_ms, None);
        }

        #[test]
        fn returns_zero_jitter_for_single_sample() {
            let metrics = compute_metrics(&[12.36], 3);
            assert_eq!(metrics.success, 1);
            assert_eq!(metrics.total, 3);
            assert_eq!(metrics.median_ms, Some(12.4));
            assert_eq!(metrics.avg_ms, Some(12.4));
            assert_eq!(metrics.jitter_ms, Some(0.0));
        }

        #[test]
        fn computes_lower_median_avg_jitter_with_rounding() {
            let metrics = compute_metrics(&[50.04, 10.14, 30.26, 20.05], 5);
            assert_eq!(metrics.success, 4);
            assert_eq!(metrics.total, 5);
            // Sorted: [10.14, 20.05, 30.26, 50.04]; lower median index = (4 - 1) / 2 = 1 -> 20.05 -> 20.1
            assert_eq!(metrics.median_ms, Some(20.1));
            // Avg: 110.49 / 4 = 27.6225 -> 27.6
            assert_eq!(metrics.avg_ms, Some(27.6));
            // Jitter: 50.04 - 10.14 = 39.9
            assert_eq!(metrics.jitter_ms, Some(39.9));
        }

        #[test]
        fn computes_odd_sample_median() {
            let metrics = compute_metrics(&[40.0, 10.0, 25.0], 3);
            assert_eq!(metrics.median_ms, Some(25.0));
            assert_eq!(metrics.avg_ms, Some(25.0));
            assert_eq!(metrics.jitter_ms, Some(30.0));
        }
    }

    mod tcp_probe_tests {
        use super::*;

        #[test]
        fn probes_reachable_local_listener() {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind local listener");
            let port = listener.local_addr().expect("listener addr").port();

            let accept_thread = thread::spawn(move || {
                for _ in 0..3 {
                    if let Ok((stream, _)) = listener.accept() {
                        drop(stream);
                    }
                }
            });

            let config = ProbeConfig {
                count: 3,
                timeout: Duration::from_millis(500),
            };
            let metrics = probe_tcp_endpoint(IpAddr::V4(Ipv4Addr::LOCALHOST), port, &config);
            accept_thread.join().expect("accept thread panicked");

            assert_eq!(metrics.total, 3);
            assert_eq!(metrics.success, 3);
            assert!(metrics.median_ms.is_some());
            assert!(metrics.avg_ms.is_some());
            assert!(metrics.jitter_ms.is_some());
        }

        #[test]
        fn probes_closed_local_port_as_failed() {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind temporary port");
            let port = listener.local_addr().expect("listener addr").port();
            drop(listener);

            let config = ProbeConfig {
                count: 2,
                timeout: Duration::from_millis(120),
            };
            let metrics = probe_tcp_endpoint(IpAddr::V4(Ipv4Addr::LOCALHOST), port, &config);

            assert_eq!(metrics.total, 2);
            assert_eq!(metrics.success, 0);
            assert_eq!(metrics.median_ms, None);
            assert_eq!(metrics.avg_ms, None);
            assert_eq!(metrics.jitter_ms, None);
        }

        #[test]
        fn respects_pre_cancelled_flag_without_connecting() {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind local listener");
            let port = listener.local_addr().expect("listener addr").port();
            let cancel = AtomicBool::new(true);
            let config = ProbeConfig {
                count: 5,
                timeout: Duration::from_millis(500),
            };

            let start = Instant::now();
            let metrics = probe_tcp_endpoint_cancellable(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                port,
                &config,
                &cancel,
            );

            assert_eq!(metrics.total, 0);
            assert_eq!(metrics.success, 0);
            assert!(start.elapsed() < Duration::from_millis(100));
        }

        #[test]
        fn cancels_mid_probe_between_attempts() {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind local listener");
            let port = listener.local_addr().expect("listener addr").port();
            let cancel = Arc::new(AtomicBool::new(false));
            let cancel_for_server = Arc::clone(&cancel);

            let accept_thread = thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    cancel_for_server.store(true, Ordering::Relaxed);
                    drop(stream);
                }
            });

            let config = ProbeConfig {
                count: 10,
                timeout: Duration::from_millis(500),
            };
            let metrics = probe_tcp_endpoint_cancellable(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                port,
                &config,
                &cancel,
            );
            accept_thread.join().expect("accept thread panicked");

            assert!(metrics.total >= 1);
            assert!(metrics.total < 10);
            assert_eq!(metrics.success, metrics.total);
        }

        #[test]
        fn probes_ipv6_loopback_when_supported() {
            let Ok(listener) = TcpListener::bind("[::1]:0") else {
                return;
            };
            let port = listener.local_addr().expect("ipv6 listener addr").port();

            let accept_thread = thread::spawn(move || {
                for _ in 0..2 {
                    if let Ok((stream, _)) = listener.accept() {
                        drop(stream);
                    }
                }
            });

            let config = ProbeConfig {
                count: 2,
                timeout: Duration::from_millis(500),
            };
            let metrics =
                probe_tcp_endpoint(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port, &config);
            accept_thread.join().expect("accept thread panicked");

            assert_eq!(metrics.total, 2);
            assert_eq!(metrics.success, 2);
        }
    }
}
