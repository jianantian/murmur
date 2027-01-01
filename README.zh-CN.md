<div align="center">

# Murmur · 念念

**随手记下此刻的想法，让 AI 在后台把零散片段编织成不断演进的脉络。**

*本地优先，从原生客户端到服务端全栈纯 Rust 构建。*

[![CI](https://github.com/jianantian/murmur/actions/workflows/ci.yml/badge.svg)](https://github.com/jianantian/murmur/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-141416.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024_Edition-141416.svg)](https://www.rust-lang.org/)

[English](README.md) · **简体中文**

</div>

---

## 产品理念

大多数笔记工具会把一个五秒钟的念头变成一次归档负担。Murmur 希望把这件事反过来：

- **极低摩擦捕获** — 像发消息一样记录文字、长按语音或图片；开箱即用，无需登录即可离线保存。
- **后台静默整理** — 自动提炼标题、标签、实体与话题归类在后台完成，不打断思考与记录节奏。
- **可掌控的回流与脉络** — 不靠手动建文件夹，而是把反复浮现的想法连接成可追溯原话的**脉络（Spines）**；任何改名、合并或拆分调整都先给建议，由你确认后生效。

---

## 核心特性

| 模块 | 亮点能力 |
| :--- | :--- |
| **即时捕获** | 移动端采用全页常驻 Liquid Glass 悬浮捕手胶囊 + B2 无框底栏；桌面端提供常驻实时输入框。支持多行文本、连续记录模式、长按语音（实时流式转写 / Opus & WAV 整段回退）以及图片附件（选择、拖入、剪贴板粘贴、排序与大图预览）。 |
| **脉络（Spines）** | 从你的原话中提炼长期演进的主题脉络。支持查看历次理解与原话引文定位、与脉络继续对话、否定不准确关联，以及人工确认的改名 / 合并 / 拆分建议。 |
| **回顾与声纹（Review）** | 顶部可横向滑动的**近三周思绪声纹（21-day Acoustic Rhythm）**，配合基于原文生成的每日与每周 AI 回顾及同期原文溯源。 |
| **话题与即时检索** | 自动聚类的 `#话题` 列表、实时关键词与 `#标签` 检索（命中片段高亮）、按日期日历筛选与图片/语音类型筛选。 |
| **本地优先与稳健同步** | 基于本地 SQLite（`murmur.sqlite3`）离线优先读写，支持离线编辑/删除版本冲突解决与**余念（Afterthoughts）** 30 天回收站及即时撤销。 |
| **原生质感与隐私保护** | 基于 [NSH](https://github.com/longbridge/nsh) 的纯 Rust 跨端 UI（*黑曜冷银 × Liquid Glass* 设计体系）、响应式**简体中文 / English** 双语切换、iOS & macOS **Face ID / Touch ID 隐私锁**，以及完整未加密 ZIP 备份导出（`records.json` + Markdown + 原图）。 |

---

## 系统架构

Murmur 将低延迟的端侧捕获与重计算的云端 AI 理解清晰解耦，前后端统一使用 Rust 生态构建：

```mermaid
flowchart LR
    subgraph Client["原生客户端（纯 Rust）"]
        UI["native/<br/>NSH 0.10.1 UI<br/>(iOS · macOS · Android · 桌面端)"]
        Core["crates/murmur-core/<br/>SQLite · 同步队列 · 捕获引擎"]
        VoiceClient["galac-voice 0.4.0<br/>CPAL · Silero VAD · Opus"]
        UI --> Core
        Core --> VoiceClient
    end

    subgraph Auth["统一认证"]
        Emblem["Emblem OIDC<br/>PKCE S256 · RS256<br/>Canonical UUIDv7"]
    end

    subgraph Backend["资源服务端（纯 Rust）"]
        API["server/<br/>Axum · SQLx · PostgreSQL"]
        Orchest["Orchest 0.11.0<br/>AgentRun（理解 · 脉络梳理）"]
        VoiceCloud["galac-voice 0.4.0<br/>流式与批量语音转写"]
        API --> Orchest
        API --> VoiceCloud
    end

    Core -- "系统浏览器 OAuth 授权" --> Emblem
    Core -- "HTTPS / WebSocket (Bearer JWT)" --> API
    API -- "JWKS 验签" --> Emblem
```

### 核心技术栈

| 层级 | 技术选型 |
| :--- | :--- |
| **原生客户端 UI** | Rust 2024 + [NSH](https://github.com/longbridge/nsh) `0.10.1`（`iOS` / `macOS` / `Android` / `Linux` / `Windows`） |
| **客户端核心库** | `murmur-core`（Tokio、内置 SQLite `rusqlite`、`emblem-native 0.1.0`、`galac-voice 0.4.0`） |
| **后端 API 服务** | Axum `0.8`、Tokio、SQLx `0.8` + PostgreSQL（schema v8） |
| **AI 与语音引擎** | [Orchest](https://crates.io/crates/orchest) `0.11.0`（`AgentRun`）+ [Galac Voice](https://crates.io/crates/galac-voice) `0.4.0`（DeepSeek LLM + 阿里云 DashScope Qwen Audio ASR） |
| **身份认证** | [Emblem](crates/murmur-core/README.md#emblem-原生认证) OAuth 2.0 / OIDC（不自建密码/第三方登录，严格按 canonical UUIDv7 `account_id` 隔离） |

---

## 仓库结构

```text
murmur/
├── native/              # NSH 纯 Rust 原生客户端（UI、设计规范、中英 i18n、无头端到端测试）
├── crates/murmur-core/  # 共享 Rust 客户端核心库（SQLite、同步状态机、语音采集、Emblem 认证）
├── server/              # Axum OAuth 资源服务端（PostgreSQL、Orchest AI、流式语音识别）
├── tools/asr-eval/      # 跨平台无泄露 ASR 语音识别评测框架
├── scripts/             # 全链路验证脚本、账号边界检查与零漂移部署脚本
└── docs/                # 产品与架构文档索引
```

---

## 快速上手

### 环境要求

- **Rust** stable 工具链（Rust 2024 edition）
- **CMake** 与 C 编译器（用于构建 `galac-voice` 的 Opus 编解码绑定；Linux 还需 `libasound2-dev` 与 `pkg-config`）
- **NSH CLI** `0.10.1`（移动端与桌面端打包开发，参见[官方安装指南](https://nsh.dev/docs/installation.md)）
- *如需开启云端同步与 AI 能力（可选）*：
  - **PostgreSQL**（CI 使用 PostgreSQL 18）
  - 运行中的 **Emblem** OIDC issuer（本地开发默认 `http://127.0.0.1:4444`）
  - `DEEPSEEK_API_KEY`（文本/脉络理解）与 `DASHSCOPE_API_KEY`（语音转写）

### 1. 立即体验原生客户端（离线访客模式）

无需安装 PostgreSQL、Emblem 或配置任何 API Key，直接即可在访客模式下体验本地记录、搜索、筛选与双语界面：

```bash
cd native
cargo run
```

使用 NSH CLI 启动桌面或移动端热重载宿主：

```bash
cd native
nsh run --target macos   # 或 ios / android
```

### 2. 启动服务端并连接自托管实例

本地启动 Axum 服务端：

```bash
cd server
createdb -h localhost murmur   # 首次启动前执行一次
cp .env.example .env           # 按需配置 DATABASE_URL、DEEPSEEK_API_KEY、DASHSCOPE_API_KEY
cargo run --locked
```

如需将原生客户端指向自托管的 HTTPS Emblem 与 Murmur 服务端，在构建时注入编译期环境变量（完整说明见 [native/README.md](native/README.md#emblem-登录和时间线同步)）：

```bash
cd native
MURMUR_EMBLEM_ISSUER=https://auth.example.com \
MURMUR_API_ORIGIN=https://api.example.com \
MURMUR_PRIMARY_CALLBACK=https://api.example.com/oauth/callback \
MURMUR_OAUTH_CALLBACK=com.murmur.app:/oauth/callback \
cargo run
```

> **生产构建**必须使用已在 Hydra 与操作系统域名关联文件中登记的 HTTPS Universal Link / App Link。如需在无 HTTPS 的本机回环环境中跑完整 OIDC + Axum 跨端联调，请直接运行 `scripts/verify-murmur.sh full`。

---

## 验证与测试

在仓库根目录运行统一验证脚本（需 Rust stable 与 `rg`）：

```bash
scripts/verify-murmur.sh doctor   # 只读检查工具链、Cargo 清单、账号边界与 UI 设计不变量
scripts/verify-murmur.sh smoke    # 快速无头冒烟测试（访客保存/搜索、编辑/删除、登录提示与隔离）
scripts/verify-murmur.sh native   # 格式检查、严格 Clippy (-D warnings) 与全部原生端无头测试
scripts/verify-murmur.sh full     # Native + Core + Server 及跨端联调（自动拉起私有临时 Postgres）
```

- `full` 模式会通过 `initdb` / `pg_ctl` / `psql` 创建隔离的临时 PostgreSQL 实例，运行本地 Axum + OIDC + 模拟模型联调测试，并在退出时自动清理。
- 每次验证的完整证据与日志保留在 `debug/verification/` 下。
- 如需评测不同平台（iOS / macOS）与模型的语音转写精度与延迟，详见 [tools/asr-eval/README.md](tools/asr-eval/README.md)。

---

## 安全、隐私与部署

- **严格账号边界**：统一接入 Emblem OAuth 2.0 / OIDC（RS256 JWT、PKCE S256、canonical 小写 UUIDv7 `sub`），不自建密码体系，不保存上游 provider 内部标识。
- **隐私默认友好**：本地 SQLite 按账号隔离；服务端运行指标采集默认关闭；语音数据回流可在应用内随时关闭（仅保留匿名基础计数）。
- **零漂移生产发版**：服务端部署与回滚统一使用 `scripts/deploy-server.sh`（工作区干净校验、锁版本离线构建、数据库备份、冒烟验收与 `--rollback`）。

---

## 深入文档

| 文档 | 内容 |
| :--- | :--- |
| [native/README.md](native/README.md) | 原生客户端交互说明、语音采集、平台构建与打包指南 |
| [native/DESIGN.md](native/DESIGN.md) | *黑曜冷银 × Liquid Glass* UI / UX 设计规范与平台规则 |
| [crates/murmur-core/README.md](crates/murmur-core/README.md) | 客户端核心库接口、SQLite 同步状态机、冲突恢复与 Emblem 认证 |
| [server/README.md](server/README.md) | Axum 接口合约、PostgreSQL schema v8、Orchest Agent 与环境变量说明 |
| [tools/asr-eval/README.md](tools/asr-eval/README.md) | 跨平台无泄露语音识别评测框架 |
| [CLAUDE.md](CLAUDE.md) | 研发约定、架构不变量与常用开发命令 |

---

## 开源协议

[MIT](LICENSE) © 2026 Murmur Contributors
