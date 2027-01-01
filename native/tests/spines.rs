//! The spine pages against an account a fake server answers for.
use murmur_core::{AccountId, Fragment, Page, PageItem, Remote, UploadError, library};
use nsh_app_murmur::test_ids::sel;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

const ACCOUNT: &str = "0195a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
const RECORD: &str = "今天跑了五公里，晚上想吃火锅。";
const QUOTE: &str = "跑了五公里";

fn has(app: &Headless, selector: &str) -> bool {
    app.screen().matches(selector) == Ok(true)
}

fn local_date(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%Y 年 %-m 月 %-d 日")
        .to_string()
}

fn evidence() -> Value {
    json!({
        "source_id": "f1",
        "quote": QUOTE,
        "start": 2,
        "end": 7,
        "content_hash": "h1",
        "created_at": "2026-12-01T08:30:00Z",
        "speaker": "user",
        "offset_unit": "unicode_code_point",
        "attribution": null,
        "temporal_scope": null,
        "stance": null
    })
}

fn assertion(id: &str, text: &str, day: u32) -> Value {
    json!({
        "id": id,
        "kind": "summary",
        "text": text,
        "evidence": [evidence()],
        "created_at": format!("2026-12-{day:02}T08:30:00Z")
    })
}

fn spine(id: &str, title: &str, assertions: Vec<Value>) -> Value {
    json!({
        "id": id,
        "title": title,
        "visibility": "visible",
        "status": "active",
        "predecessor_ids": [],
        "successor_ids": [],
        "assertions": assertions,
        "created_at": "2026-12-01T08:30:00Z"
    })
}

fn connection() -> Value {
    json!({
        "id": "c1",
        "spine_ids": ["a", "b"],
        "text": "两者都提到晚间安排",
        "evidence": [evidence()]
    })
}

fn proposal() -> Value {
    json!({
        "id": "p1",
        "operation": "merge",
        "result_visibility": null,
        "spine_ids": ["a", "b"],
        "before": [
            {"id": "a", "title": "跑步习惯", "summary": "开始尝试跑步"},
            {"id": "b", "title": "晚饭", "summary": "晚饭常吃火锅"}
        ],
        "replacements": [{
            "title": "跑步与晚饭",
            "summary": "跑完步后想吃火锅",
            "evidence": [evidence()]
        }],
        "reason": "两条都在讲同一天的安排",
        "evidence": [evidence()]
    })
}

fn view() -> Value {
    json!({
        "revision": 3,
        "spines": [
            spine("a", "跑步习惯", vec![
                assertion("a1", "开始尝试跑步", 1),
                assertion("a2", "最近一周跑了三次", 2)
            ]),
            spine("b", "晚饭", vec![assertion("b1", "晚饭常吃火锅", 2)])
        ],
        "connections": [connection()],
        "proposals": [proposal()],
        "notice": null
    })
}

fn detail() -> Value {
    let mut spine = spine(
        "a",
        "跑步习惯",
        vec![
            assertion("a1", "开始尝试跑步", 1),
            assertion("a2", "最近一周跑了三次", 2),
        ],
    );
    let fields = spine.as_object_mut().unwrap();
    fields.insert("revision".into(), json!(4));
    fields.insert("connections".into(), json!([connection()]));
    fields.insert("proposals".into(), json!([proposal()]));
    fields.insert(
        "messages".into(),
        json!([
            {"id": "m1", "role": "user", "content": "我最近跑得更多了", "evidence": [],
             "created_at": "2026-12-03T09:00:00Z"},
            {"id": "m2", "role": "assistant", "content": "听起来跑步在变成日常",
             "evidence": [evidence()], "created_at": "2026-12-03T09:00:01Z"}
        ]),
    );
    spine
}

fn source() -> Value {
    json!({
        "id": "f1",
        "content": RECORD,
        "content_hash": "h1",
        "created_at": "2026-12-01T08:30:00Z",
        "speaker": "user",
        "kind": "fragment"
    })
}

#[derive(Default)]
struct State {
    view: Value,
    detail: Value,
    source: Value,
    /// What the next library request fails with.
    fail: Option<UploadError>,
    /// Whether the next library request is held until the test lets it answer.
    hold: bool,
    calls: Vec<String>,
    bodies: Vec<Value>,
}

/// One account's server: the spine endpoints answer from the state, every
/// other request is refused.
struct Fake {
    account: AccountId,
    state: Mutex<State>,
    /// Without permits while a request is held; closing it lets the request through.
    gate: tokio::sync::Semaphore,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.gate.close();
    }
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            account: AccountId::parse(ACCOUNT).unwrap(),
            gate: tokio::sync::Semaphore::new(0),
            state: Mutex::new(State {
                view: view(),
                detail: detail(),
                source: source(),
                ..Default::default()
            }),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.state.lock().unwrap().calls.clone()
    }

    fn count(&self, call: &str) -> usize {
        self.calls().iter().filter(|c| c.as_str() == call).count()
    }

    /// The body of the last request made to `call`.
    fn body(&self, call: &str) -> Value {
        let state = self.state.lock().unwrap();
        state
            .calls
            .iter()
            .rposition(|c| c == call)
            .and_then(|at| state.bodies.get(at).cloned())
            .unwrap_or(Value::Null)
    }

    fn fail_next(&self, error: UploadError) {
        self.state.lock().unwrap().fail = Some(error);
    }

    /// Holds the next library request until [`Fake::release`].
    fn hold_next(&self) {
        self.state.lock().unwrap().hold = true;
    }

    /// Lets a held request answer.
    fn release(&self) {
        self.gate.add_permits(1);
    }

    fn set_view(&self, view: Value) {
        self.state.lock().unwrap().view = view;
    }

    fn set_source(&self, source: Value) {
        self.state.lock().unwrap().source = source;
    }
}

#[async_trait::async_trait]
impl Remote for Fake {
    fn account(&self) -> AccountId {
        self.account
    }

    async fn library(&self, request: &library::Request) -> Result<Value, UploadError> {
        let query: Vec<String> = request
            .parameters()
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        let path: Vec<String> = request.path().to_vec();
        let method = request.method().as_str().to_owned();
        let body = request.body().cloned().unwrap_or(Value::Null);
        let (held, fail) = {
            let mut state = self.state.lock().unwrap();
            state.calls.push(if query.is_empty() {
                format!("{method} {}", path.join("/"))
            } else {
                format!("{method} {}?{}", path.join("/"), query.join("&"))
            });
            state.bodies.push(body.clone());
            (std::mem::take(&mut state.hold), state.fail.take())
        };
        if held {
            let _ = self.gate.acquire().await;
        }
        if let Some(error) = fail {
            return Err(error);
        }
        let mut state = self.state.lock().unwrap();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let method = method.as_str();
        let hidden = request
            .parameters()
            .iter()
            .any(|(key, value)| *key == "include_hidden" && value == "true");
        Ok(match (method, path.as_slice()) {
            ("GET", ["spines"]) => {
                let mut view = state.view.clone();
                if hidden {
                    let mut spine = spine("h", "隐藏的脉络", vec![assertion("h1", "很少再提", 1)]);
                    spine["visibility"] = json!("hidden");
                    view["spines"].as_array_mut().unwrap().push(spine);
                }
                view
            }
            ("POST", ["spines", "review"]) => {
                state.view["notice"] = json!("部分联系还不够明确，暂未展示。");
                state.view.clone()
            }
            ("PUT", ["spines", _]) => {
                if let Some(title) = body["title"].as_str() {
                    state.detail["title"] = json!(title);
                    state.view["spines"][0]["title"] = json!(title);
                }
                if let Some(visibility) = body["visibility"].as_str() {
                    state.detail["visibility"] = json!(visibility);
                    state.view["spines"][0]["visibility"] = json!(visibility);
                }
                state.detail.clone()
            }
            ("POST", ["spines", _, "messages"]) => {
                let count = state.detail["messages"].as_array().unwrap().len();
                let message = json!({
                    "id": format!("m{}", count + 1),
                    "role": "user",
                    "content": body["text"].as_str().unwrap_or_default(),
                    "evidence": [],
                    "created_at": "2026-12-03T10:00:00Z"
                });
                state.detail["messages"]
                    .as_array_mut()
                    .unwrap()
                    .push(message);
                state.detail.clone()
            }
            ("POST", ["spines", _, "adjust"]) => state.view.clone(),
            ("POST", ["spines", _, "assertions", assertion, "deny"]) => {
                state.detail["assertions"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|a| a["id"] != *assertion);
                state.detail.clone()
            }
            ("POST", ["spines", "proposals", proposal, "decision"]) => {
                state.detail["proposals"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| p["id"] != *proposal);
                state.view["proposals"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| p["id"] != *proposal);
                state.view.clone()
            }
            ("GET", ["spines", "sources", _]) => state.source.clone(),
            ("GET", ["spines", _]) => state.detail.clone(),
            _ => return Err(UploadError::NotFound),
        })
    }

    async fn upload_voice(&self, _key: uuid::Uuid, _wav: &[u8]) -> Result<PageItem, UploadError> {
        Err(UploadError::Rejected)
    }

    async fn list(&self, _cursor: Option<&str>) -> Result<Page, UploadError> {
        Ok(Page {
            items: vec![],
            next_cursor: None,
            has_more: false,
        })
    }

    async fn create(&self, _key: uuid::Uuid, _text: &str) -> Result<Fragment, UploadError> {
        Err(UploadError::Rejected)
    }
}

fn start(dir: &Path, account: Option<Arc<Fake>>) -> Headless {
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config.context.with(nsh_app_murmur::LocalOnly);
    if let Some(fake) = account {
        config.context = config.context.with(nsh_app_murmur::TestAccount(fake));
    }
    config.data_dir = Some(dir.to_owned());
    let zh = nsh_core::platform::Locale::parse("zh-CN").unwrap();
    config.environment.locale = zh;
    config.environment.locale_settings.languages = nsh_core::platform::Languages::one(zh);
    Headless::start(config).unwrap()
}

fn guest() -> (tempfile::TempDir, Headless) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path(), None);
    app.wait_for(sel::TIMELINE_EMPTY).unwrap();
    (dir, app)
}

fn signed_in() -> (tempfile::TempDir, Headless, Arc<Fake>) {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut app = start(dir.path(), Some(fake.clone()));
    app.wait_for(sel::TIMELINE_EMPTY).unwrap();
    (dir, app, fake)
}

fn open_overview(app: &mut Headless) -> Result<(), String> {
    app.press(sel::NAV_SPINES)
}

/// The overview, open on a spine's page.
fn open_spine(app: &mut Headless) -> Result<(), String> {
    open_overview(app)?;
    app.wait_for("跑步习惯")?;
    app.press("text:跑步习惯")?;
    app.wait_for(sel::SPINE_DETAIL_TIMELINE)
}

/// Lets the app run until `done`, or gives up after a while.
fn until(app: &mut Headless, what: &str, done: impl Fn() -> bool) -> Result<(), String> {
    for _ in 0..200 {
        if done() {
            return Ok(());
        }
        app.next_change(Duration::from_millis(50))?;
    }
    Err(format!("timed out waiting for {what}"))
}

#[test]
fn a_guest_is_asked_to_log_in() -> Result<(), String> {
    let (_dir, mut app) = guest();
    open_overview(&mut app)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(!has(&app, sel::SPINES_REFRESH));
    assert!(!app.shows("查看已隐藏"));
    // The way in is the Settings modal sheet.
    app.press(sel::LOGIN_PROMPT_CONFIRM)?;
    app.wait_for(sel::SETTINGS_LOGIN)?;
    assert!(!has(&app, sel::LOGIN_PROMPT_CONFIRM));
    Ok(())
}

#[test]
fn overview_prioritizes_ideas_and_keeps_decisions_in_detail() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_overview(&mut app)?;
    app.wait_for("跑步习惯")?;
    assert!(app.shows("晚饭"));
    assert!(app.shows("最近一周跑了三次"));
    assert!(!app.shows("2 节点"));
    assert!(app.shows(&format!(
        "最近记录 · {}",
        local_date("2026-12-01T08:30:00Z")
    )));
    assert!(!app.shows("两者都提到晚间安排"));
    app.press(sel::SPINES_LINKS_TOGGLE)?;
    assert!(app.shows("跑步习惯 ↔ 晚饭"));
    assert!(app.shows("两者都提到晚间安排"));
    assert!(!app.shows("合并建议"));
    assert!(!app.shows("两条都在讲同一天的安排"));
    assert!(!app.shows("跑步与晚饭"));
    assert!(!app.shows("隐藏的脉络 · 已隐藏"));
    assert_eq!(fake.count("GET spines?include_hidden=false"), 1);

    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.press(sel::SETTINGS_SHOW_HIDDEN_SPINES)?;
    app.press(sel::SETTINGS_CLOSE)?;
    app.wait_for("隐藏的脉络 · 已隐藏")?;
    assert_eq!(fake.count("GET spines?include_hidden=true"), 1);
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.press(sel::SETTINGS_SHOW_HIDDEN_SPINES)?;
    app.press(sel::SETTINGS_CLOSE)?;
    app.wait_for_gone("text:隐藏的脉络 · 已隐藏", Duration::from_secs(5))?;

    app.press(sel::SPINES_REFRESH)?;
    app.wait_for("部分联系还不够明确，暂未展示。")?;
    assert_eq!(fake.count("POST spines/review"), 1);
    Ok(())
}

#[test]
fn a_failed_read_can_be_retried_and_an_empty_account_is_explained() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    fake.fail_next(UploadError::Transient);
    open_overview(&mut app)?;
    app.wait_for(sel::SPINES_RETRY)?;
    assert!(!has(&app, sel::SPINES_EMPTY));
    fake.set_view(json!({
        "revision": 1, "spines": [], "connections": [], "proposals": [], "notice": null
    }));
    app.press(sel::SPINES_RETRY)?;
    app.wait_for(sel::SPINES_EMPTY)?;
    assert!(!has(&app, sel::SPINES_RETRY));
    Ok(())
}

#[test]
fn a_spine_is_renamed_hidden_chatted_with_adjusted_and_corrected() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.wait_for(&format!(
        "{} · 念念的理解",
        local_date("2026-12-02T08:30:00Z")
    ))?;
    assert!(!app.shows("开始尝试跑步"));
    app.press(sel::SPINE_EARLIER)?;
    assert!(app.shows("开始尝试跑步"));
    assert!(app.shows("我最近跑得更多了"));
    assert!(app.shows("听起来跑步在变成日常"));
    assert!(app.shows("与其他脉络的联系"));

    app.press(sel::SPINE_MANAGE)?;
    app.type_text(sel::SPINE_RENAME_INPUT, "新的名字")?;
    app.press(sel::SPINE_RENAME_SAVE)?;
    app.wait_for("新的名字")?;
    assert_eq!(fake.body("PUT spines/a"), json!({"title": "新的名字"}));
    assert_eq!(app.screen().input_text(sel::SPINE_RENAME_INPUT)?, Some(""));

    app.press(sel::SPINE_HIDE)?;
    app.wait_for(sel::SPINE_RESTORE)?;
    assert_eq!(fake.body("PUT spines/a"), json!({"visibility": "hidden"}));

    // The shortcut sends for the page in front; the timeline under it stays out.
    app.type_text(sel::SPINE_CHAT_INPUT, "还想聊聊")?;
    app.press_key("mod+enter")?;
    app.wait_for("还想聊聊")?;
    assert_eq!(
        fake.body("POST spines/a/messages"),
        json!({"text": "还想聊聊"})
    );
    assert_eq!(app.screen().input_text(sel::SPINE_CHAT_INPUT)?, Some(""));
    assert!(!has(&app, sel::TIMELINE_EMPTY));

    app.press(sel::SPINE_ADJUST_TOGGLE)?;
    app.wait_for(sel::SPINE_ADJUST_SUBMIT)?;
    app.type_text(sel::SPINE_CHAT_INPUT, "把晚饭拆出去")?;
    app.press(sel::SPINE_ADJUST_SUBMIT)?;
    until(&mut app, "the adjust request", || {
        fake.count("POST spines/a/adjust") == 1
    })?;
    assert_eq!(
        fake.body("POST spines/a/adjust"),
        json!({"text": "把晚饭拆出去"})
    );
    assert_eq!(fake.count("POST spines/a/messages"), 1);
    app.wait_for(sel::SPINE_ADJUST_SUBMIT)?;
    app.wait_for("这次没有新增调整建议。")?;
    app.wait_for("已有建议")?;
    assert!(!app.shows("新建议"));

    app.wait_for("合并建议")?;
    app.press(&format!("{} >> nth=1", sel::SPINE_ASSERTION_EVIDENCE))?;
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_DENY))?;
    app.wait_for_gone("text:开始尝试跑步", Duration::from_secs(5))?;
    assert_eq!(fake.count("POST spines/a/assertions/a1/deny"), 1);
    assert!(app.shows(&format!(
        "{} · 念念的理解",
        local_date("2026-12-02T08:30:00Z")
    )));
    assert!(app.shows("最近一周跑了三次"));
    Ok(())
}

#[test]
fn a_failed_send_gives_the_draft_back() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.type_text(sel::SPINE_CHAT_INPUT, "发不出去的话")?;
    fake.fail_next(UploadError::Transient);
    app.press(sel::SPINE_CHAT_SEND)?;
    app.wait_for("请稍后重试，记录和已有脉络会保留。")?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("发不出去的话")
    );
    app.press(sel::SPINE_CHAT_SEND)?;
    app.wait_for("发不出去的话")?;
    assert_eq!(fake.count("POST spines/a/messages"), 2);
    Ok(())
}

#[test]
fn a_conflict_reads_again_and_asks_for_confirmation() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    let reads = fake.count("GET spines/a");
    app.press(sel::SPINE_MANAGE)?;
    fake.fail_next(UploadError::Conflict);
    app.press(sel::SPINE_HIDE)?;
    app.wait_for("记录或脉络已变化，已重新读取，请再确认一次。")?;
    until(&mut app, "the page to read again", || {
        fake.count("GET spines/a") == reads + 1
    })?;
    // The message stays until the user acts again.
    app.wait_for(sel::SPINE_HIDE)?;
    assert!(app.shows("记录或脉络已变化，已重新读取，请再确认一次。"));
    app.press(sel::SPINE_HIDE)?;
    app.wait_for(sel::SPINE_RESTORE)?;
    assert!(!app.shows("记录或脉络已变化，已重新读取，请再确认一次。"));
    Ok(())
}

#[test]
fn a_proposal_is_turned_down_on_request() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    assert!(!has(&app, sel::SPINE_PROPOSAL_KEEP));
    app.press(sel::SPINE_PROPOSALS_TOGGLE)?;
    app.wait_for(sel::SPINE_PROPOSAL_KEEP)?;
    assert!(app.shows("跑步与晚饭"));
    assert_eq!(fake.count("POST spines/proposals/p1/decision"), 0);
    app.press(sel::SPINE_PROPOSAL_KEEP)?;
    app.wait_for_gone(sel::SPINE_PROPOSAL_KEEP, Duration::from_secs(5))?;
    assert_eq!(
        fake.body("POST spines/proposals/p1/decision"),
        json!({"accept": false})
    );
    Ok(())
}

#[test]
fn a_proposal_is_applied_on_request() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    assert!(!has(&app, sel::SPINE_PROPOSAL_CONFIRM));
    app.press(sel::SPINE_PROPOSALS_TOGGLE)?;
    app.wait_for(sel::SPINE_PROPOSAL_CONFIRM)?;
    assert!(app.shows("跑步与晚饭"));
    assert_eq!(fake.count("POST spines/proposals/p1/decision"), 0);
    app.press(sel::SPINE_PROPOSAL_CONFIRM)?;
    app.wait_for_gone(sel::SPINE_PROPOSAL_CONFIRM, Duration::from_secs(5))?;
    assert_eq!(
        fake.body("POST spines/proposals/p1/decision"),
        json!({"accept": true})
    );
    Ok(())
}

#[test]
fn a_source_shows_the_record_and_marks_the_quote() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_EVIDENCE))?;
    app.press("text:“跑了五公里” >> nth=0")?;
    app.wait_for(RECORD)?;
    assert!(app.screen().span_style("text:今天")?.background.is_none());
    assert!(
        app.screen()
            .span_style("text:跑了五公里")?
            .background
            .is_some()
    );
    assert_eq!(fake.count("GET spines/sources/f1"), 1);

    // Back goes one page at a time.
    app.back()?;
    app.wait_for(sel::SPINE_DETAIL_TIMELINE)?;
    app.back()?;
    app.wait_for(sel::SPINES_REFRESH)?;
    app.back()?;
    app.wait_for(sel::CAPTURE_OPEN)?;

    // A record that no longer says what the quote says is shown unmarked.
    fake.set_source(json!({
        "id": "f1", "content": RECORD, "content_hash": "changed",
        "created_at": "2026-12-01T08:30:00Z", "speaker": "user", "kind": "fragment"
    }));
    open_spine(&mut app)?;
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_EVIDENCE))?;
    app.press("text:“跑了五公里” >> nth=0")?;
    app.wait_for(RECORD)?;
    assert!(
        app.screen()
            .span_style("text:跑了五公里")?
            .background
            .is_none()
    );
    Ok(())
}

#[test]
fn a_source_that_cannot_be_read_says_so() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    fake.fail_next(UploadError::NotFound);
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_EVIDENCE))?;
    app.press("text:“跑了五公里” >> nth=0")?;
    app.wait_for(sel::SPINE_SOURCE_RETRY)?;
    assert!(!app.shows(RECORD));
    app.press(sel::SPINE_SOURCE_RETRY)?;
    app.wait_for(RECORD)?;
    Ok(())
}

#[test]
fn a_change_that_lands_after_its_page_is_left_reaches_the_overview() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.press(sel::SPINE_MANAGE)?;
    fake.hold_next();
    app.press(sel::SPINE_HIDE)?;
    // The page is left while its request is still on its way.
    app.back()?;
    app.wait_for(sel::SPINES_REFRESH)?;
    fake.release();
    // The answer lands on a page that is gone: nothing of it is written there,
    // and the overview reads again.
    app.wait_for("跑步习惯 · 已隐藏")?;
    assert!(!has(&app, sel::SPINE_RESTORE));
    app.back()?;
    app.wait_for(sel::CAPTURE_OPEN)?;
    open_overview(&mut app)?;
    app.wait_for("跑步习惯 · 已隐藏")?;
    Ok(())
}

#[test]
fn signing_out_drops_what_the_account_left_on_screen() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_EVIDENCE))?;
    app.press("text:“跑了五公里” >> nth=0")?;
    app.wait_for(RECORD)?;
    app.back()?;
    app.back()?;
    app.wait_for(sel::SPINES_REFRESH)?;
    app.back()?;
    app.wait_for(sel::USER_MENU)?;
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_LOGOUT)?;
    app.wait_for(sel::TIMELINE_EMPTY)?;

    let reads = fake.count("GET spines?include_hidden=false");
    open_overview(&mut app)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(!app.shows("跑步习惯"));
    assert!(!app.shows(RECORD));
    assert_eq!(fake.count("GET spines?include_hidden=false"), reads);
    Ok(())
}

#[test]
fn drafts_stay_in_their_own_mode() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.type_text(sel::SPINE_CHAT_INPUT, "下周再跑")?;
    app.press(sel::SPINE_ADJUST_TOGGLE)?;
    assert_eq!(app.screen().input_text(sel::SPINE_CHAT_INPUT)?, Some(""));
    app.type_text(sel::SPINE_CHAT_INPUT, "改为晨跑")?;
    app.press(sel::SPINE_ADJUST_BACK_CHAT)?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("下周再跑")
    );
    app.press(sel::SPINE_ADJUST_TOGGLE)?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("改为晨跑")
    );
    assert_eq!(
        fake.count("POST spines/a/adjust") + fake.count("POST spines/a/messages"),
        0
    );
    Ok(())
}

#[test]
fn desktop_overview_orders_by_user_sources_and_skips_ai_dates() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config
        .context
        .with(nsh_app_murmur::LocalOnly)
        .with(nsh_app_murmur::TestAccount(fake.clone()));
    config.data_dir = Some(dir.path().to_owned());
    config.environment.os = nsh_core::platform::Os::MacOs;
    config.environment.os_version = (26, 0);
    let zh = nsh_core::platform::Locale::parse("zh-CN").unwrap();
    config.environment.locale = zh;
    config.environment.locale_settings.languages = nsh_core::platform::Languages::one(zh);
    let mut v = view();
    v["spines"][0]["assertions"][0]["evidence"][0]["speaker"] = json!("assistant");
    v["spines"][0]["assertions"][0]["evidence"][0]["created_at"] = json!("2026-12-15T00:00:00Z");
    v["spines"][1]["assertions"][0]["evidence"][0]["created_at"] = json!("2026-12-04T00:00:00Z");
    v["spines"][0]["assertions"]
        .as_array_mut()
        .unwrap()
        .reverse();
    fake.set_view(v);
    config.viewport =
        nsh_core::geometry::Size::new(nsh_core::prelude::px(1180.), nsh_core::prelude::px(800.));
    let mut app = Headless::start(config).unwrap();
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::NAV_SPINES)?;
    app.wait_for(&format!(
        "最近记录 · {}",
        local_date("2026-12-04T00:00:00Z")
    ))?;
    assert!(app.shows("最近一周跑了三次") && !app.shows("开始尝试跑步"));
    assert!(!app.shows(&format!(
        "最近记录 · {}",
        local_date("2026-12-15T00:00:00Z")
    )));
    let y = |q| app.screen().layout(q).unwrap().unwrap().bounds.origin.y;
    assert!(y("text:晚饭") < y("text:跑步习惯"));
    app.press("text:跑步习惯")?;
    app.wait_for(sel::SPINE_DETAIL_TIMELINE)?;
    assert!(!has(&app, sel::SPINE_PROPOSAL_CONFIRM));
    Ok(())
}

#[test]
fn unrelated_proposals_are_not_actionable_in_detail() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    fake.state.lock().unwrap().detail["proposals"][0]["spine_ids"] = json!(["b", "c"]);
    open_spine(&mut app)?;
    assert!(!has(&app, sel::SPINE_PROPOSALS_TOGGLE) && !has(&app, sel::SPINE_PROPOSAL_CONFIRM));
    assert_eq!(fake.count("POST spines/proposals/p1/decision"), 0);
    Ok(())
}

#[test]
fn adjustment_reveals_new_suggestion_after_long_chat_and_keeps_both_drafts() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    use nsh_core::{geometry::Size, prelude::px};
    app.set_viewport(Size::new(px(390.), px(720.)))?;
    fake.state.lock().unwrap().detail["messages"] = json!(
        (0..18)
            .map(|i| json!({
                "id":format!("old{i}"),"role":"user","content":format!("之前的聊天 {i}"),
                "evidence":[],"created_at":"2026-12-03T09:00:00Z"
            }))
            .collect::<Vec<_>>()
    );
    open_spine(&mut app)?;
    app.type_text(sel::SPINE_CHAT_INPUT, "先别发")?;
    app.press(sel::SPINE_ADJUST_TOGGLE)?;
    let mut fresh = proposal();
    fresh["id"] = json!("p2");
    fresh["operation"] = json!("split");
    fake.state.lock().unwrap().detail["proposals"] = json!([proposal(), fresh]);
    app.type_text(sel::SPINE_CHAT_INPUT, "拆开这两件事")?;
    app.press(sel::SPINE_ADJUST_SUBMIT)?;
    app.wait_for("拆分建议")?;
    app.wait_for("新建议")?;
    app.wait_for("已有建议")?;
    app.wait_until("new suggestion is visible without scrolling", Duration::from_secs(4),|s|{
        matches!(s.layout("text:拆分建议"),Ok(Some(v)) if !v.hidden && !v.clipped && v.bounds.origin.y.0>0. && v.bounds.origin.y.0<690.)
    })?;
    assert!(app.shows("新建议在前，确认后才会生效。"));
    assert_eq!(fake.count("POST spines/proposals/p2/decision"), 0);
    app.press(sel::SPINE_ADJUST_CONTINUE)?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("拆开这两件事")
    );
    app.type_text(sel::SPINE_CHAT_INPUT, "，保留原名")?;
    app.press(sel::SPINE_ADJUST_CONTINUE)?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("拆开这两件事，保留原名")
    );
    app.press(sel::SPINE_ADJUST_BACK_CHAT)?;
    assert_eq!(
        app.screen().input_text(sel::SPINE_CHAT_INPUT)?,
        Some("先别发")
    );
    Ok(())
}

#[test]
fn attribution_distinguishes_my_words_other_people_and_ai() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    let mut assistant = evidence();
    assistant["attribution"] = json!("assistant");
    let mut other = evidence();
    other["attribution"] = json!("other");
    {
        let mut s = fake.state.lock().unwrap();
        s.detail["messages"][1]["evidence"] = json!([assistant]);
        s.detail["connections"][0]["evidence"] = json!([other]);
    }
    open_spine(&mut app)?;
    app.press(&format!("{} >> nth=0", sel::SPINE_ASSERTION_EVIDENCE))?;
    for source in ["我的原话", "AI 上下文", "他人引述"] {
        app.wait_for(&format!(
            "{source} · {} · 查看完整记录",
            local_date("2026-12-01T08:30:00Z")
        ))?;
    }
    Ok(())
}

#[test]
fn failed_adjustment_keeps_request_without_presenting_old_suggestions() -> Result<(), String> {
    let (_dir, mut app, fake) = signed_in();
    open_spine(&mut app)?;
    app.press(sel::SPINE_ADJUST_TOGGLE)?;
    app.type_text(sel::SPINE_CHAT_INPUT, "重新组织")?;
    fake.fail_next(UploadError::Transient);
    app.press(sel::SPINE_ADJUST_SUBMIT)?;
    app.wait_until("request restored", Duration::from_secs(4), |s| {
        s.input_text(sel::SPINE_CHAT_INPUT) == Ok(Some("重新组织"))
    })?;
    assert!(!has(&app, sel::SPINE_PROPOSAL_CONFIRM) && !app.shows("我的调整请求"));
    Ok(())
}
