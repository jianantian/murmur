# murmur-core

在 Tokio 运行时中使用的独立客户端库。每个应用数据库只创建一个长期存活的 Client。宿主串行切换会话，UI 只接收 Session。

```rust
use murmur_core::{Client, Error};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let client = Client::open(":memory:").await?;
    let guest = client.guest().await?;
    let mut timeline = guest.watch_timeline();
    let id = guest.capture_text("今天想试试新的记录方式".into()).await?;
    let view = timeline.snapshot();
    assert_eq!(view.entries[0].local_id, id);
    assert_eq!(view.pending_count(), 1);
    Ok(())
}
```

实际使用时传入应用私有目录中的独立 SQLite 文件路径。表内含明文记录，请勿使用服务端数据库或共享目录。退出账号会隐藏该账号的本机记录，文件仍保留。当前没有迁移旧 Expo 队列或清除本机历史的功能。

## Emblem 原生认证

默认登录 `Settings::online()` 与 `Settings::staging_qa()` 使用同一组构建期登记，保留已安装应用的 QA 客户端、回调和安全存储位置。两者各自使用固定的 API 地址。`Settings::staging_compat()` 使用单独的兼容客户端和回调。三者均从已登记的 HTTPS 主通道派生，使用严格的 HTTPS discovery，回调和远程响应不能新增配对。只有显式调用 `Settings::development()` 才启用开发模式。

可信宿主独占一个 Auth 实例，使用 Emblem 上游的共享 emblem-native。Apple 平台示例在已签名应用中运行，需配置钥匙串权限和系统浏览器的 URL 回调。Android 宿主需实现 DeviceVault 的设备安全存储，禁止使用普通文件或业务 SQLite 代替。

```rust,no_run
# #[cfg(target_vendor = "apple")]
# async fn connect() -> Result<(), murmur_core::auth::AuthError> {
use murmur_core::{Client, auth::{Auth, AppleVault, Settings}};
let settings = Settings::development("http://127.0.0.1:4444", "http://127.0.0.1:9000")?;
let vault = AppleVault::new(&settings);
let client = Client::open("notes.sqlite").await?;
let mut auth = Auth::connect(client, settings, Box::new(vault)).await?;
let session = auth.restore().await?;
if session.account_id().is_none() {
    let browser_url = auth.begin_login().await?;
    // 交给系统浏览器。收到回调后调用 auth.complete_login(&callback).await。
}
# Ok(())
# }
```

1. connect 需要在线完成 OIDC 发现。正常启动调用 restore。若浏览器回调唤醒了已经退出的应用，直接将完整 URL 交给 complete_login。用户取消时用 cancel_login 传入本次登录的原始浏览器 URL。禁止记录授权地址、回调和凭据。开发回调固定为 com.murmur.app:/oauth/callback，生产使用 Settings::production 传入已登记的 HTTPS 地址。
2. 验证身份后 Auth 才会绑定访客记录。切换账号前调用 logout，使用返回的访客会话并检查远端撤销结果。此操作不会清除系统浏览器的 SSO Cookie。遇到 needs_login 时先恢复身份，遇到 RecoveryRequired 时重新发起登录。宿主不得同时打开两个指向同一安全存储项的实例。
3. UI 先读 snapshot，再循环等待 changed。订阅仅保留最新状态。收到 closed、切换账号或结束会话时丢弃旧快照。切换会撤销旧句柄，已经发送到网络的请求可能仍在服务端完成。
4. capture_text 成功表示已写入本机。查看 Entry.sync 判断当前操作状态，Delivery 保留创建回执与远端快照。超时等临时错误按 1 至 256 秒退避，可调用 retry 提前重试。冲突和永久拒绝保留原文。Synced 中的 enrichment_status 独立表示 AI 结果。

## 时间线分页与同步

Auth 登录或恢复成功后，先展示该账号本机缓存，再由后台任务自动刷新首屏。直接使用低层 Client::sign_in 的宿主自行调用 refresh。访客只能查看本机记录。

| 操作 | 行为 |
| --- | --- |
| `session.refresh().await` | 从最新记录开始，取回第一页 20 条，重置后续游标 |
| `session.load_more().await` | 接续上次成功的游标读取下一页，末页后不再请求 |
| `session.sync_all().await` | 从第一页开始遍历全部历史，核对已有记录、补齐缺失记录、清理已删除的远端记录 |
| `session.refresh_fragment(id).await` | 读取单条详情，按远端 ID 更新当前账号的本机缓存 |
| `session.set_spine_participation(id, enabled).await` | 更新该记录是否参与脉络梳理 |
| `session.update_record(local_id, text).await` | 提交本机正文及同步意图，未发出的创建直接使用新正文 |
| `session.delete_record(local_id).await` | 提交后立即从时间线隐藏，已发送的创建等拿到远端 ID 再删除 |
| `session.retry(local_id).await` | 提前重试退避中的操作，或重新提交已被拒绝的写入 |
| `session.retry_if(local_id, entry.sync).await` | 操作类型或状态已变化时返回 NotRetryable，适合界面回调 |
| `session.cancel_delete(local_id).await` | 仅撤销已明确失败的删除。恢复本机记录，通过 GET 核对云端正文 |

订阅 Timeline 的 loading、has_more、page_error，加载时禁用重复操作。并发翻页返回 Busy。失败时保留旧数据和上一次成功的游标。完整同步中断后，可用 load_more 逐页继续，或用 sync_all 重新开始。切换账号时取消在途请求并关闭旧订阅。

写入成功表示 SQLite 已提交。Timeline 的 `pending_count()` 包含隐藏的待删除记录，`has_mutation_errors()` 表示有写入被拒绝或冲突。临时失败自动退避，认证过期后用同一账号重新登录。已发送的创建按原正文、附件引用和幂等键重放，编辑单独同步。编辑回执只确认对应的本机操作序号。

### 同步失败恢复

`Entry.sync` 由当前账号的 SQLite 记录和待同步操作推导。重启无需重建内存队列。访客显示 Local，登录后按创建流程同步。Synced 表示原文已同步，AI 状态单独读取。Pending 和 Backoff 计入待处理，Failed 和冲突计入异常。删除只有在等待提交和自动重试期间隐藏。

- Failed(Create)、Failed(UploadImage) 和 Failed(Edit) 可以直接重试。修改正文后保存会使用新正文。图片读取或上传失败时必须先补齐附件才能创建。
- Failed(Delete) 可重试或取消。取消后保留本机正文，核对失败时显示 Failed(Reconcile)，重试只读取云端。正文不同进入 EditConflict，云端已删除进入 RemoteDeleted。
- CreateConflict 不能重放冲突的键。使用 save_as_new 另存，或确认后用 delete_record 丢弃本机副本。两者均不会删除同 ID 的远端记录。
- EditConflict 和 RemoteDeleted 需要用户明确选择。错误状态与等待自动重试的操作都保留本地内容，退出登录后仅原账号可见。

列表、详情和分析结果按 Fragment.revision 判断新旧。旧缓存缺少 revision 时按正文版本比较。编辑和删除只校验正文版本，更新标签或切换脉络参与状态不会触发正文冲突。

编辑器打开时保留 Fragment 的 content_version。保存时调用 `update_record_at(local_id, version, text)`。如果打开期间缓存已更新，或服务端拒绝旧版本，Entry.text 保留草稿，Entry.conflict 保存另一份正文及版本。用户确认后调用 `resolve_edit(local_id, conflict.content_version, text)`。采用云端正文只需更新缓存，采用本机或合并后的正文需再次通过条件写入。

删除确认框打开时记录版本，提交时调用 `delete_record_at(local_id, version)`。服务端要求 DELETE 携带 expected_version。版本不一致时恢复可见记录并保留双方内容，请用户核对后重新选择。无版本缓存先读云端，不能自动采用读到的新版本执行删除。云端已不存在的记录可直接完成删除。

编辑时收到 404，Entry.remote_deleted 会跨重启保留，本机仍可修改草稿。调用 `delete_record(local_id)` 接受删除，或调用 `save_as_new(local_id, text)` 将正文和本机图片保存到新记录。新记录使用独立的幂等键，重新上传本机图片，无法恢复仅云端存有的附件。替换操作在同一 SQLite 事务内完成。

服务端先确认原文，稍后补充标题和标签。对已同步、没有本机修改且处于 pending 的记录，Core 独立按版本退避读取，单个会话每秒至多发起一次，每个持续待处理版本最多九次。之后仍可手动刷新。

SQLite v5 自动升级 v1 至 v4。迁移时对旧版已阻塞且没有冲突正文的操作先读取服务端，避免盲目重发删除。旧缓存缺少正文版本时先读取远端，内容不同需人工确认。旧版被拒绝的无版本编辑也会恢复核对。旧客户端无法打开升级后的库。v2 未记录首次发送内容，迁移时仅对已知重试项冻结现有正文。关联数据随记录删除，提交后回收数据库同级 media 目录内无引用的文件，失败后在下次打开时重试。

时间线按账号与服务端 ID 合并，保留本机 local_id。时间线按创建时间倒序，同一微秒内按服务端 ID 倒序。刷新只更新已读取的页，遍历完成前仍显示旧缓存。不会按正文猜测重复记录。新记录的 local_id 也是创建幂等键和 v8 服务端记录 ID。读取已提交但创建回执尚未返回的记录时，直接绑定本机已发出的记录，保留后续编辑和删除。旧记录沿用原有映射。若其他账号在本机占用相同 UUID，分配独立的本机句柄。未同步的本地记录不参与远端删除清理。

每个 Session 保留一条有序写入队列。时间线分页、分析状态轮询、批量语音上传和实时语音可在图片上传期间继续。普通 GET 由调用者持有，最多同时四个。丢弃请求会取消读取，取消完整遍历保留最后提交的游标。登录后的首屏刷新由认证流程持有。

合并页面或详情前检查请求期间已确认的记录 ID。若记录仍存在且无待处理修改，允许较高正文版本更新缓存。旧响应不能恢复已删除记录，完整遍历也不能清除刚确认的创建。切换账号时撤销旧任务，SQLite 提交前再次核对会话代次。当前没有实时推送。每次写入按账号重读缓存，超大历史库尚未做性能验证。

## 语音记录

音频传输需要 CMake 和 C 编译器。客户端与服务端协商使用 60 ms Opus 包。整段上传和实时识别失败后的回退也优先压缩，压缩后更大或压缩接口返回 404 时使用 WAV。录音和客户端本地识别仍使用原始样本。传输格式由 galac-voice 的 `transport` 模块定义，见 [docs.rs](https://docs.rs/galac-voice/0.1.1/galac_voice/transport/index.html)。

在用户主动录音且系统授权后调用。Galac Voice 的 capture 模块用 CPAL 采集默认输入设备，通过环形缓冲区交给独立线程混合声道、重采样和编码。输出为 16 kHz、单声道、16 位 PCM WAV，最长 220 秒。已有原生音频采集的宿主也可以向 `voice_from_pcm(samples, rate)` 传入单声道 i16 数据。

```rust,no_run
# async fn capture(session: &murmur_core::Session, release: impl Future<Output=bool>) -> Result<(), murmur_core::voice::VoiceError> {
let mode = session.recognition_mode().await?;
let recording = session.record(mode).await?;
let preview = recording.preview(); // 实时模式下订阅 Preview，整段模式返回 None
let status = recording.watch_status(); // 订阅时长、达到上限和设备错误
if release.await {
    let mut clip = recording.stop().await?;
    let fragment_id = clip.upload().await?;
} else {
    recording.cancel().await;
}
# Ok(())
# }
```

- `start_recording()` 保留整段模式。宿主可以用 `set_recognition_mode` 持久化本机账号的选择。启用 `RecognitionMode::Streaming` 后，录音期间会向云端传输音频，取消不会写入记录。客户端使用 galac-voice 的 `capture` 模块和 `capture::start_with_pcm`。
- 预览只用于展示，流式连接关闭、队列溢出或松手后 8 秒内没有完整结果时，`upload()` 改为整段识别。收到最终结果时只提交文字。重试不会在两种提交方式之间切换。
- iOS 宿主提供 NSMicrophoneUsageDescription 并激活支持录音的 AVAudioSession。Android 宿主声明并请求 RECORD_AUDIO。macOS 宿主提供麦克风用途说明，沙盒应用还需要音频输入权限。进入后台时宿主应取消录音。
- 同一个 Client 同时只能录一条。访客不能录音。释放 Recording 会取消采集，达到时长上限自动停止采集，调用 stop 取出结果。切换账号后原会话的录音无法继续上传。
- 上传成功后，转写文本和 AI 处理状态进入时间线。临时失败时请保留原 VoiceClip，由用户决定是否重试 upload，复用相同请求内容与幂等键。服务端应先部署支持语音幂等的版本。录音不写入本机文件或 SQLite，退出应用、丢弃录音或销毁对象后无法找回未上传音频。

- 如果宿主已有端侧模型，可选择 `clip.transcribe_local(&engine, "zh").await`。该调用消耗录音，要求引擎声明 Local，只返回草稿，不触发上传或保存。当前 iOS UI 使用云端识别。
- 录音错误通过 `VoiceError::Capture` 返回，端侧识别错误通过 `VoiceError::Recognition` 返回。账号、权限和上传队列仍由 Murmur 管理。

## 主题、摘要与主线

登录后通过 Session 获取列表。每个 Listing 固定账号和筛选条件，首次加载或重新排序时调用 refresh，向下翻页调用 load_more。读取失败保留原有数据和游标，切换账号后旧列表返回空切片。列表只保存在内存中。主题和摘要需要配套服务端的时间戳与 ID 组合游标，旧时间戳游标仍可用于请求。

```rust,no_run
# async fn browse(s: &murmur_core::Session) -> Result<(), murmur_core::Error> {
use murmur_core::library::Period;
let mut topics = s.threads();
topics.refresh().await?;
if topics.has_more() {
    topics.load_more().await?;
}
if let Some(topic) = topics.items().first() {
    let detail = s.thread(&topic.id).await?;
}
let today = s.current_summary(Period::Daily).await?;
let visible = s.spines(false).await?;
# Ok(())
# }
```

- [主题与摘要](src/library.rs) 支持刷新主题摘要、按日或周筛选、查看详情和指定日期生成。当前周期没有内容时返回 None，日期边界使用服务端时区。生成或刷新后重新读取相关列表。
- [主线](src/spines.rs) 支持梳理、改名、隐藏、调整、提议确认、对话、否认断言和查阅来源。Source::quote 按 Unicode 码点取原文，来源版本或引文不匹配时返回 None。
- set_spine_participation 成功后时间线会发布更新。宿主应丢弃旧主线详情和来源，重新获取服务端视图。收到 Conflict 时重新加载并让用户确认。切换账号时释放所有旧快照。
- 读取不等待上传。修改脉络和触发模型生成等命令仍走有序写入队列。本地文本写入可独立完成。真实模型生成和提议校验由服务端负责。

## 本地验证

`emblem-native` 从 crates.io 获取。更新依赖时同时检查 core 和 native 的 Cargo.lock。CI 先执行 `cargo fetch --locked`，后续检查和测试离线运行。

`Session::display_name()` 来自 SDK 验证过的 ID Token 的可选 `name`。旧会话或未设置显示名的账号可能没有这个字段。仅用于界面展示，账号隔离仍使用原有身份标识。

Linux 构建 CPAL 需要 ALSA 开发头文件和 pkg-config。Ubuntu 安装 libasound2-dev 与 pkg-config。在本目录使用 Rust stable 运行以下命令。

```sh
CARGO_NET_GIT_FETCH_WITH_CLI=true cargo fetch --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
# Rust 客户端与 Axum 服务端联调，需先创建专用 PostgreSQL 测试库
export TEST_DATABASE_URL=postgresql://localhost/murmur_test
cargo test --locked --test server -- --ignored
```

测试使用临时 SQLite、可控制响应的 Remote、内存凭据存储及本地 OIDC 签发服务。认证测试运行真实 SDK 的 PKCE、签名验证、401 刷新、重启和撤销流程。无需真实令牌或 AI 服务。Axum 联调测试使用独立 PostgreSQL schema与测试身份，覆盖相同时间戳、多页读取、账号隔离以及合成音频上传。转写和 AI 处理使用测试替身。真实设备行为仍待验收。

### 真实 Emblem OIDC 授权

在本目录运行 `MURMUR_EMBLEM_ISSUER=... MURMUR_API_ORIGIN=... MURMUR_PRIMARY_CALLBACK=... cargo test --locked --lib auth::emblem_live -- --ignored --nocapture`。这是需要本人参与的独立测试，默认跳过。测试使用已注册的 `murmur-mobile` 和真实 HTTPS 回调，临时页面只监听本机随机端口，凭据和时间线仅存于内存。

打开测试打印的本机地址并点「登录 Emblem」。授权后浏览器进入配置的 HTTPS 回调页，未关联设备会显示纯文本提示，地址栏仍包含一次性授权码。仅将完整回调地址粘贴到刚启动的本机测试页，提交后清空剪贴板。切勿将回调发到聊天或写入日志。SDK 验证回调并换码，读取时间线，主动轮换令牌并再次读取，最后撤销本次刷新令牌并验证恢复为访客。测试不创建记录，不会验证 iPhone 自动唤起。
