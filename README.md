<div align="center" markdown="1">

# Douyin Route Optimizer

[![Crates.io](https://img.shields.io/crates/v/douyin-route-optimizer?logo=rust&style=flat-square&color=E05D44)](https://crates.io/crates/douyin-route-optimizer) [![Crates.io Downloads](https://img.shields.io/crates/d/douyin-route-optimizer?logo=rust&style=flat-square)](https://crates.io/crates/douyin-route-optimizer) [![npm version](https://img.shields.io/npm/v/douyin-route-optimizer?logo=npm&style=flat-square&color=CB3837)](https://www.npmjs.com/package/douyin-route-optimizer) [![npm downloads](https://img.shields.io/npm/dt/douyin-route-optimizer?logo=npm&style=flat-square)](https://www.npmjs.com/package/douyin-route-optimizer) [![PyPI version](https://img.shields.io/pypi/v/douyin-route-optimizer?logo=python&style=flat-square&color=3776AB)](https://pypi.org/project/douyin-route-optimizer/) [![PyPI downloads](https://img.shields.io/pypi/dm/douyin-route-optimizer?logo=python&style=flat-square)](https://pypi.org/project/douyin-route-optimizer/) [![rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white&style=flat-square)](https://www.rust-lang.org/) [![tests](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/test.yml?label=tests&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/test.yml) [![code-quality](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/code-quality-check.yml?label=code-quality&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/code-quality-check.yml) [![license](https://img.shields.io/badge/License-MIT-green.svg?labelColor=gray&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/tree/main?tab=License-1-ov-file) [![PRs](https://img.shields.io/badge/PRs-welcome-brightgreen.svg?style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/pulls)

</div>

Cross-platform Douyin CDN route optimizer with a lightweight TUI and dynamic OS firewall blocking.

Other Languages: [English](README.md) | [繁體中文](README.zh-TW.md) | [简体中文](README.zh-CN.md)

## Highlights

- Monitors active Douyin TCP connections and probes CDN node latency, jitter, and reachability.
- Dynamically blocks slow or unstable CDN nodes using native OS firewalls (Windows Filtering Platform per-app rules on Windows, `pf` anchor rules on macOS).
- Runs strictly in the foreground with no background daemon or auto-startup; closing the terminal exits cleanly and releases every firewall rule created by the session.
- Separates the headless core library (`douyin_route_optimizer`) from the lightweight TUI (`dro`) so future GUI frontends can share the same engine.
- Supports `--dry-run` mode for safe inspection without modifying OS firewall rules.

## Installation

Prebuilt binaries and registry packages (GitHub Releases, crates.io, npm, and PyPI) are published when `v*` release tags are cut. Until the first release is published, build from source with Cargo:

```bash
git clone https://github.com/Mai0313/douyin-route-optimizer.git
cd douyin-route-optimizer
cargo build --release --locked
```

Once published, the `dro` CLI can also be installed via Cargo, npm, or PyPI:

```bash
cargo install douyin-route-optimizer
# or
npm install -g douyin-route-optimizer
# or
uv tool install douyin-route-optimizer
```

## Usage

```bash
# Run with the interactive TUI (requires Administrator on Windows or sudo on macOS for live blocking)
dro

# Inspect connections and latency probes without modifying OS firewall rules
dro --dry-run

# Display version and build metadata
dro --version
```

## Version Information

The binary embeds dynamic build metadata via `build.rs`, including git tag version, commit count, short hash, dirty state, and Rust/Cargo versions.

Example output:

```text
dro v0.1.0-2-gf4ae332-dirty
Built with Rust 1.99.1 and Cargo 1.99.1
```

## Docker

```bash
docker build -f docker/Dockerfile --target prod -t ghcr.io/mai0313/douyin-route-optimizer:latest .
docker run --rm ghcr.io/mai0313/douyin-route-optimizer:latest --version
```

## Development

Contributor setup, commands, tests, code conventions, CI, and release details live in [CONTRIBUTING.md](./.github/CONTRIBUTING.md). Architecture and runtime invariants are documented in [AGENTS.md](AGENTS.md).

## License

MIT (see [LICENSE](LICENSE)).
