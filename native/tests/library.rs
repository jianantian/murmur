//! Account-scoped UI flows with real SQLite and a deterministic remote.
use murmur_core::{AccountId, Fragment, Page, PageItem, Remote, UploadError, library};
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
        "past" => {
            let previous = day - chrono::Duration::days(1);
            (previous, previous)
        }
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
                json!({"items":[daily,summary("week","本周在城市里散步","weekly"),summary("past","上次的公园散步","daily")],"has_more":false})
            }
            "GET spines" => json!({"revision":1,"spines":[],"connections":[],"proposals":[]}),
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
    let mut app = Headless::start(config).unwrap();
    app.wait_for("写下第一个念头").unwrap();
    (dir, app, fake)
}

fn sync_from_settings(app: &mut Headless) -> Result<(), String> {
    app.press("label:菜单")?;
    app.press("label:用户菜单")?;
    app.press("label:设置")?;
    assert!(!app.shows("label:完整核对历史记录"));
    app.press("label:立即同步")?;
    app.press("label:完成")
}
#[test]
fn threads_detail_refresh_and_preserve_draft() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().fail_topics = true;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "保存这段草稿")?;
    app.press("label:收起输入")?;
    app.press("label:搜索")?;
    app.press("label:浏览话题")?;
    app.wait_for("暂时无法连接，请稍后重试。")?;
    app.press("label:重试")?;
    app.wait_for("# 城市漫步")?;
    app.press("text:# 城市漫步")?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for("#自然  #观察")?;
    app.wait_for_gone("text:正在读取…", std::time::Duration::from_secs(5))?;
    app.press("label:刷新话题")?;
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
    app.press("label:取消搜索")?;
    app.wait_for("保存这段草稿")
}

#[test]
fn review_shows_one_feed_without_triggering_generation() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    app.set_viewport(nsh_core::geometry::Size::new(
        nsh_core::prelude::px(390.),
        nsh_core::prelude::px(1050.),
    ))?;
    app.press("label:菜单")?;
    app.press("label:回顾")?;
    app.wait_for("近三周思绪声纹")?;
    app.wait_for("今天观察了白鹭")?;
    app.wait_for("本周在城市里散步")?;
    app.wait_for("上次的公园散步")?;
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
    app.back()?;
    app.press("label:菜单")?;
    app.press("label:用户菜单")?;
    app.press("label:退出登录")?;
    app.wait_for("写下第一个念头")?;
    assert!(!app.shows("今天观察了白鹭"));
    Ok(())
}

fn wait_for_record_actions(app: &mut Headless) -> Result<(), String> {
    app.wait_until(
        "record actions enabled",
        std::time::Duration::from_secs(5),
        |screen| screen.enabled("label:更多操作").unwrap_or(false),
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
        match app.type_text("label:编辑记录内容", "，飞过两只") {
            Ok(()) => break,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(err) => return Err(err),
        }
    }
    let resume = Arc::new(tokio::sync::Notify::new());
    fake.0.lock().unwrap().pause_edit = Some(resume.clone());
    app.press("label:保存修改")?;
    app.wait_for("已存本机")?;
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
    app.press("label:更多操作")?;
    app.wait_for("不参与脉络梳理")?;
    app.press("label:脉络参与设置")?;
    wait_for_record_actions(&mut app)?;
    app.press("label:更多操作")?;
    app.wait_for("重新参与脉络梳理")?;
    app.press("label:脉络参与设置")?;
    wait_for_record_actions(&mut app)?;
    app.back()?;
    app.wait_for("更新后的散步")?;
    // Long-press timeline card -> Liquid Glass quick menu (编辑 / 删除记录)
    app.long_press("text:河边有一只白鹭，飞过两只")?;
    app.wait_for("编辑")?;
    // Tap 编辑 from the long-press quick menu -> opens direct-edit detail page
    app.press("label:编辑")?;
    app.wait_for(&when_local().format("%-m月%-d日 · %H:%M").to_string())?;
    wait_for_record_actions(&mut app)?;
    app.press("label:更多操作")?;
    fake.0.lock().unwrap().fail_delete = true;
    app.press("label:删除记录")?;
    app.wait_for("写下第一个念头")?;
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
        app.type_text("label:编辑记录内容", "，飞过两只")?;
        {
            let mut remote = fake.0.lock().unwrap();
            remote.edits += 1;
            remote.edited_content = Some("另一台设备记下三只白鹭".to_string());
        }
        app.press("label:保存修改")?;
        app.wait_for("另一台设备记下三只白鹭")?;
        assert_eq!(
            app.screen().input_text("label:编辑记录内容")?,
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
            ("使用本机版本", "河边有一只白鹭，飞过两只")
        } else {
            ("使用云端版本", "另一台设备记下三只白鹭")
        };
        app.press(&format!("label:{choice}"))?;
        app.wait_for_gone("label:使用云端版本", std::time::Duration::from_secs(5))?;
        app.wait_for("已保存")?;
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
    app.press("label:搜索")?;
    app.press("label:筛选记录")?;
    app.press("label:话题")?;
    app.wait_for("# 城市漫步")?;
    if app.shows("加载更多") {
        app.press("label:加载更多")?;
    }
    app.wait_for("# 公园观鸟")?;
    assert!(app.shows("# 城市漫步"));
    assert!(!app.shows("加载更多"));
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
        app.type_text("label:编辑记录内容", "，飞过两只")?;
        fake.0.lock().unwrap().deleted = true;
        app.press("label:保存修改")?;
        app.wait_for("云端记录已删除")?;
        app.back()?;
        app.wait_for("云端已删除")?;
        app.press("text:河边有一只白鹭，飞过两只")?;
        app.wait_for("云端记录已删除")?;
        assert_eq!(
            app.screen().input_text("label:编辑记录内容")?,
            Some("河边有一只白鹭，飞过两只")
        );
        if recover {
            app.type_text("label:编辑记录内容", "。")?;
            app.press("label:另存为新记录")?;
            app.wait_for("已另存")?;
            assert_eq!(
                fake.0.lock().unwrap().recovered.as_deref(),
                Some("河边有一只白鹭，飞过两只。")
            );
        } else {
            app.press("label:接受删除")?;
            app.press("label:确定删除")?;
            app.wait_for("写下第一个念头")?;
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
    app.press("label:删除记录")?;
    app.wait_for("待选择版本")?;
    app.press("text:河边有一只白鹭")?;
    app.wait_for("另一台设备的新记录")?;
    wait_for_record_actions(&mut app)?;
    app.press("label:使用云端版本")?;
    app.wait_for("已保存")?;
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
        app.press("label:删除记录")?;
        app.wait_for("删除失败")?;
        app.press("text:河边有一只白鹭")?;
        app.wait_for("取消删除")?;
        if cancel {
            app.press("label:取消删除")?;
            app.wait_for("雨后散步")?;
            app.back()?;
            app.wait_for("雨后散步")?;
            assert!(!fake.0.lock().unwrap().deleted);
        } else {
            app.press("label:重试删除")?;
            app.wait_for("写下第一个念头")?;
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
    app.type_text("label:编辑记录内容", "，又来一只")?;
    app.press("label:保存修改")?;
    app.wait_for("重试同步")?;
    app.press("label:重试同步")?;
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
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "公园门口的树")?;
    app.press("label:保存记录")?;
    app.wait_for("上传失败")?;
    app.press("text:公园门口的树")?;
    app.wait_for("重试同步")?;
    app.press("label:重试同步")?;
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
    app.wait_for("未能读取云端记录")?;
    assert!(!app.shows("写下第一个念头"));
    app.press("label:重新加载")?;
    app.wait_for("河边有一只白鹭")?;
    app.press("label:搜索")?;
    for query in ["#自然", "雨后", "观察"] {
        app.type_text("label:搜索念头", query)?;
        app.wait_for("河边有一只白鹭")?;
        app.press("label:清空搜索")?;
    }
    app.type_text("label:搜索念头", "火车")?;
    app.wait_for("没有找到匹配的念头")?;
    app.press("label:查看全部记录")?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for("label:写一条记录")?;
    Ok(())
}

#[test]
fn review_opens_todays_original_record() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().reject_create = true;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "今日的想法")?;
    app.press("label:保存记录")?;
    app.wait_for("上传失败")?;
    app.press("label:菜单")?;
    app.press("label:回顾")?;
    app.wait_for("近三周思绪声纹")?;
    app.press(&format!(
        "label:查看{}，1 条记录",
        chrono::Local::now().format("%Y年%-m月%-d日")
    ))?;
    app.press("label:打开当日记录")?;
    app.wait_for("label:编辑记录内容")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some("今日的想法")
    );
    Ok(())
}

#[test]
fn partial_search_can_find_older_matches_without_clearing_query() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    fake.0.lock().unwrap().reject_create = true;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "另一只白鹭")?;
    app.press("label:保存记录")?;
    app.wait_for("上传失败")?;
    app.press("label:搜索")?;
    fake.0.lock().unwrap().fail_page = true;
    app.type_text("label:搜索念头", "白鹭")?;
    app.wait_for("另一只白鹭")?;
    app.wait_for("同步失败，仅显示本机结果")?;
    app.press("label:搜索全部历史记录")?;
    app.wait_for("河边有一只白鹭")?;
    app.wait_for("另一只白鹭")?;
    assert_eq!(app.screen().input_text("label:搜索念头")?, Some("白鹭"));
    assert!(!app.shows("搜索全部历史记录"));
    Ok(())
}

#[test]
fn review_preserves_partial_history_warning_without_activity_labels() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    let gate = Arc::new(tokio::sync::Notify::new());
    fake.0.lock().unwrap().pause_page = Some(gate.clone());
    app.press("label:菜单")?;
    app.press("label:回顾")?;
    app.wait_for("历史尚未同步完整，仅统计本机记录")?;
    assert!(!app.shows("静默日"));
    app.press("label:同步更早记录")?;
    app.wait_for("正在同步，暂时只统计本机记录")?;
    assert!(!app.shows("静默日"));
    gate.notify_one();
    app.wait_for_gone(
        "text:正在同步，暂时只统计本机记录",
        std::time::Duration::from_secs(5),
    )?;
    assert!(!app.shows("静默日"));
    assert!(!app.shows("历史尚未同步完整，仅统计本机记录"));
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
    app.press("label:删除记录")?;
    app.wait_for("已移入余念")?;
    app.wait_for("写下第一个念头")?;
    app.press("label:菜单")?;
    app.press("label:余念")?;
    app.wait_for("河边有一只白鹭")?;
    app.press("label:恢复")?;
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
    app.press("label:菜单")?;
    app.press("label:用户菜单")?;
    app.press("label:设置")?;
    app.wait_for("数据与隐私")?;
    app.press("label:高级数据管理")?;
    app.wait_for("完整核对历史记录")?;
    app.press("label:高级数据管理")?;
    assert!(!app.shows("完整核对历史记录"));
    let file = dir.path().join("cloud.zip");
    app.on_pick_save_path(Some(file.clone()))?;
    app.press("label:导出记录")?;
    app.wait_for("历史同步未完成，未导出。请联网后重试")?;
    assert!(!file.exists());
    app.on_pick_save_path(Some(file.clone()))?;
    app.press("label:导出记录")?;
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
    app.press("label:菜单")?;
    app.press("label:回顾")?;
    app.wait_for("近三周思绪声纹")?;
    let width = app
        .screen()
        .layout("id:rhythm-10")?
        .unwrap()
        .bounds
        .size
        .width
        .0;
    for (dx, ago) in [(-3. * width, 13), (-220., 20), (220., 0)] {
        app.drag(
            "id:rhythm-10",
            Point {
                x: px(dx),
                y: px(0.),
            },
            Default::default(),
        )?;
        let date = chrono::Local::now().date_naive() - chrono::Duration::days(ago);
        app.wait_for(&format!("{} · 0 条", date.format("%-m月%-d日")))?;
        app.wait_for("本机还没有这一天的记录")?;
    }
    Ok(())
}

#[test]
fn daily_and_weekly_cards_open_period_records_without_generation() -> Result<(), String> {
    let (_dir, mut app, fake) = start();
    sync_from_settings(&mut app)?;
    app.wait_for("河边有一只白鹭")?;
    app.press("label:菜单")?;
    app.press("label:回顾")?;
    app.wait_for("本周在城市里散步")?;
    for index in [0, 1] {
        let selector = format!("label:查看同期记录 >> nth={index}");
        app.press(&selector)?;
        app.wait_for("label:打开同期记录")?;
        app.press("label:打开同期记录")?;
        app.wait_for("label:编辑记录内容")?;
        assert_eq!(
            app.screen().input_text("label:编辑记录内容")?,
            Some("河边有一只白鹭")
        );
        app.back()?;
        app.wait_for("本周在城市里散步")?;
        app.press(&selector)?;
    }
    app.press("label:查看同期记录 >> nth=2")?;
    app.wait_for("本机还没有这段时间的记录")?;
    assert!(app.screen().layout("label:打开同期记录")?.is_none());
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
