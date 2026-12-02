# Douyin Route Optimizer Agent Instructions

This repository implements `douyin-route-optimizer` (library crate `douyin_route_optimizer`, CLI binary `dro`), a cross-platform Douyin CDN route optimizer with a lightweight TUI and dynamic OS firewall blocking.

## Architecture Boundaries

- Keep the core library (`src/model.rs`, `src/config.rs`, `src/probe.rs`, `src/engine.rs`, `src/platform/`) strictly headless with no dependency on `src/tui/`, `ratatui`, or `crossterm`. Future GUI frontends must be able to depend on the headless library API without terminal coupling.
- Keep UI rendering and keyboard interaction isolated under `src/tui/`, and keep `src/main.rs` as a thin CLI entry point that wires configuration, signal handlers, engine lifecycle, and UI or headless execution.
- Keep OS-specific APIs isolated behind the traits in `src/platform/mod.rs` (`ConnectionMonitor`, `RouteBlocker`, `ProcessHelper`), with `src/platform/windows.rs`, `src/platform/macos.rs`, and `src/platform/unsupported.rs` cleanly separated so Linux CI and Docker builds succeed without OS-specific crates.

## Runtime Safety Invariants

- Run strictly in the foreground. Do not install background daemons, launch agents, Windows services, or auto-startup entries.
- Closing the terminal or receiving termination signals (`SIGINT`, `SIGTERM`, `SIGHUP`, Windows console close events) must exit the process promptly and release every firewall rule created by the session.
- Every `RouteBlocker` implementation must clean up its dynamic session or firewall anchor both in `shutdown()` and in `Drop`.
- Windows uses dynamic WFP sessions scoped to the target executable when known (`subnet_quarantine` defaults to `true`). macOS uses a dedicated `pf` anchor (`subnet_quarantine` defaults to `false` to avoid collateral blocking across unrelated apps).

## Build, Verification, and Release Conventions

- Keep `Cargo.toml` at version `0.0.0`; `build.rs` embeds git-derived version metadata and `.github/workflows/build_release.yml` injects the release version on `v*` tags.
- Keep existing template capabilities intact (`docker/`, `cli/nodejs/`, `cli/python/`, `.devcontainer/`, `.github/`, `Makefile`, `README*.md`, and all README badges).
- Never touch real user config directories, OS firewall state, or live processes in automated unit or integration tests; use temporary directories and mock or dry-run backends.
- Run these checks before opening or updating a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
cargo build --locked
cargo package --locked --allow-dirty
pre-commit run -a
```

- Use short English Conventional Commits for commit messages and PR titles, without implementation details.
