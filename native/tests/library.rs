//! Account-scoped UI flows with real SQLite and a deterministic remote.
use murmur_core::{AccountId, Fragment, Page, PageItem, Remote, UploadError, library};
use nsh_app_murmur::test_ids::{sel, sel_rhythm_day, sel_rhythm_day_btn};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const WHEN: &str = "2026-12-03T08:00:00Z";

fn when_local() -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::parse_from_rfc3339(WHEN)
        .unwrap()
        .with_timezone(&chrono::Local)
}

fn has(app: &Headless, selector: &str) -> bool {
    app.screen().matches(selector) == Ok(true)
}

#[derive(Default)]
struct State {
    excluded: bool,
    deleted: bool,
    recovered: Option<String>,
    edited_content: Option<String>,
    edits: i64,
    refreshed: bool,
    fail_delete: bool,
    reject_delete: bool,
    pause_move: Option<Arc<tokio::sync::Notify>>,
    reject_edit: bool,
    reject_create: bool,
    pause_edit: Option<Arc<tokio::sync::Notify>>,
    fail_topics: bool,
    fail_page: bool,
    pause_page: Option<Arc<tokio::sync::Notify>>,
    paginate: bool,
    calls: Vec<String>,
}
#[derive(Default)]
struct Fake(Mutex<State>);

impl State {
    fn fragment(&self) -> Value {
        let content = self.edited_content.as_deref();
        let text = content.unwrap_or("河边有一只白鹭");
        let title = if content.is_some() {
            "更新后的散步"
        } else {
            "雨后散步"
        };
        json!({"id":"f","content_version":1+self.edits,"title":title,"content":text,"tags":["自然","观察"],"created_at":WHEN,
    "input_type":"text","thread_id":"t","enrichment_status":"done","spine_analysis_enabled":!self.excluded})
    }
}
fn topic(refreshed: bool) -> Value {
    json!({"id":"t","title":"城市漫步","summary": if refreshed {"重新整理的路线"}else{"沿着河岸走"},
    "created_at":WHEN,"updated_at":WHEN,"fragment_count":1,"fragments":[State::default().fragment()]})
}
fn summary(id: &str, text: &str, period: &str) -> Value {
    let day = when_local().date_naive();
    let (start, end) = match id {
        "past" => (
            day - chrono::Duration::days(13),
            day - chrono::Duration::days(7),
        ),
        "week" => (day - chrono::Duration::days(6), day),
        _ => (day, day),
    };
    json!({"id":id,"content":text,"type":period,"date_range_start":start.format("%Y-%m-%d").to_string(),"date_range_end":end.format("%Y-%m-%d").to_string(),"created_at":WHEN,"fragment_count":1})
}
#[async_trait::async_trait]
impl Remote for Fake {
    fn account(&self) -> AccountId {
        AccountId::parse("0195a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b").unwrap()
    }
    async fn list(&self, _: Option<&str>) -> Result<Page, UploadError> {
        let gate = self.0.lock().unwrap().pause_page.take();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        let mut state = self.0.lock().unwrap();
        if std::mem::take(&mut state.fail_page) {
            return Err(UploadError::Transient);
        }
        Ok(Page {
            items: if state.deleted {
                vec![]
            } else {
                vec![serde_json::from_value(state.fragment()).unwrap()]
            },
            next_cursor: None,
            has_more: false,
        })
    }
    async fn create(&self, _: uuid::Uuid, text: &str) -> Result<Fragment, UploadError> {
        if std::mem::take(&mut self.0.lock().unwrap().reject_create) {
            return Err(UploadError::Rejected);
        }
        self.0.lock().unwrap().recovered = Some(text.to_owned());
        Ok(serde_json::from_value(json!({"id":"new","content_version":1,"title":"已另存","tags":[],"enrichment_status":"done"})).unwrap())
    }
    async fn upload_voice(&self, _: uuid::Uuid, _: &[u8]) -> Result<PageItem, UploadError> {
        Err(UploadError::Rejected)
    }
    async fn library(&self, req: &library::Request) -> Result<Value, UploadError> {
        let action = format!("{} {}", req.method(), req.path().join("/"));
        if action == "POST afterthoughts/f/move" {
            let gate = self.0.lock().unwrap().pause_move.take();
            if let Some(gate) = gate {
                gate.notified().await;
                return Err(UploadError::Transient);
            }
        }
        if action == "PATCH fragments/f" {
            let gate = self.0.lock().unwrap().pause_edit.take();
            if let Some(gate) = gate {
                gate.notified().await;
            }
        }
        let mut s = self.0.lock().unwrap();
        s.calls.push(action.clone());
        let daily = summary("today", "今天观察了白鹭", "daily");
        Ok(match action.as_str() {
            "GET fragments/f" | "PATCH fragments/f" if s.deleted => {
                return Err(UploadError::NotFound);
            }
            "GET fragments/f" => s.fragment(),
            "PATCH fragments/f" => {
                let text = req.body().unwrap()["content"].as_str().unwrap().to_owned();
                if req.body().unwrap()["expected_version"] != 1 + s.edits {
                    return Err(UploadError::Conflict);
                }
                if std::mem::take(&mut s.reject_edit) {
                    return Err(UploadError::Rejected);
                }
                s.edits += 1;
                s.edited_content = Some(text);
                s.fragment()
            }
            "PUT fragments/f/spine-participation" => {
                s.excluded = !req.body().unwrap()["enabled"].as_bool().unwrap();
                s.fragment()
            }
            "POST afterthoughts/f/move" => {
                let expected = req
                    .parameters()
                    .iter()
                    .find(|(key, _)| *key == "expected_version")
                    .map(|(_, v)| v);
                if expected != Some(&(1 + s.edits).to_string()) {
                    return Err(UploadError::Conflict);
                }
                if std::mem::take(&mut s.reject_delete) {
                    return Err(UploadError::Rejected);
                }
                if std::mem::take(&mut s.fail_delete) {
                    return Err(UploadError::Transient);
                }
                s.deleted = true;
                Value::Null
            }
            "GET threads" => {
                if std::mem::take(&mut s.fail_topics) {
                    return Err(UploadError::Transient);
                }
                if s.paginate {
                    if let Some((_, cursor)) =
                        req.parameters().iter().find(|(name, _)| *name == "cursor")
                    {
                        assert_eq!(cursor, "next");
                        s.paginate = false;
                        let mut second = topic(false);
                        second["id"] = json!("t2");
                        second["title"] = json!("公园观鸟");
                        json!({"items":[second],"has_more":false})
                    } else {
                        json!({"items":[topic(false)],"has_more":true,"next_cursor":"next"})
                    }
                } else {
                    json!({"items":[topic(s.refreshed)],"has_more":false})
                }
            }
            "GET threads/t" => topic(s.refreshed),
            "POST threads/t/refresh" => {
                s.refreshed = true;
                topic(true)
            }
            "GET summaries" => {
                let mut reflection = summary("week", "本周在城市里散步", "reflection");
                reflection["trigger_reason"] = json!("shift");
                reflection["title"] = json!("关于城市漫步的新转向");
                reflection["spine_ids"] = json!(["s1"]);
                let all = [
                    daily,
                    reflection,
                    summary("past", "上次的公园散步", "weekly"),
                ];
                let kind = req
                    .parameters()
                    .iter()
                    .find(|(k, _)| *k == "type")
                    .map(|(_, v)| v.as_str());
                let items: Vec<Value> = match kind {
                    Some(t) => all
                        .into_iter()
                        .filter(|item| item["type"].as_str() == Some(t))
                        .collect(),
                    None => all.into_iter().collect(),
                };
                json!({"items":items,"has_more":false})
            }
            "GET spines" => json!({
                "revision": 1,
                "spines": [{
                    "id": "s1",
                    "title": "城市漫步观察",
                    "title_evidence": [],
                    "user_named": false,
                    "visibility": "visible",
                    "status": "active",
                    "predecessor_ids": [],
                    "successor_ids": [],
                    "assertions": [],
                    "created_at": WHEN
                }],
                "connections": [],
                "proposals": []
            }),
            _ => return Err(UploadError::Rejected),
        })
    }
}
fn start() -> (tempfile::TempDir, Headless, Arc<Fake>) {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config
        .context
        .with(nsh_app_murmur::LocalOnly)
        .with(nsh_app_murmur::TestAccount(fake.clone()));
    config.data_dir = Some(dir.path().to_owned());
    let zh = nsh_core::platform::Locale::parse("zh-CN").unwrap();
    config.environment.locale = zh;
    config.environment.locale_settings.languages = nsh_core::platform::Languages::one(zh);
    let mut app = Headless::start(config).unwrap();
    app.wait_for(sel::TIMELINE_EMPTY).unwrap();
    (dir, app, fake)
}

fn sync_from_settings(app: &mut Headless) -> Result<(), String> {
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    assert!(!has(app, sel::SETTINGS_RECONCILE_HISTORY));
    app.press(sel::SETTINGS_SYNC)?;
    app.press(sel::SETTINGS_CLOSE)
}
#[test]
fn threads_detail_refresh_and_preserve_draft() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().fail_topics = true;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "保存这段草稿")?;
    app.press(sel::COMPOSER_COLLAPSE)?;
    app.press(sel::SEARCH_OPEN)?;
    app.press(sel::SEARCH_BROWSE_TOPICS)?;
    app.wait_for(sel::LIBRARY_RETRY)?;
    app.press(sel::LIBRARY_RETRY)?;
    app.wait_for("# 城市漫步")?;
    app.press("text:# 城市漫步")?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for("#自然  #观察")?;
    app.wait_for_gone("text:正在读取…", std::time::Duration::from_secs(5))?;
    app.press(sel::TOPIC_REFRESH)?;
    app.wait_for("重新整理的路线")?;
    app.back()?;
    app.wait_for("# 城市漫步")?;
    app.wait_for("重新整理的路线")?;
    assert!(
        !fake
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c == "GET spines")
    );
    app.back()?;
    app.press(sel::SEARCH_CANCEL)?;
    app.wait_for("保存这段草稿")
}

#[test]
fn review_shows_one_feed_without_triggering_generation() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    app.set_viewport(nsh_core::geometry::Size::new(
        nsh_core::prelude::px(390.),
        nsh_core::prelude::px(1050.),
    ))?;
    app.press(sel::NAV_REVIEW)?;
    app.wait_for(sel::REVIEW_RHYTHM_CARD)?;
    app.wait_for("关于城市漫步的新转向")?;
    app.wait_for("本周在城市里散步")?;
    app.wait_for("城市漫步观察")?;
    app.wait_for("上次的公园散步")?;
    assert!(!app.shows("今天观察了白鹭"));
    assert!(!app.shows("往期回顾") && !app.shows("生成今日回顾") && !app.shows("刷新今日回顾"));
    assert!(
        !fake
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c.starts_with("POST summaries") || c.starts_with("GET summaries/"))
    );
    // Capture bar stays present across tabs
    assert!(has(&app, sel::CAPTURE_CAPSULE));
    for target in [sel::CAPTURE_OPEN, sel::CAPTURE_VOICE] {
        let info = app
            .screen()
            .layout(target)?
            .ok_or_else(|| format!("missing {target}"))?;
        assert!(!info.hidden && !info.clipped, "{target} hidden or clipped");
    }
    app.back()?;
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_LOGOUT)?;
    app.wait_for(sel::TIMELINE_EMPTY)?;
    assert!(!app.shows("今天观察了白鹭"));
    Ok(())
}

fn wait_for_record_actions(app: &mut Headless) -> Result<(), String> {
    app.wait_until(
        "record actions enabled",
        std::time::Duration::from_secs(5),
        |screen| screen.enabled(sel::DETAIL_MORE).unwrap_or(false),
    )
}

#[test]
fn record_metadata_participation_and_confirmed_deletion() -> Result<(), String> {
    let (dir, mut app, fake) = start();

    sync_from_settings(&mut app)?;
    app.wait_for("雨后散步")?;
    app.wait_for("自然")?;
    app.wait_for("观察")?;
    app.press("text:河边有一只白鹭")?;
    // Direct-edit mode on entry: wait for initial load to finish, then type and press 保存修改
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match app.type_text(sel::DETAIL_EDITOR, "，飞过两只") {
            Ok(()) => break,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(err) => return Err(err),
        }
    }
    let resume = Arc::new(tokio::sync::Notify::new());
    fake.0.lock().unwrap().pause_edit = Some(resume.clone());
    app.press(sel::DETAIL_SAVE)?;
    app.wait_for(sel::DETAIL_SAVED_BADGE)?;
    assert!(fake.0.lock().unwrap().edited_content.is_none());
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    let saved: String = db
        .query_row(
            "SELECT content FROM captures WHERE server_id='f'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved, "河边有一只白鹭，飞过两只");
    resume.notify_one();
    app.wait_for("更新后的散步")?;
    wait_for_record_actions(&mut app)?;
    // Open top-right ⋯ menu -> toggle spine participation
    app.press(sel::DETAIL_MORE)?;
    app.wait_for("不参与脉络梳理")?;
    app.press(sel::DETAIL_SPINE_PARTICIPATION)?;
    wait_for_record_actions(&mut app)?;
    app.press(sel::DETAIL_MORE)?;
    app.wait_for("重新参与脉络梳理")?;
    app.press(sel::DETAIL_SPINE_PARTICIPATION)?;
    wait_for_record_actions(&mut app)?;
    app.back()?;
    app.wait_for("更新后的散步")?;
    // Long-press timeline card -> Liquid Glass quick menu (编辑 / 删除记录)
    app.long_press("text:河边有一只白鹭，飞过两只")?;
    app.wait_for(sel::CARD_MENU_EDIT)?;
    // Tap 编辑 from the long-press quick menu -> opens direct-edit detail page
    app.press(sel::CARD_MENU_EDIT)?;
    app.wait_for(&when_local().format("%-m月%-d日 · %H:%M").to_string())?;
    wait_for_record_actions(&mut app)?;
    app.press(sel::DETAIL_MORE)?;
    fake.0.lock().unwrap().fail_delete = true;
    app.press(sel::DETAIL_DELETE)?;
    app.wait_for(sel::TIMELINE_EMPTY)?;
    // A background receipt need not change the already-empty timeline.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while db
        .query_row("SELECT count(*) FROM captures", [], |r| r.get::<_, i64>(0))
        .unwrap()
        != 0
    {
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "delete receipt not committed, requests: {:?}",
                fake.0.lock().unwrap().calls
            ));
        }
        app.next_change(std::time::Duration::from_millis(50))?;
    }
    assert!(fake.0.lock().unwrap().deleted);
    assert_eq!(
        fake.0
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| *call == "POST afterthoughts/f/move")
            .count(),
        2
    );
    assert!(!app.shows("更新后的散步"));
    Ok(())
}

#[test]
fn edit_conflict_keeps_both_versions_until_choice() -> Result<(), String> {
    for keep_local in [true, false] {
        let (_dir, mut app, fake) = start();
        sync_from_settings(&mut app)?;
        app.wait_for("雨后散步")?;
        app.press("text:河边有一只白鹭")?;
        wait_for_record_actions(&mut app)?;
        app.type_text(sel::DETAIL_EDITOR, "，飞过两只")?;
        {
            let mut remote = fake.0.lock().unwrap();
            remote.edits += 1;
            remote.edited_content = Some("另一台设备记下三只白鹭".to_string());
        }
        app.press(sel::DETAIL_SAVE)?;
        app.wait_for("另一台设备记下三只白鹭")?;
        assert_eq!(
            app.screen().input_text(sel::DETAIL_EDITOR)?,
            Some("河边有一只白鹭，飞过两只")
        );
        assert_eq!(fake.0.lock().unwrap().edits, 1);
        app.back()?;
        app.wait_for("待选择版本")?;
        assert!(!app.shows("更新后的散步"));
        app.press("text:河边有一只白鹭，飞过两只")?;
        app.wait_for("另一台设备记下三只白鹭")?;
        wait_for_record_actions(&mut app)?;
        let (choice, expected) = if keep_local {
            (sel::DETAIL_USE_LOCAL, "河边有一只白鹭，飞过两只")
        } else {
            (sel::DETAIL_USE_CLOUD, "另一台设备记下三只白鹭")
        };
        app.press(choice)?;
        app.wait_for_gone(sel::DETAIL_USE_CLOUD, std::time::Duration::from_secs(5))?;
        app.wait_for(sel::DETAIL_SAVED_BADGE)?;
        app.back()?;
        app.wait_for(expected)?;
        assert_eq!(
            fake.0.lock().unwrap().edited_content.as_deref(),
            Some(expected)
        );
    }
    Ok(())
}

#[test]
fn more_topics_append_and_stop_at_last_cursor() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().paginate = true;
    app.press(sel::SEARCH_OPEN)?;
    app.press(sel::FILTER_OPEN)?;
    app.press(sel::FILTER_TOPICS)?;
    app.wait_for("# 城市漫步")?;
    if has(&app, sel::LIBRARY_LOAD_MORE) {
        app.press(sel::LIBRARY_LOAD_MORE)?;
    }
    app.wait_for("# 公园观鸟")?;
    assert!(app.shows("# 城市漫步"));
    assert!(!has(&app, sel::LIBRARY_LOAD_MORE));
    assert_eq!(
        fake.0
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| *c == "GET threads")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn remote_deletion_can_be_accepted_or_saved_under_a_new_id() -> Result<(), String> {
    for recover in [true, false] {
        let (_dir, mut app, fake) = start();
        sync_from_settings(&mut app)?;
        app.wait_for("雨后散步")?;
        app.press("text:河边有一只白鹭")?;
        wait_for_record_actions(&mut app)?;
        app.type_text(sel::DETAIL_EDITOR, "，飞过两只")?;
        fake.0.lock().unwrap().deleted = true;
        app.press(sel::DETAIL_SAVE)?;
        app.wait_for(sel::DETAIL_SAVE_AS_NEW)?;
        app.back()?;
        app.wait_for("云端已删除")?;
        app.press("text:河边有一只白鹭，飞过两只")?;
        app.wait_for(sel::DETAIL_SAVE_AS_NEW)?;
        assert_eq!(
            app.screen().input_text(sel::DETAIL_EDITOR)?,
            Some("河边有一只白鹭，飞过两只")
        );
        if recover {
            app.type_text(sel::DETAIL_EDITOR, "。")?;
            app.press(sel::DETAIL_SAVE_AS_NEW)?;
            app.wait_for("已另存")?;
            assert_eq!(
                fake.0.lock().unwrap().recovered.as_deref(),
                Some("河边有一只白鹭，飞过两只。")
            );
        } else {
            app.press(sel::DETAIL_ACCEPT_DELETE)?;
            app.press(sel::DETAIL_DELETE_CONFIRM)?;
            app.wait_for(sel::TIMELINE_EMPTY)?;
            assert_eq!(fake.0.lock().unwrap().recovered, None);
        }
        let state = fake.0.lock().unwrap();
        assert_eq!(
            state
                .calls
                .iter()
                .filter(|s| *s == "GET fragments/f")
                .count(),
            1
        );
        assert_eq!(
            state
                .calls
                .iter()
                .filter(|s| *s == "PATCH fragments/f")
                .count(),
            1
        );
        assert!(!state.calls.iter().any(|s| s == "POST afterthoughts/f/move"));
    }
    Ok(())
}

#[test]
fn outdated_quick_delete_preserves_the_cloud_edit() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("雨后散步")?;
    app.long_press("text:河边有一只白鹭")?;
    {
        let mut state = fake.0.lock().unwrap();
        state.edits += 1;
        state.edited_content = Some("另一台设备的新记录".to_owned());
    }
    app.press(sel::CARD_MENU_DELETE)?;
    app.wait_for("待选择版本")?;
    app.press("text:河边有一只白鹭")?;
    app.wait_for("另一台设备的新记录")?;
    wait_for_record_actions(&mut app)?;
    app.press(sel::DETAIL_USE_CLOUD)?;
    app.wait_for(sel::DETAIL_SAVED_BADGE)?;
    assert!(!fake.0.lock().unwrap().deleted);
    Ok(())
}

#[test]
fn failed_delete_offers_cancel_and_retry_from_the_timeline() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("雨后散步")?;
    for cancel in [true, false] {
        fake.0.lock().unwrap().reject_delete = true;
        app.long_press("text:河边有一只白鹭")?;
        app.press(sel::CARD_MENU_DELETE)?;
        app.wait_for("删除失败")?;
        app.press("text:河边有一只白鹭")?;
        app.wait_for(sel::DETAIL_CANCEL_DELETE)?;
        if cancel {
            app.press(sel::DETAIL_CANCEL_DELETE)?;
            app.wait_for("雨后散步")?;
            app.back()?;
            app.wait_for("雨后散步")?;
            assert!(!fake.0.lock().unwrap().deleted);
        } else {
            app.press(sel::DETAIL_RETRY_DELETE)?;
            app.wait_for(sel::TIMELINE_EMPTY)?;
        }
    }
    app.wait_until(
        "confirmed deletion",
        std::time::Duration::from_secs(3),
        |_| fake.0.lock().unwrap().deleted,
    )?;
    assert_eq!(
        fake.0
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|s| *s == "POST afterthoughts/f/move")
            .count(),
        3
    );
    Ok(())
}

#[test]
fn failed_edit_retries_saved_text_from_detail() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("雨后散步")?;
    app.press("text:河边有一只白鹭")?;
    wait_for_record_actions(&mut app)?;
    fake.0.lock().unwrap().reject_edit = true;
    app.type_text(sel::DETAIL_EDITOR, "，又来一只")?;
    app.press(sel::DETAIL_SAVE)?;
    app.wait_for(sel::DETAIL_RETRY_SYNC)?;
    app.press(sel::DETAIL_RETRY_SYNC)?;
    app.wait_for("更新后的散步")?;
    assert_eq!(
        fake.0.lock().unwrap().edited_content.as_deref(),
        Some("河边有一只白鹭，又来一只")
    );
    Ok(())
}

#[test]
fn failed_create_retries_from_the_timeline() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().reject_create = true;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "公园门口的树")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("上传失败")?;
    app.press("text:公园门口的树")?;
    app.wait_for(sel::DETAIL_RETRY_SYNC)?;
    app.press(sel::DETAIL_RETRY_SYNC)?;
    app.wait_for("已另存")?;
    assert_eq!(
        fake.0.lock().unwrap().recovered.as_deref(),
        Some("公园门口的树")
    );
    Ok(())
}

#[test]
fn failed_first_page_can_retry_and_search_by_tag_or_title() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().fail_page = true;
    sync_from_settings(&mut app)?;
    app.wait_for(sel::SEARCH_RETRY)?;
    assert!(!has(&app, sel::TIMELINE_EMPTY));
    app.press(sel::SEARCH_RETRY)?;
    app.wait_for("河边有一只白鹭")?;
    app.press(sel::SEARCH_OPEN)?;
    for query in ["#自然", "雨后", "观察"] {
        app.type_text(sel::SEARCH_INPUT, query)?;
        app.wait_for("河边有一只白鹭")?;
        app.press(sel::SEARCH_CLEAR)?;
    }
    app.type_text(sel::SEARCH_INPUT, "火车")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    app.press(sel::SEARCH_VIEW_ALL)?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for(sel::CAPTURE_OPEN)?;
    Ok(())
}

#[test]
fn review_opens_todays_original_record() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().reject_create = true;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "今日的想法")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("上传失败")?;
    app.press(sel::NAV_REVIEW)?;
    app.wait_for(sel::REVIEW_RHYTHM_CARD)?;
    app.press(&sel_rhythm_day_btn(20))?;
    app.press(sel::REVIEW_OPEN_DAY)?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("今日的想法")
    );
    Ok(())
}

#[test]
fn partial_search_can_find_older_matches_without_clearing_query() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().reject_create = true;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "另一只白鹭")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("上传失败")?;
    app.press(sel::SEARCH_OPEN)?;
    fake.0.lock().unwrap().fail_page = true;
    app.type_text(sel::SEARCH_INPUT, "白鹭")?;
    app.wait_for("另一只白鹭")?;
    app.wait_for(sel::SEARCH_ALL_HISTORY)?;
    app.press(sel::SEARCH_ALL_HISTORY)?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for("另一只白鹭")?;
    assert_eq!(app.screen().input_text(sel::SEARCH_INPUT)?, Some("白鹭"));
    assert!(!has(&app, sel::SEARCH_ALL_HISTORY));
    Ok(())
}

#[test]
fn review_preserves_partial_history_warning_without_activity_labels() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    let gate = Arc::new(tokio::sync::Notify::new());
    fake.0.lock().unwrap().pause_page = Some(gate.clone());
    app.press(sel::NAV_REVIEW)?;
    app.wait_for(sel::REVIEW_SYNC_OLDER)?;
    assert!(!app.shows("静默日"));
    app.press(sel::REVIEW_SYNC_OLDER)?;
    app.wait_for("正在同步，暂时只统计本机记录")?;
    assert!(!app.shows("静默日"));
    gate.notify_one();
    app.wait_for_gone(
        "text:正在同步，暂时只统计本机记录",
        std::time::Duration::from_secs(5),
    )?;
    assert!(!app.shows("静默日"));
    assert!(!has(&app, sel::REVIEW_SYNC_OLDER));
    Ok(())
}

#[test]
fn local_recovery_does_not_wait_for_the_unreachable_server() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("雨后散步")?;
    let gate = Arc::new(tokio::sync::Notify::new());
    fake.0.lock().unwrap().pause_move = Some(gate.clone());
    app.long_press("text:河边有一只白鹭")?;
    app.press(sel::CARD_MENU_DELETE)?;
    app.wait_for(sel::TOAST)?;
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::USER_MENU)?;
    app.press(sel::NAV_AFTERTHOUGHTS)?;
    app.wait_for("河边有一只白鹭")?;
    app.press(sel::AFTERTHOUGHTS_RESTORE)?;
    app.wait_for_gone("text:河边有一只白鹭", std::time::Duration::from_secs(3))?;
    app.back()?;
    app.wait_for("河边有一只白鹭")?;
    gate.notify_one();
    app.wait_for("雨后散步")?;
    assert!(!fake.0.lock().unwrap().deleted);
    Ok(())
}

#[test]
fn export_requires_complete_cloud_history_and_can_retry() -> Result<(), String> {
    let (dir, mut app, fake) = start();
    fake.0.lock().unwrap().fail_page = true;
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.wait_for(sel::SETTINGS_ADVANCED_DATA)?;
    app.press(sel::SETTINGS_ADVANCED_DATA)?;
    app.wait_for(sel::SETTINGS_RECONCILE_HISTORY)?;
    app.press(sel::SETTINGS_ADVANCED_DATA)?;
    assert!(!has(&app, sel::SETTINGS_RECONCILE_HISTORY));
    let file = dir.path().join("cloud.zip");
    app.on_pick_save_path(Some(file.clone()))?;
    app.press(sel::PRIVACY_EXPORT)?;
    app.wait_for("历史同步未完成，未导出。请联网后重试")?;
    assert!(!file.exists());
    app.on_pick_save_path(Some(file.clone()))?;
    app.press(sel::PRIVACY_EXPORT)?;
    app.wait_for("已导出 1 条记录")?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let records: Value = serde_json::from_reader(archive.by_name("records.json").unwrap()).unwrap();
    assert_eq!(records["records"][0]["text"], "河边有一只白鹭");
    assert_eq!(records["records"][0]["remote"]["id"], "f");
    Ok(())
}

#[test]
fn waveform_drag_selects_a_day_and_clamps_at_both_edges() -> Result<(), String> {
    use nsh_core::{
        geometry::{Point, Size},
        prelude::px,
    };
    let (_dir, mut app, _fake) = start();
    app.set_viewport(Size::new(px(390.), px(844.)))?;
    app.press(sel::NAV_REVIEW)?;
    app.wait_for(sel::REVIEW_RHYTHM_CARD)?;
    let mid_day = sel_rhythm_day(10);
    let width = app.screen().layout(&mid_day)?.unwrap().bounds.size.width.0;
    for (dx, ago) in [(-3. * width, 13), (-220., 20), (220., 0)] {
        app.drag(
            &mid_day,
            Point {
                x: px(dx),
                y: px(0.),
            },
            Default::default(),
        )?;
        let date = chrono::Local::now().date_naive() - chrono::Duration::days(ago);
        app.wait_for(&date.format("%-m月%-d日").to_string())?;
        assert!(!app.shows("0 条") && !app.shows("本机还没有这一天的记录"));
    }
    Ok(())
}

#[test]
fn weekly_cards_open_period_records_without_generation() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("河边有一只白鹭")?;
    app.press(sel::NAV_REVIEW)?;
    app.wait_for("本周在城市里散步")?;
    let selector = format!("{} >> nth=0", sel::REVIEW_PERIOD_TOGGLE);
    app.press(&selector)?;
    app.wait_for(sel::REVIEW_OPEN_PERIOD)?;
    app.press(sel::REVIEW_OPEN_PERIOD)?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("河边有一只白鹭")
    );
    app.back()?;
    app.wait_for("本周在城市里散步")?;
    app.press(&selector)?;
    app.press(&format!("{} >> nth=1", sel::REVIEW_PERIOD_TOGGLE))?;
    app.wait_for("本机还没有这段时间的记录")?;
    assert!(app.screen().layout(sel::REVIEW_OPEN_PERIOD)?.is_none());
    assert!(
        !fake
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c.starts_with("POST summaries"))
    );
    Ok(())
}
