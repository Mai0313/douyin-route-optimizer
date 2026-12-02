use std::net::IpAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use clap::Parser;
use douyin_route_optimizer::{
    EngineCommand, EngineEvent, EngineHandle, EngineOptions, EventLevel, ProbeConfig,
    create_platform, default_config_dir, load_config, probe_tcp_endpoint, spawn_engine, tui,
};

const PROBE_PORT: u16 = 443;
const HEADLESS_POLL_INTERVAL: Duration = Duration::from_millis(250);
#[cfg(windows)]
const CONSOLE_CLOSE_TIMEOUT: Duration = Duration::from_secs(4);

struct ShutdownGuard {
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl ShutdownGuard {
    fn new(done: Arc<(Mutex<bool>, Condvar)>) -> Self {
        Self { done }
    }
}

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.done;
        let mut finished = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        *finished = true;
        cvar.notify_all();
    }
}

/// Cross-platform Douyin CDN route optimizer.
#[derive(Debug, Parser)]
#[command(
    name = "dro",
    about = "Cross-platform Douyin CDN route optimizer with a lightweight TUI and dynamic OS firewall blocking",
    disable_version_flag = true
)]
struct Cli {
    /// Print build version metadata and exit.
    #[arg(short = 'V', long = "version")]
    version: bool,

    /// Monitor connections and probe nodes without modifying OS firewall rules.
    #[arg(long)]
    dry_run: bool,

    /// Run without the interactive TUI.
    #[arg(long)]
    headless: bool,

    /// Override the target process name to monitor.
    #[arg(long)]
    target: Option<String>,

    /// Override the target executable path used for per-app firewall filtering.
    #[arg(long)]
    douyin_path: Option<PathBuf>,

    /// Override the directory used for config.json and state.json.
    #[arg(long)]
    config_dir: Option<PathBuf>,

    /// Override the maximum latency threshold in milliseconds.
    #[arg(long)]
    max_latency: Option<f64>,

    /// Override the block cooldown duration in minutes.
    #[arg(long)]
    cooldown: Option<u64>,

    /// Run a one-shot TCP 443 probe against an IP without modifying firewall rules.
    #[arg(long, value_name = "IP")]
    probe: Option<IpAddr>,

    /// Start with automatic blocking paused.
    #[arg(long)]
    no_auto_block: bool,

    /// Disable IPv6 monitoring and blocking.
    #[arg(long)]
    no_ipv6: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.version {
        println!("dro v{}", douyin_route_optimizer::version());
        println!(
            "Built with Rust {} and Cargo {}",
            douyin_route_optimizer::rust_version(),
            douyin_route_optimizer::cargo_version()
        );
        return ExitCode::SUCCESS;
    }

    if let Some(ip) = cli.probe {
        return run_one_shot_probe(ip);
    }

    let config_dir = match cli.config_dir {
        Some(dir) => dir,
        None => match default_config_dir() {
            Ok(dir) => dir,
            Err(err) => {
                eprintln!("Error: {err}");
                return ExitCode::FAILURE;
            }
        },
    };

    let mut config = match load_config(&config_dir) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("Error loading config: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(target) = cli.target {
        config.target_process = target;
    }
    if let Some(path) = cli.douyin_path {
        config.douyin_path = Some(path);
    }
    if let Some(max_latency) = cli.max_latency {
        config.max_latency_ms = max_latency;
    }
    if let Some(cooldown) = cli.cooldown {
        config.cooldown_minutes = cooldown;
    }
    if cli.no_auto_block {
        config.auto_block = false;
    }
    if cli.no_ipv6 {
        config.enable_ipv6 = false;
    }

    let shutdown_done = Arc::new((Mutex::new(false), Condvar::new()));
    let shutdown_guard = ShutdownGuard::new(Arc::clone(&shutdown_done));

    let platform = create_platform(&config.target_process, cli.dry_run);
    let options = EngineOptions {
        config,
        config_dir,
        dry_run: cli.dry_run,
    };

    let engine = match spawn_engine(options, platform) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("Error starting engine: {err}");
            return ExitCode::FAILURE;
        }
    };

    let stop_flag = Arc::new(AtomicBool::new(false));
    install_signal_handlers(&stop_flag, &engine, &shutdown_done);

    let exit_code = if cli.headless {
        run_headless(engine, &stop_flag);
        ExitCode::SUCCESS
    } else if let Err(err) = tui::run_tui(engine) {
        eprintln!("TUI error: {err}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    };

    drop(shutdown_guard);
    exit_code
}

fn run_one_shot_probe(ip: IpAddr) -> ExitCode {
    let config = ProbeConfig::default();
    println!(
        "Probing {ip}:{PROBE_PORT} ({} attempts, timeout {}ms)...",
        config.count,
        config.timeout.as_millis()
    );

    let metrics = probe_tcp_endpoint(ip, PROBE_PORT, &config);
    let pct = metrics.success_rate() * 100.0;
    println!("Success: {}/{} ({pct:.0}%)", metrics.success, metrics.total);
    println!("Median:  {}", format_optional_ms(metrics.median_ms));
    println!("Average: {}", format_optional_ms(metrics.avg_ms));
    println!("Jitter:  {}", format_optional_ms(metrics.jitter_ms));

    if metrics.success > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn format_optional_ms(value: Option<f64>) -> String {
    match value {
        Some(ms) => format!("{ms:.1} ms"),
        None => "N/A".to_string(),
    }
}

fn install_signal_handlers(
    stop_flag: &Arc<AtomicBool>,
    engine: &EngineHandle,
    shutdown_done: &Arc<(Mutex<bool>, Condvar)>,
) {
    let ctrlc_stop = Arc::clone(stop_flag);
    let ctrlc_cancel = engine.cancel_flag();
    let ctrlc_tx = engine.command_sender();
    if let Err(err) = ctrlc::set_handler(move || {
        ctrlc_stop.store(true, Ordering::SeqCst);
        ctrlc_cancel.store(true, Ordering::SeqCst);
        let _ = ctrlc_tx.send(EngineCommand::Shutdown);
    }) {
        eprintln!("Warning: failed to install termination signal handler: {err}");
    }

    // Register after ctrlc because Windows invokes SetConsoleCtrlHandler callbacks in LIFO order.
    #[cfg(windows)]
    {
        let close_stop = Arc::clone(stop_flag);
        let close_cancel = engine.cancel_flag();
        let close_tx = engine.command_sender();
        if let Err(err) = douyin_route_optimizer::platform::windows::install_console_close_handler(
            move || {
                close_stop.store(true, Ordering::SeqCst);
                close_cancel.store(true, Ordering::SeqCst);
                let _ = close_tx.send(EngineCommand::Shutdown);
            },
            Arc::clone(shutdown_done),
            CONSOLE_CLOSE_TIMEOUT,
        ) {
            eprintln!("Warning: failed to install Windows console close handler: {err}");
        }
    }

    #[cfg(not(windows))]
    let _ = shutdown_done;
}

fn run_headless(mut engine: EngineHandle, stop_flag: &AtomicBool) {
    let initial = engine.snapshot();
    println!(
        "dro v{} headless mode | backend: {} | target: {} | dry-run: {}",
        douyin_route_optimizer::version(),
        initial.platform.backend_name,
        initial.platform.target_process,
        initial.dry_run
    );

    let mut last_printed: Option<EngineEvent> = None;
    loop {
        let snapshot = engine.snapshot();
        for event in new_events(&snapshot.events, &last_printed) {
            print_event(event);
            last_printed = Some(event.clone());
        }

        if stop_flag.load(Ordering::SeqCst) || engine.is_cancelled() || !snapshot.running {
            break;
        }

        thread::sleep(HEADLESS_POLL_INTERVAL);
    }

    engine.shutdown();
    let final_snapshot = engine.snapshot();
    for event in new_events(&final_snapshot.events, &last_printed) {
        print_event(event);
    }
}

fn new_events<'a>(
    events: &'a [EngineEvent],
    last_printed: &Option<EngineEvent>,
) -> &'a [EngineEvent] {
    let Some(last) = last_printed else {
        return events;
    };
    if let Some(pos) = events.iter().rposition(|ev| ev == last) {
        &events[pos + 1..]
    } else {
        events
    }
}

fn print_event(event: &EngineEvent) {
    let level = match event.level {
        EventLevel::Info => "INFO",
        EventLevel::Warn => "WARN",
        EventLevel::Error => "ERROR",
        EventLevel::Action => "ACTION",
    };
    println!(
        "[{}] [{level:<6}] {}",
        event.timestamp.format("%H:%M:%S"),
        event.message
    );
}

#[cfg(test)]
mod tests {
    use chrono::{TimeDelta, Utc};

    use super::*;

    #[test]
    fn parses_cooldown_and_probe_flags() {
        let cli = Cli::try_parse_from([
            "dro",
            "--dry-run",
            "--headless",
            "--target",
            "douyin",
            "--max-latency",
            "120",
            "--cooldown",
            "45",
            "--probe",
            "2408:8000:1234::1",
            "--no-auto-block",
            "--no-ipv6",
        ])
        .expect("cli parse");

        assert!(cli.dry_run);
        assert!(cli.headless);
        assert_eq!(cli.target.as_deref(), Some("douyin"));
        assert_eq!(cli.max_latency, Some(120.0));
        assert_eq!(cli.cooldown, Some(45));
        assert_eq!(cli.probe, Some("2408:8000:1234::1".parse().unwrap()));
        assert!(cli.no_auto_block);
        assert!(cli.no_ipv6);
    }

    #[test]
    fn slices_new_events_across_sliding_window() {
        let now = Utc::now();
        let e1 = EngineEvent {
            timestamp: now,
            level: EventLevel::Info,
            message: "first".to_string(),
        };
        let e2 = EngineEvent {
            timestamp: now + TimeDelta::seconds(1),
            level: EventLevel::Action,
            message: "second".to_string(),
        };
        let e3 = EngineEvent {
            timestamp: now + TimeDelta::seconds(2),
            level: EventLevel::Warn,
            message: "third".to_string(),
        };

        assert_eq!(new_events(&[e1.clone(), e2.clone()], &None).len(), 2);
        assert!(new_events(&[e1.clone(), e2.clone()], &Some(e2.clone())).is_empty());
        assert_eq!(
            new_events(&[e2.clone(), e3.clone()], &Some(e2.clone())),
            &[e3]
        );
    }

    #[test]
    fn shutdown_guard_notifies_waiters_on_drop() {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let guard = ShutdownGuard::new(Arc::clone(&done));
        assert!(!*done.0.lock().unwrap());
        drop(guard);
        assert!(*done.0.lock().unwrap());
    }
}
