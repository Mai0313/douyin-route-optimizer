use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use douyin_route_optimizer::{
    EngineOptions, create_platform, default_config_dir, load_config, spawn_engine, tui,
};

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
    if cli.no_auto_block {
        config.auto_block = false;
    }
    if cli.no_ipv6 {
        config.enable_ipv6 = false;
    }

    let platform = create_platform(&config.target_process, cli.dry_run);
    let options = EngineOptions {
        config,
        config_dir,
        dry_run: cli.dry_run,
    };

    let mut engine = match spawn_engine(options, platform) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("Error starting engine: {err}");
            return ExitCode::FAILURE;
        }
    };

    if cli.headless {
        engine.shutdown();
        return ExitCode::SUCCESS;
    }

    if let Err(err) = tui::run_tui(engine) {
        eprintln!("TUI error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
