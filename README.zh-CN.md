<div align="center" markdown="1">

# routeopt

[![Crates.io](https://img.shields.io/crates/v/routeopt?logo=rust&style=flat-square&color=E05D44)](https://crates.io/crates/routeopt) [![Crates.io Downloads](https://img.shields.io/crates/d/routeopt?logo=rust&style=flat-square)](https://crates.io/crates/routeopt) [![npm version](https://img.shields.io/npm/v/routeopt?logo=npm&style=flat-square&color=CB3837)](https://www.npmjs.com/package/routeopt) [![npm downloads](https://img.shields.io/npm/dt/routeopt?logo=npm&style=flat-square)](https://www.npmjs.com/package/routeopt) [![PyPI version](https://img.shields.io/pypi/v/routeopt?logo=python&style=flat-square&color=3776AB)](https://pypi.org/project/routeopt/) [![PyPI downloads](https://img.shields.io/pypi/dm/routeopt?logo=python&style=flat-square)](https://pypi.org/project/routeopt/) [![rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white&style=flat-square)](https://www.rust-lang.org/) [![tests](https://img.shields.io/github/actions/workflow/status/Mai0313/routeopt/test.yml?label=tests&logo=github&style=flat-square)](https://github.com/Mai0313/routeopt/actions/workflows/test.yml) [![code-quality](https://img.shields.io/github/actions/workflow/status/Mai0313/routeopt/code-quality-check.yml?label=code-quality&logo=github&style=flat-square)](https://github.com/Mai0313/routeopt/actions/workflows/code-quality-check.yml) [![license](https://img.shields.io/badge/License-MIT-green.svg?labelColor=gray&style=flat-square)](https://github.com/Mai0313/routeopt/tree/main?tab=License-1-ov-file) [![PRs](https://img.shields.io/badge/PRs-welcome-brightgreen.svg?style=flat-square)](https://github.com/Mai0313/routeopt/pulls)

</div>

Route Optimizer (`routeopt`) 是一款跨平台 CDN 路线优化工具，内置支持鼠标操作的 TUI 与动态操作系统防火墙封锁机制。

其他语言: [English](README.md) | [繁體中文](README.zh-TW.md) | [简体中文](README.zh-CN.md)

## 特色

- 支持同时监测多个目标进程与自定义端口的 TCP 连接，并探测各 CDN 节点的延迟、抖动与连通率。
- 通过原生操作系统防火墙动态封锁高延迟或不稳定的 CDN 节点（Windows 使用 WFP 进程级过滤规则，macOS 使用 `pf` anchor 规则）。
- 仅在前台运行且封锁与冷却严格限定在当前会话中，不安装后台守护进程或开机自启动；退出或关闭终端时会自动释放本次创建的全部防火墙规则，下次启动保持干净状态。
- 无界面核心与平台层 (`src/core/`、`src/platform/`) 与 TUI (`src/tui/`)、CLI (`src/cli/`) 完全解耦，便于后续扩展桌面 GUI。
- 支持 `--dry-run` 模式，在不修改系统防火墙规则的情况下观察连接与探测结果。

## 安装方式

预编译二进制与包仓库（GitHub Releases、crates.io、npm 与 PyPI）会在推送 `v*` 标签时发布。在首次发布前，请先通过 Cargo 从源码构建：

```bash
git clone https://github.com/Mai0313/routeopt.git
cd routeopt
cargo build --release --locked
```

发布后也可通过 Cargo、npm 或 PyPI 安装 `routeopt` 命令：

```bash
cargo install routeopt
# 或
npm install -g routeopt
# 或
uv tool install routeopt
```

## 使用方式

```bash
# 启动交互式 TUI（实际封锁需在 Windows 使用管理员权限或在 macOS 使用 sudo）
routeopt --target douyin

# 仅监测连接与延迟探测，不写入防火墙规则
routeopt --target douyin --dry-run

# 指定多个端口进行监测
routeopt --target douyin --port 443 --port 8443

# 显示版本与构建信息
routeopt --version
```

## 版本信息

可执行文件会通过 `build.rs` 自动嵌入构建时的 Git 标签、提交数、短哈希、工作目录状态，以及 Rust 与 Cargo 版本。

输出示例：

```text
routeopt v0.1.0-2-gf4ae332-dirty
Built with Rust 1.99.1 and Cargo 1.99.1
```

## Docker

```bash
docker build -f docker/Dockerfile --target prod -t ghcr.io/mai0313/routeopt:latest .
docker run --rm ghcr.io/mai0313/routeopt:latest --version
```

## 开发

开发环境配置、常用命令、测试、代码规范、CI 与发布流程请参阅 [CONTRIBUTING.md](./.github/CONTRIBUTING.md)，架构边界与运行时约束请参阅 [AGENTS.md](AGENTS.md)。

## 授权

MIT（详见 [LICENSE](LICENSE)）。
