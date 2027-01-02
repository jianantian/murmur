# Murmur Server

Axum `murmur-api` OAuth resource server。所有 product route 都从验证后的 bearer token 取得
canonical `AccountId`；body/path/query 不能选择 owner。

## 技术栈

Rust stable、Axum、Tokio、SQLx 和 PostgreSQL。依赖由 Cargo.lock 锁定。构建需要 CMake 和 C 编译器（galac-voice 的 `transport` feature）。

## Development

```bash
createdb -h localhost murmur  # 首次执行，需要有建库权限
cp .env.example .env
cargo run --locked
```

默认 loopback issuer 仅允许 `DEBUG=True`。非 loopback/shared/production issuer 必须使用 HTTPS，
并设置 exact CORS origins；不得启用 credentialed wildcard CORS。

## Authentication contract

- RS256 only，exact issuer，singleton `murmur-api` audience；
- required `exp`/`iat`、optional bounded `nbf`、`actor_type=user`；
- route-specific `murmur:read` / `murmur:write`；
- `sub` 必须是 canonical lowercase UUIDv7；
- discovery/JWKS no-redirect、timeout/size bound、TTL cache 与一次 unknown-`kid` refresh；
- missing/invalid token 返回 sanitized 401，valid token missing authority 返回 sanitized 403。

## PostgreSQL

先启动 PostgreSQL（本地与 CI 使用 18），创建独立数据库。示例使用本机同名数据库角色，可按需修改 `DATABASE_URL`。已有数据库时跳过 `createdb`。应用角色需有连接、创建表和索引、读写产品表的权限。首次启动按 [schema.sql](src/schema.sql) 创建 v8 结构，自动从 v5–v7 迁移。保留已有记录 ID、幂等映射和正文版本。缺失的正文版本和新字段 revision 从 1 开始。迁移需要创建函数和触发器的权限。服务端不会打开设备本地的 SQLite 文件。

每个进程的连接池最多使用 16 个连接。多表读取使用可重复读快照，写入使用按账号区分的 PostgreSQL 事务级咨询锁。模型调用发生在事务外。时间字段使用 `TIMESTAMPTZ`，游标保留微秒和 UTC 偏移。主线工作区使用 JSON 保留主线顺序，标签、实体与对话证据使用 JSONB。

## 话题摘要的一致性

生成摘要时在同一快照读取话题和按创建时间、ID 排序的原文。模型调用不持有数据库事务。写入前在账号事务内复核话题、成员 ID、正文和正文版本。话题已删除则返回 404，成员变化时清空旧摘要，下一次刷新或合并时生成新摘要。其他刷新已先写入时返回已提交的摘要。模型失败也重新读取当前结果。

## 主线与回顾

`GET /api/v1/spines` 只读取已有结构；用户主动 `POST /api/v1/spines/review` 才调用模型。
记录捕获与原有 Thread 分组不触发主线分析。详情支持对话、调整建议、直接改名／隐藏与关联否定。
改名、合并、拆分建议须通过 `/spines/proposals/{id}/decision` 明确确认，原结构与历史可回看。
`PUT /fragments/{id}/spine-participation` 控制记录是否参与主线分析与对话，排除不删除原文。

主线复用已有 DeepSeek 配置，通过 Orchest Agent 获取结构化结果并校验来源。模块实现见 `src/spines.rs` 与 `src/spines/`。

## Verification

```bash
createdb -h localhost murmur_test  # 首次执行
export TEST_DATABASE_URL=postgresql://localhost/murmur_test
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

数据库测试只读进程环境里的 `TEST_DATABASE_URL`，每个用例创建独立的随机 schema，结束后清理。请使用专用测试库，测试角色需要该库的 CREATE 权限。默认测试使用本地 OIDC 签发器和模拟模型。客户端联调在 `crates/murmur-core` 下执行 `cargo test --locked --test server -- --ignored`。

运行 `scripts/emblem-auth-e2e.sh` 时，可选设置 `MURMUR_SEED_POSTGRES=1`，并通过 `PGDATABASE`、`PGHOST`、`PGUSER` 等让 psql 连接到服务端使用的专用验收库。此选项会写入测试主题与汇总，用于验证跨账号隔离。

可选的真实模型测试只使用合成记录和独立测试 schema，会产生模型调用费用。将 `DEEPSEEK_API_KEY` 导出到进程环境后执行 `MURMUR_LIVE_SMOKE=1 cargo test --locked live_spine_smoke -- --ignored`。

## Orchest 依赖

文本和图片理解统一使用 [Orchest](https://github.com/jianantian/orchest) 0.11.0（crates.io `=0.11.0`）的 Rust `AgentRun`。语音识别通过 galac-voice 0.4.0（crates.io）处理，协议与提供方层已与 Orchest 0.11.0 统一，不再引入旧版 `0.4.0` 重复依赖。

- `murmur-organizer` 负责脉络梳理、调整和对话。`spines/organizer.rs` 以单个账号的一次快照建立任务上下文，依次提取原话、判断关系、提出操作。每一步使用独立的单步运行，只把校验后的证据和关系传入下一步。工作区与调整指令仅在决策时加入。提交前仍须校验快照，重大修改保留人工确认。
- `murmur-library` 负责记录、话题与回顾。两种运行都不注册工具、不持久化 SDK 会话，超时或请求取消时中止运行。模型没有数据库写权限。
- 运行观察与主线埋点默认仅在进程内计数，**默认不启动采集导出或上传**，且与语音回流（`X-Murmur-Backflow`）完全隔离，不记录任何正文、音频、转写、图片、提示词、输出、ID、原始错误或密钥。

### 本地运行观察与埋点运维（默认关闭）

- **启用**：设置 `ORCHEST_METRICS_ENABLED=true`，并指定私有目录 `ORCHEST_METRICS_DIR=/path/to/private-dir`（及可选 `ORCHEST_METRICS_LOG=true` 复用服务端 `tracing` JSON 出口）；按需设置 `ORCHEST_METRICS_ENV`（如 `local`/`staging`/`prod`）和 `ORCHEST_METRICS_SAMPLES`（默认 `synthetic`，仅在明确授权采集真实使用时改为 `usage`）。
- **查看**：读取 `$ORCHEST_METRICS_DIR/snapshot.json`（权限 `0600`，原子替换；缺失或超过窗口周期即视为缺报/未知，不作零失败处理），或在启用 `ORCHEST_METRICS_LOG=true` 时筛选 `target="murmur_server::orchest_metrics"`。
- **限时保留**：`ORCHEST_METRICS_PERIOD_SECS` 控制汇总周期（默认 `300` 秒，范围 `5..=3600`），`ORCHEST_METRICS_TTL_SECS` 控制自动到期时间（默认 `86400` 秒，上限 `604800` 秒即 7 天）；到期后自动写入 `"status":"disabled"` 并停止发布。
- **停用**：移除或设为 `ORCHEST_METRICS_ENABLED=false` 后重启，并清理私有目录中的 `snapshot.json`；单请求隐私退出可携带 `X-Murmur-Telemetry: 0`（独立于语音回流开关）。
- **回退**：停写或切回上一版本二进制（如 `scripts/deploy-server.sh --rollback`），无需数据库迁移或回滚业务表。

## 环境变量

启动时读取 `server/.env`，进程环境变量优先。默认地址为 `127.0.0.1:9000`，交互文档位于 `/docs`，API 合约见 [openapi.json](src/openapi.json)。变更接口时同步更新合约和测试。

| 变量 | 说明 |
| --- | --- |
| `DEEPSEEK_API_KEY` | DeepSeek key，Orchest 调用 LLM 时使用 |
| `LLM_MODEL` | 默认 `deepseek/deepseek-flash` |
| `ASR_STREAMING_ENABLED` | 设为 `true` 开放实时转写，默认关闭 |
| `ASR_STREAMING_MODEL` | 流式识别模型，默认 `qwen-audio-3.1-asr-flash-message`；可按需切换 `qwen-audio-3.1-asr-flash-streaming` 做灰度/对照 |
| `ASR_LANGUAGE_HINTS` | 语种提示，默认 `zh,en`（支持 `auto`、单语如 `zh` 或逗号分隔列表） |
| `ASR_STREAMING_INTERMEDIATE` | Message 模式下是否开启实时中间结果，默认 `true`（仅模型支持该能力时下发） |
| `ASR_STREAMING_POLISH` | Message 模式下是否开启原生润色（`disfluency_removal_enabled`），默认 `false` |
| `ASR_HOTWORD_WEIGHT` | 动态账号 Top-50 实体热词权重，默认 `5`（允许 `0..=50`，设为 `0` 关闭热词） |
| `ASR_CONTEXT_ENABLED` | 是否附带近期碎片主题上下文，默认 `true` |
| `ASR_MODEL` | 语音识别模型，默认 `qwen-audio-3.1-asr-flash`。通过 galac-voice 的 `cloud` 引擎调用，可切换到该 provider 支持的批量模型，重启服务后生效 |
| `DASHSCOPE_API_KEY` | 阿里云 DashScope key，语音转写 |
| `DASHSCOPE_WORKSPACE_ID` | 可选，百炼 workspace ID（如 `llm-xxxx`）；设置后语音转写请求 `https://{DASHSCOPE_WORKSPACE_ID}.{DASHSCOPE_REGION}.maas.aliyuncs.com`，留空走默认 `dashscope.aliyuncs.com`。兼容旧配置：值里含 `.` 时视为完整 host 直接使用 |
| `DASHSCOPE_REGION` | workspace 所在地域，默认 `cn-beijing`；仅在设置了 `DASHSCOPE_WORKSPACE_ID` 时生效 |
| `DATABASE_URL` | 必填的 PostgreSQL 连接地址 |
| `TIMEZONE` | IANA 时区名，默认 `Asia/Shanghai`；决定日/周汇总的自然日、自然周边界和定时任务触发时间（数据库时间戳仍存 UTC） |
| `HOST` / `PORT` | 监听地址与端口 |
| `DEBUG` | 允许在回环地址使用 HTTP issuer |
| `SPINE_MAX_INPUT_CHARS` | 单次主线请求的字符上限，默认 100000 |
| `ORCHEST_METRICS_ENABLED` | 是否启用本地定时汇总发布，默认 `false` |
| `ORCHEST_METRICS_DIR` | 启用后写入 `snapshot.json`（`0600`）的私有本地目录 |
| `ORCHEST_METRICS_LOG` | 是否同时向服务端 `tracing` 出口输出脱敏汇总 JSON，默认 `false` |
| `ORCHEST_METRICS_ENV` | 环境标识（`local`/`dev`/`staging`/`prod`），默认 `local` |
| `ORCHEST_METRICS_SAMPLES` | 样本类型（`synthetic` 或 `usage`），默认 `synthetic` |
| `ORCHEST_METRICS_PERIOD_SECS` | 汇总周期（秒），默认 `300`（范围 `5..=3600`） |
| `ORCHEST_METRICS_TTL_SECS` | 授权与保留时长（秒），默认 `86400`（上限 7 天 `604800`） |

## 目录结构

- `src/lib.rs` 与 `src/main.rs` 负责启动、路由和中间件。
- `src/auth.rs`、`src/db.rs` 和 `src/schema.sql` 负责身份与存储。
- `src/fragments.rs`、`src/library.rs` 和 `src/spines.rs` 处理产品请求。
- `src/spines/domain.rs` 负责证据校验和主线状态转换。
- `src/model.rs` 和 `src/prompts/` 提供模型接入和提示词。
- `src/tests.rs` 包含本地 OIDC、HTTP 回归与 Rust 客户端联调环境。

## API 概览（前缀 `/api/v1`）

- `POST /fragments`、`POST /fragments/voice`、`GET /fragments`（可选 `thread_id`、`tag`、`enrichment_status` 过滤）、`GET|PATCH|DELETE /fragments/{id}`
- `POST /fragments/{id}/reprocess`（重新跑一条碎片的 AI 处理）、`POST /fragments/reprocess-failed?limit=20`（批量重试失败的碎片）
- `GET /threads`、`GET /threads/{id}`、`POST /threads/{id}/refresh`、`GET /threads/merge-suggestions`、`POST /threads/merge`
- `POST /summaries/generate`、`GET /summaries/today`、`GET /summaries/this-week`、`GET /summaries`、`GET /summaries/{id}`

### 时区

所有 `created_at` 等时间戳以 TIMESTAMPTZ 存储，接口返回 UTC ISO 字符串；"一天"/"一周"按 `TIMEZONE`（默认 `Asia/Shanghai`）的本地日历计算：
日汇总覆盖本地 00:00–24:00，周汇总覆盖本地周一 00:00 至下周一 00:00，查询时把本地边界换算成 UTC 再比较（`src/library.rs`）。
汇总的 `date_range_start` / `date_range_end` 是本地日期（`YYYY-MM-DD`，周汇总为周一 / 周日）。`POST /summaries/generate` 的 `date`
也是本地日期，周汇总传本周任意一天都会归一到周一。

### 汇总何时重新生成

每条汇总记录 `source_hash`（该时间段内所有碎片 id + 内容的 SHA-256）与 `fragment_count`。`GET /summaries/today`、
`GET /summaries/this-week`、`POST /summaries/generate` 和定时任务都会先算当前时间段的指纹：

- 没有已存汇总，或指纹变化（新增 / 删除 / 修改了碎片）→ 调 LLM 重新生成，原地更新同一条记录（`id`、`created_at` 不变，`updated_at` 刷新）；
- 指纹未变 → 直接返回已存汇总，不调 LLM（只改标签 / 标题等 AI 元数据不算变化）；
- 时间段内碎片被全部删除 → 删除该汇总并返回 404；
- 重新生成失败 → 继续返回旧汇总。

`POST /summaries/generate` 可传 `"force": true` 强制重新生成。强制生成只跳过缓存命中，写入前仍检查来源和已有结果。并发请求中先提交的结果优先。响应新增 `updated_at`（可能为 null）和 `fragment_count` 字段。

### 编辑与升级

升级前备份数据库，停止旧服务端进程，再启动新版本并升级客户端。避免不同版本进程并行写入。迁移后旧客户端仍可读取和创建，编辑和删除需要支持 expected_version。旧二进制无法打开新库，回退需要还原对应备份。

创建记录时，使用客户端生成的规范小写 UUIDv4 作为 `Idempotency-Key`。新记录使用同一个值作为 ID，唯一性范围是账号。未提供键时由服务端分配。重放迁移前的请求仍返回原先分配的 ID。同账号中键与其他已有记录 ID 冲突时返回 409。

记录快照按 `revision` 排序。正文、脉络开关、分析结果或话题归属变化时，由数据库触发器递增。仅更新内部任务租约不改变快照版本。不要将 revision 传给 expected_version。

读取或创建记录时保存 `content_version`。编辑使用 `PATCH /fragments/{id}`，请求体如 `{"content":"新正文","expected_version":1}`。缺少版本返回 428。版本不符返回 409，响应中的 `current` 包含同账号下最新记录。请保留本机草稿供用户比较，确认后以用户看到的版本重新提交。请求正文与当前正文相同则直接返回当前记录，重试不会增加版本或重复分析。

删除使用 `DELETE /fragments/{id}?expected_version=1`，版本取自用户确认删除时看到的记录。缺少版本返回 428，非正整数返回 422。版本不符时返回与编辑冲突相同的 409 和当前记录，保留原文、附件和话题计数。需让用户核对后重新确认，不能自动改用最新版本发送。成功删除返回 204，记录不存在或属于其他账号时返回 404。

### AI 处理状态与重试

创建和修改在原文提交后返回，首次回执的 `enrichment_status` 为 `pending`。编辑会清除旧分析并重算原话题计数。语音创建仍需先完成转写。读取单条记录或刷新列表可看到 `done` 或 `failed` 及失败原因。

- PostgreSQL 中的 pending 记录即待处理任务。每进程最多并行处理四条。领取使用行锁和 SKIP LOCKED，模型调用在事务外进行。成功、失败和话题变更都在写事务内核对账号、原文版本和本次领取凭据，已删除或已过期的结果直接丢弃。
- 每次分析限时 90 秒，领取有效期两分钟。进程中断或任务超时后可重新领取，最多三次。模型适配器在调用内重试临时错误，最终错误记为 failed。
- `POST /fragments/{id}/reprocess` 手动重跑并等待分析。批量 `POST /fragments/reprocess-failed?limit=20` 处理失败或长时间未完成且领取已过期的记录。两条路径使用相同的回写检查。

### 碎片实体

AI 分析返回的 `entities`（人名、项目、地点、书名等）存进 `fragments.entities`（JSON 字符串数组），并在碎片响应里以
`entities: string[]` 返回（新增字段，默认 `[]`）。对象形式（`{"name": ..., "type": ...}`）只保留名字，去重，最多 20 个。

### 主题碎片计数

`threads.fragment_count` 总是从 `fragments` 表重新统计（`db::recount`），不做增减：
删除碎片、AI 归入 / 改归主题、合并主题时，计数与碎片改动在同一个事务里提交；主题里最后一条碎片被删除
（或碎片被改归到别的主题）后，空主题会被删除，和合并主题时删除被合并方一致。`POST /threads/merge` 的
`keep_id` 与 `remove_id` 相同时返回 400。

每次启动时按账户重算主题计数并删除空主题。复合外键约束确保碎片只能指向同一账户的有效主题。

后台定时任务（`src/library.rs`，Tokio 任务）按 `TIMEZONE` 本地时间每周日 23:55 为内容达到密度的账号生成周度回顾（不再强制每日生成；信息不足或模型判定无需总结时直接留白）。

## 语音上传

NSH 优先使用 `POST /api/v1/fragments/voice/opus` 上传 Opus 分包（galac-voice 的 `transport` 模块），请求体为二进制，最大 2 MiB。服务端在解码前检查幂等键和请求摘要，解码后按 WAV 字节上限和 220 秒时长上限校验。识别服务仍接收 WAV。部署时先升级服务端，再升级客户端。

Murmur 负责鉴权、大小检查、幂等回放和写入时间线。服务端调用 Galac Voice 的 DashScope 引擎，使用 `CloudOnly` 和 `Batch`。客户端无需供应商凭据。下方合成语音测试会先用 Galac Voice 的 PCM 编码器生成 WAV，再经真实上传路由验证重试只产生一条记录。

`POST /api/v1/fragments/voice` 接收 multipart 字段 `file`，按文件扩展名确定转写格式。单个音频文件上限为 7 MiB 与 MAX_VOICE_UPLOAD_BYTES 的较小值。空文件返回 400，超出限制返回 413，未识别出文字返回 422。

新客户端为每段录音传入独立的 UUIDv4 `Idempotency-Key`。同账号下重复提交相同格式和字节返回原记录及 `Idempotency-Replayed: true`。复用键提交不同数据或引用已删除的记录返回 409。并发请求可能多次转写，数据库事务保证只创建一条记录。未传该头的旧客户端仍按单次请求创建。

### macOS 语音联调

从 `server/` 运行，提前设置 `TEST_DATABASE_URL` 指向专用 PostgreSQL 测试库。测试通过系统 Tingting 语音生成一条 16 kHz 单声道中文 WAV，使用本地测试身份经由 HTTP 上传，校验转写关键词「图书馆」、重复提交和时间线回读。测试不调用 DeepSeek。

```sh
# 本地协议检查，使用模拟的识别服务
cargo test --locked --lib tests::voice_smoke -- --exact --ignored --nocapture

# 真实识别，将合成语音发送到 DashScope，可能计费
MURMUR_LIVE_ASR=1 cargo test --locked --lib tests::voice_smoke -- --exact --ignored --nocapture
```

真实识别读取环境变量或 `server/.env` 中的 `DASHSCOPE_API_KEY`、工作空间、地域与模型设置。输出中的 `provider=DashScope` 表示真实识别已通过。测试使用合成音频，真机麦克风需[单独验证](../native/README.md#ios-语音记录)。

## 生产部署与规范发版

生产主机使用 [Compose](deploy/compose.yaml) 运行非 root API 和独立 PostgreSQL。API 绑定 `127.0.0.1:19000`，数据库只在内部网络可达。环境文件 `.env` 权限为 0600，包括独立的随机十六进制 `POSTGRES_PASSWORD`、`APP_PASSWORD` 与模型服务配置。

**禁止直接在服务器上修改源码**。所有发布统一通过仓库根目录的 [scripts/deploy-server.sh](../scripts/deploy-server.sh) 执行：

```sh
# 正常发布（要求 server/ 无未提交改动，自动跑 clippy/单测、锁版本 vendor、备份数据库、离线构建、原子替换并冒烟校验）
MURMUR_DEPLOY_HOST=your-host MURMUR_DEPLOY_DIR=/srv/murmur scripts/deploy-server.sh

# 一键回滚到上一个二进制
MURMUR_DEPLOY_HOST=your-host MURMUR_DEPLOY_DIR=/srv/mur scripts/deploy-server.sh --rollback
```

[HTTPS 安装脚本](deploy/https.sh) 适用于现有 Nginx 和 Certbot 主机，代理健康检查、业务 API 与流式语音 WebSocket。

## 实时语音转写

配置有效的 `DASHSCOPE_API_KEY`，按需设置工作空间和地域，添加以下环境变量后重启服务。使用 Compose 时重新创建服务容器，并更新 HTTPS 代理配置以支持 WebSocket 升级，见 [https.sh](deploy/https.sh)。

```env
ASR_STREAMING_ENABLED=true
ASR_STREAMING_MODEL=qwen-audio-3.1-asr-flash-message
```

连接 `/api/v1/fragments/voice/stream` 使用 WSS 和带 `murmur:write` 权限的 Bearer 请求头。服务未开启或引擎未配置时返回 503。客户端在握手中发送 `X-Murmur-Audio: opus-16k-v1`，只有服务端响应同一值才使用 Opus，每条二进制消息含一包。未协商时仍可发送 16 kHz 单声道 PCM16LE 二进制帧，每帧不超过 16 KiB，总计不超过 220 秒及服务端音频字节限制。结束时发送文本 `finish`。服务端解码后向上游发送 PCM。每条 `{"preview":"…"}` 替换整个预览，Opus 模式只返回最近 20 个字符并跳过重复预览，仅 `{"final":"…"}` 可以保存。断开连接不会创建记录。

客户端确认发送后通过 `POST /api/v1/fragments` 提交 `input_type=voice` 的最终文本并携带幂等键。若未收到最终文本，客户端直接改用原有整段音频接口。模型的实际可用性取决于 DashScope 账号和地域。
