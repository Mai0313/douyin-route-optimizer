<div align="center" markdown="1">

# Douyin Route Optimizer

[![Crates.io](https://img.shields.io/crates/v/douyin-route-optimizer?logo=rust&style=flat-square&color=E05D44)](https://crates.io/crates/douyin-route-optimizer) [![Crates.io Downloads](https://img.shields.io/crates/d/douyin-route-optimizer?logo=rust&style=flat-square)](https://crates.io/crates/douyin-route-optimizer) [![npm version](https://img.shields.io/npm/v/douyin-route-optimizer?logo=npm&style=flat-square&color=CB3837)](https://www.npmjs.com/package/douyin-route-optimizer) [![npm downloads](https://img.shields.io/npm/dt/douyin-route-optimizer?logo=npm&style=flat-square)](https://www.npmjs.com/package/douyin-route-optimizer) [![PyPI version](https://img.shields.io/pypi/v/douyin-route-optimizer?logo=python&style=flat-square&color=3776AB)](https://pypi.org/project/douyin-route-optimizer/) [![PyPI downloads](https://img.shields.io/pypi/dm/douyin-route-optimizer?logo=python&style=flat-square)](https://pypi.org/project/douyin-route-optimizer/) [![rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white&style=flat-square)](https://www.rust-lang.org/) [![tests](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/test.yml?label=tests&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/test.yml) [![code-quality](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/code-quality-check.yml?label=code-quality&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/code-quality-check.yml) [![license](https://img.shields.io/badge/License-MIT-green.svg?labelColor=gray&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/tree/main?tab=License-1-ov-file) [![PRs](https://img.shields.io/badge/PRs-welcome-brightgreen.svg?style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/pulls)

</div>

跨平台抖音 CDN 路线优化工具，内置轻量级 TUI 与动态操作系统防火墙封锁机制。

其他语言: [English](README.md) | [繁體中文](README.zh-TW.md) | [简体中文](README.zh-CN.md)

## 特色

- 实时监测抖音 TCP 连接，并探测各 CDN 节点的延迟、抖动与连通率。
- 通过原生操作系统防火墙动态封锁高延迟或不稳定的 CDN 节点（Windows 使用 WFP 进程级过滤规则，macOS 使用 `pf` anchor 规则）。
- 仅在前台运行，不安装后台守护进程或开机自启动；关闭终端时会自动退出并释放本次创建的全部防火墙规则。
- 核心库 (`douyin_route_optimizer`) 与终端界面 (`dro`) 完全解耦，便于后续扩展桌面 GUI。
- 支持 `--dry-run` 模式，在不修改系统防火墙规则的情况下观察连接与探测结果。

## 安装方式

预编译二进制与包仓库（GitHub Releases、crates.io、npm 与 PyPI）会在推送 `v*` 标签时发布。在首次发布前，请先通过 Cargo 从源码构建：

```bash
git clone https://github.com/Mai0313/douyin-route-optimizer.git
cd douyin-route-optimizer
cargo build --release --locked
```

发布后也可通过 Cargo、npm 或 PyPI 安装 `dro` 命令：

```bash
cargo install douyin-route-optimizer
# 或
npm install -g douyin-route-optimizer
# 或
uv tool install douyin-route-optimizer
```

## 使用方式

```bash
# 启动交互式 TUI（实际封锁需在 Windows 使用管理员权限或在 macOS 使用 sudo）
dro

# 仅监测连接与延迟探测，不写入防火墙规则
dro --dry-run

# 以无界面模式运行，将引擎事件实时输出到标准输出
dro --headless

# 单次探测指定 IP 的 TCP 443 延迟与抖动，不修改防火墙规则
dro --probe 1.1.1.1

# 显示版本与构建信息
dro --version
```

### CLI 参数

| 参数                          | 说明                                                            |
| ----------------------------- | --------------------------------------------------------------- |
| `-V`, `--version`             | 显示构建版本信息并退出。                                        |
| `--dry-run`                   | 监测连接与探测节点，但不修改操作系统防火墙规则。                |
| `--headless`                  | 不启动交互式 TUI，改为将引擎事件输出到标准输出。                |
| `--target <TARGET>`           | 覆盖要监测的目标进程名称（默认为 `douyin`）。                   |
| `--douyin-path <DOUYIN_PATH>` | 覆盖进程级防火墙过滤所使用的目标可执行文件路径。                |
| `--config-dir <CONFIG_DIR>`   | 覆盖存放 `config.json` 与 `state.json` 的配置目录。             |
| `--max-latency <MAX_LATENCY>` | 覆盖最大延迟阈值（毫秒，默认为 `150`）。                        |
| `--cooldown <COOLDOWN>`       | 覆盖节点封锁冷却时间（分钟，默认为 `30`）。                     |
| `--probe <IP>`                | 对指定 IP 执行单次 TCP 443 探测，不修改防火墙规则也不启动 TUI。 |
| `--no-auto-block`             | 启动时先暂停自动封锁。                                          |
| `--no-ipv6`                   | 禁用 IPv6 连接监测与封锁。                                      |

### TUI 快捷键

| 按键                     | 功能                                         |
| ------------------------ | -------------------------------------------- |
| `q` / `Esc` / `Ctrl+C`   | 安全退出程序并释放本次创建的全部防火墙规则。 |
| `Up` / `k`, `Down` / `j` | 在 CDN 节点列表中上下移动选中项。            |
| `Space`                  | 切换自动封锁开关（`ACTIVE` / `PAUSED`）。    |
| `u`                      | 解除当前选中已封锁节点的封锁。               |
| `c`                      | 清除全部生效中的节点封锁与子网隔离规则。     |
| `6`                      | 切换 IPv6 监测与封锁开关。                   |
| `s`                      | 切换子网隔离（IPv4 `/24`、IPv6 `/48`）。     |
| `+` / `=` / `-`          | 以 `25ms` 为步长调高或调低最大延迟阈值。     |

## 版本信息

可执行文件会通过 `build.rs` 自动嵌入构建时的 Git 标签、提交数、短哈希、工作目录状态，以及 Rust 与 Cargo 版本。

输出示例：

```text
dro v0.1.0-2-gf4ae332-dirty
Built with Rust 1.99.1 and Cargo 1.99.1
```

## Docker

```bash
docker build -f docker/Dockerfile --target prod -t ghcr.io/mai0313/douyin-route-optimizer:latest .
docker run --rm ghcr.io/mai0313/douyin-route-optimizer:latest --version
```

## 开发

开发环境配置、常用命令、测试、代码规范、CI 与发布流程请参阅 [CONTRIBUTING.md](./.github/CONTRIBUTING.md)，架构边界与运行时约束请参阅 [AGENTS.md](AGENTS.md)。

## 授权

MIT（详见 [LICENSE](LICENSE)）。
