# Murmur（念念）

AI-powered thought capture and organization app。Murmur 使用 Emblem 统一账号，不自行实现
password/social login，也不保存 Account Platform 的 provider 内部标识。

[![CI](https://github.com/jianantian/murmur/actions/workflows/ci.yml/badge.svg)](https://github.com/jianantian/murmur/actions/workflows/ci.yml)

## Galac Voice 与 Orchest

Rust 客户端与服务端均使用 crates.io 上的 [Galac Voice 0.2.1](https://crates.io/crates/galac-voice)，服务端同时使用 [Orchest 0.8.0](https://crates.io/crates/orchest)（`orchest` / `orchest-provider` / `orchest-storage`）。移动端启用 `capture`、`transport` 与 `vad-silero` 模块，服务端启用 `cloud` 和 `transport` 模块。参见[录音与端侧接口](crates/murmur-core/README.md#语音记录)和[云端转写验证](server/README.md#语音上传)。

Emblem SDK 通过 crates.io 获取。GitHub Actions 使用 `cargo fetch --locked` 下载依赖，编译和测试阶段离线运行。

## 当前状态（v0.1.0-alpha.1）

- 原生客户端为 [NSH 纯 Rust 应用](native/README.md)（macOS / iOS / Android）与 [crates/murmur-core](crates/murmur-core/README.md)，通过系统浏览器 + Authorization Code + PKCE S256 完成 Emblem 统一登录；
- 服务端为 Axum + PostgreSQL（schema v8），按 canonical UUIDv7 `account_id` 隔离数据，支持流式语音识别、图片附件、离线编辑/删除版本同步、余念（30 天回收站）、匿名客户端埋点与可关闭的语音数据回流；
- 服务端部署与回滚统一通过 `scripts/deploy-server.sh`（零漂移校验、锁版本离线构建、数据库备份、冒烟检查与 `--rollback`）。

## Rust 客户端核心

[接口与验证](crates/murmur-core/README.md)

独立 Rust 库已支持本机文本记录、语音录制与上传、时间线分页、跨设备历史同步、主题与摘要分页、主线管理、访客记录绑定、Emblem Native 登录和后台上传。SDK 版本见 [murmur-core 的依赖声明](crates/murmur-core/Cargo.toml)。此前已验证真实 Emblem PKCE 换码、时间线读取和刷新令牌撤销，设备验收待完成。[NSH 纯 Rust 应用](native/README.md) 已支持访客文本输入、本机保存、Apple 开发版 Emblem 登录、语音记录和云端时间线同步。

## Prerequisites

- Rust stable（服务端和客户端均使用 Cargo）
- PostgreSQL（CI 使用 18）
- NSH CLI（原生客户端开发与打包）
- 正在运行的 Emblem issuer（local dev 默认 `http://127.0.0.1:4444`）
- DeepSeek 与 Aliyun DashScope key（只用于 AI/语音；认证不使用这些 key）

## 本地启动

```bash
cd server
createdb -h localhost murmur  # 首次启动前执行一次
cp .env.example .env
cargo run --locked
```

另一个终端：

```bash
cd native
cargo run
```

production build 必须使用已经在 Hydra 和 OS association 文件中登记的 claimed HTTPS Universal/App Link。

## 数据库边界

服务端使用 PostgreSQL，启动时在 `DATABASE_URL` 指定的库内建表，不读取或迁移旧文件。客户端继续使用设备本地的 SQLite。配置、权限和测试库说明见 [server/README.md](server/README.md)。

## 验证

在仓库根目录运行。需要 Rust stable 和 rg。

```bash
scripts/verify-murmur.sh doctor  # 只读检查工具链、Cargo 清单和账号边界
scripts/verify-murmur.sh smoke   # 访客保存与搜索、编辑与删除、登录提示、退出隔离
scripts/verify-murmur.sh native  # 格式、严格 Clippy 和全部 Native 测试
scripts/verify-murmur.sh full    # Native、Server、Core 及本机跨端联调
```

完整验证需要 PostgreSQL 的 initdb、pg_ctl、psql，以及共享内存和本机 TCP 权限。脚本使用独立临时数据库，退出后清理，日志保存在 `debug/verification/`。详见[验证场景](.agents/skills/verify-murmur/features/README.md)。

## Project Structure

```text
murmur/
├── crates/murmur-core/  # 独立 Rust 客户端逻辑
├── native/          # NSH 纯 Rust 客户端（iOS / Android / macOS / Linux / Windows）
├── server/          # Axum resource server
├── scripts/         # Account boundary 与 cross-repo API acceptance
└── docs/            # Product/design documents
```

详细开发约定见 [CLAUDE.md](CLAUDE.md)。

CI 在 push 与 PR 时运行 `murmur-core`、`server` 与 `native` 的 Rust 格式检查、Clippy 和测试；模型调用在测试中替换。脉络（Spines）接口与约束见 [server/README.md](server/README.md#主线与回顾)。
