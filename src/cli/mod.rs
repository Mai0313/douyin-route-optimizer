use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use crate::core::config::{default_config_dir, load_config};
use crate::core::engine::{EngineOptions, spawn_engine};
use crate::platform::create_platform;
use crate::tui;

/// Cross-platform CDN route optimizer.
#[derive(Debug, Parser)]
#[command(
    name = "routeopt",
    about = "Cross-platform CDN route optimizer with a mouse-driven TUI and dynamic OS firewall blocking",
    disable_version_flag = true
)]
pub struct Cli {
    /// Print build version metadata and exit.
    #[arg(short = 'V', long = "version")]
    pub version: bool,

    /// Monitor connections and probe nodes without modifying OS firewall rules.
    #[arg(long)]
    pub dry_run: bool,

    /// Run without the interactive TUI.
    #[arg(long)]
    pub headless: bool,

    /// Target process name(s) to monitor (repeatable).
    #[arg(long = "target")]
    pub targets: Vec<String>,

    /// Remote TCP port(s) to monitor (repeatable).
    #[arg(long = "port")]
    pub ports: Vec<u16>,

    /// Override the directory used for config.json.
    #[arg(long)]
    pub config_dir: Option<PathBuf>,

    /// Override the maximum latency threshold in milliseconds.
    #[arg(long)]
    pub max_latency: Option<f64>,

    /// Start with automatic blocking paused.
    #[arg(long)]
    pub no_auto_block: bool,

    /// Disable IPv6 monitoring and blocking.
    #[arg(long)]
    pub no_ipv6: bool,
}

/// Executes the `routeopt` CLI entry point.
pub fn run() -> ExitCode {
    let cli = Cli::parse();

    if cli.version {
        println!("routeopt v{}", crate::version());
        println!(
            "Built with Rust {} and Cargo {}",
            crate::rust_version(),
            crate::cargo_version()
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

    if !cli.targets.is_empty() {
        config.targets = cli.targets;
    }
    if !cli.ports.is_empty() {
        config.ports = cli.ports;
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

    let platform = create_platform(cli.dry_run);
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
