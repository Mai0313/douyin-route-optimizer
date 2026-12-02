<div align="center" markdown="1">

# Douyin Route Optimizer

[![Crates.io](https://img.shields.io/crates/v/douyin-route-optimizer?logo=rust&style=flat-square&color=E05D44)](https://crates.io/crates/douyin-route-optimizer) [![Crates.io Downloads](https://img.shields.io/crates/d/douyin-route-optimizer?logo=rust&style=flat-square)](https://crates.io/crates/douyin-route-optimizer) [![npm version](https://img.shields.io/npm/v/douyin-route-optimizer?logo=npm&style=flat-square&color=CB3837)](https://www.npmjs.com/package/douyin-route-optimizer) [![npm downloads](https://img.shields.io/npm/dt/douyin-route-optimizer?logo=npm&style=flat-square)](https://www.npmjs.com/package/douyin-route-optimizer) [![PyPI version](https://img.shields.io/pypi/v/douyin-route-optimizer?logo=python&style=flat-square&color=3776AB)](https://pypi.org/project/douyin-route-optimizer/) [![PyPI downloads](https://img.shields.io/pypi/dm/douyin-route-optimizer?logo=python&style=flat-square)](https://pypi.org/project/douyin-route-optimizer/) [![rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white&style=flat-square)](https://www.rust-lang.org/) [![tests](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/test.yml?label=tests&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/test.yml) [![code-quality](https://img.shields.io/github/actions/workflow/status/Mai0313/douyin-route-optimizer/code-quality-check.yml?label=code-quality&logo=github&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/actions/workflows/code-quality-check.yml) [![license](https://img.shields.io/badge/License-MIT-green.svg?labelColor=gray&style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/tree/main?tab=License-1-ov-file) [![PRs](https://img.shields.io/badge/PRs-welcome-brightgreen.svg?style=flat-square)](https://github.com/Mai0313/douyin-route-optimizer/pulls)

</div>

跨平台抖音 CDN 路線優化工具，內建輕量級 TUI 與動態作業系統防火牆封鎖機制。

其他語言: [English](README.md) | [繁體中文](README.zh-TW.md) | [简体中文](README.zh-CN.md)

## 重點特色

- 即時監測抖音 TCP 連線，並探測各 CDN 節點的延遲、抖動與連通率。
- 透過原生作業系統防火牆動態封鎖高延遲或不穩定的 CDN 節點（Windows 使用 WFP 單一程式過濾規則，macOS 使用 `pf` anchor 規則）。
- 僅於前景執行，不安裝背景常駐服務或開機自動啟動；關閉終端機時會自動結束並釋放本次建立的所有防火牆規則。
- 核心函式庫 (`douyin_route_optimizer`) 與終端介面 (`dro`) 完全分離，方便未來擴充桌面 GUI。
- 支援 `--dry-run` 模式，在不修改系統防火牆規則的情況下觀察連線與探測結果。

## 安裝方式

預編譯執行檔與套件庫（GitHub Releases、crates.io、npm 與 PyPI）會在推送 `v*` 標籤時發佈。在首次發佈前，請先透過 Cargo 從原始碼建置：

```bash
git clone https://github.com/Mai0313/douyin-route-optimizer.git
cd douyin-route-optimizer
cargo build --release --locked
```

發佈後也可透過 Cargo、npm 或 PyPI 安裝 `dro` 指令：

```bash
cargo install douyin-route-optimizer
# 或
npm install -g douyin-route-optimizer
# 或
uv tool install douyin-route-optimizer
```

## 使用方式

```bash
# 啟動互動式 TUI（實際封鎖需於 Windows 使用系統管理員權限或於 macOS 使用 sudo）
dro

# 僅監測連線與延遲探測，不寫入防火牆規則
dro --dry-run

# 以無介面模式執行，將引擎事件即時輸出至標準輸出
dro --headless

# 單次探測指定 IP 的 TCP 443 延遲與抖動，不修改防火牆規則
dro --probe 1.1.1.1

# 顯示版本與建置資訊
dro --version
```

### CLI 參數

| 參數                          | 說明                                                            |
| ----------------------------- | --------------------------------------------------------------- |
| `-V`, `--version`             | 顯示建置版本資訊並結束。                                        |
| `--dry-run`                   | 監測連線與探測節點，但不修改作業系統防火牆規則。                |
| `--headless`                  | 不啟動互動式 TUI，改為將引擎事件輸出至標準輸出。                |
| `--target <TARGET>`           | 覆寫要監測的目標程序名稱（預設為 `douyin`）。                   |
| `--douyin-path <DOUYIN_PATH>` | 覆寫單一程式防火牆過濾所使用的目標執行檔路徑。                  |
| `--config-dir <CONFIG_DIR>`   | 覆寫存放 `config.json` 與 `state.json` 的設定目錄。             |
| `--max-latency <MAX_LATENCY>` | 覆寫最大延遲門檻（毫秒，預設為 `150`）。                        |
| `--cooldown <COOLDOWN>`       | 覆寫節點封鎖冷卻時間（分鐘，預設為 `30`）。                     |
| `--probe <IP>`                | 對指定 IP 執行單次 TCP 443 探測，不修改防火牆規則也不啟動 TUI。 |
| `--no-auto-block`             | 啟動時先暫停自動封鎖。                                          |
| `--no-ipv6`                   | 停用 IPv6 連線監測與封鎖。                                      |

### TUI 快捷鍵

| 按鍵                     | 功能                                         |
| ------------------------ | -------------------------------------------- |
| `q` / `Esc` / `Ctrl+C`   | 安全結束程式並釋放本次建立的所有防火牆規則。 |
| `Up` / `k`, `Down` / `j` | 在 CDN 節點清單中上下移動選取項目。          |
| `Space`                  | 切換自動封鎖開關（`ACTIVE` / `PAUSED`）。    |
| `u`                      | 解除目前選取中已封鎖節點的封鎖。             |
| `c`                      | 清除所有進行中的節點封鎖與子網隔離規則。     |
| `6`                      | 切換 IPv6 監測與封鎖開關。                   |
| `s`                      | 切換子網隔離（IPv4 `/24`、IPv6 `/48`）。     |
| `+` / `=` / `-`          | 以 `25ms` 為單位調高或調低最大延遲門檻。     |

## 版本資訊

執行檔會透過 `build.rs` 自動嵌入建置時期的 Git 標籤、提交數、短雜湊、工作目錄狀態，以及 Rust 與 Cargo 版本。

輸出範例：

```text
dro v0.1.0-2-gf4ae332-dirty
Built with Rust 1.99.1 and Cargo 1.99.1
```

## Docker

```bash
docker build -f docker/Dockerfile --target prod -t ghcr.io/mai0313/douyin-route-optimizer:latest .
docker run --rm ghcr.io/mai0313/douyin-route-optimizer:latest --version
```

## 開發

開發環境設定、常用指令、測試、程式碼規範、CI 與發佈流程請參閱 [CONTRIBUTING.md](./.github/CONTRIBUTING.md)，架構邊界與執行時期規範請參閱 [AGENTS.md](AGENTS.md)。

## 授權

MIT（詳見 [LICENSE](LICENSE)）。
