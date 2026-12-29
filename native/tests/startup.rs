use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use std::path::Path;

fn start(dir: &Path) -> Headless {
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config.context.with(nsh_app_murmur::LocalOnly);
    config.data_dir = Some(dir.to_owned());
    Headless::start(config).unwrap()
}

#[test]
fn save_search_and_reopen_guest_timeline() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    assert!(app.shows("念念"));
    assert!(app.shows("记一句…"));
    assert!(dir.path().join("murmur.sqlite3").is_file());

    // Open floating composer capsule, verify blank submit does nothing
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "   ")?;
    app.press_key("mod+enter")?;
    assert!(app.shows("写下第一个念头"));

    // Save first thought via send orb
    app.type_text("label:记录内容", "午后去散步🌿")?;
    app.press("label:保存记录")?;
    app.wait_for("午后去散步🌿")?;
    app.wait_for("记一句…")?;

    // Save second thought via mod+enter
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "记得带书")?;
    app.press_key("mod+enter")?;
    // The text is also visible in the editor while the transaction is pending.
    app.wait_for("记一句…")?;
    app.wait_for("记得带书")?;

    // Live search filters cards cleanly and cancel restores all
    app.press("label:搜索")?;
    app.type_text("label:搜索念头", "散步")?;
    assert!(app.shows("午后去散步🌿"));
    assert!(!app.shows("记得带书"));
    app.press("label:清空搜索")?;
    app.type_text("label:搜索念头", "不存在")?;
    app.wait_for("没有找到匹配的念头")?;
    app.press("label:查看全部记录")?;
    app.wait_for("label:写一条记录")?;
    app.wait_for("记得带书")?;

    drop(app);
    let mut reopened = start(dir.path());
    reopened.wait_for("午后去散步🌿")?;
    reopened.wait_for("记得带书")?;
    Ok(())
}

#[test]
fn unavailable_storage_does_not_report_success() -> Result<(), String> {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut app = start(file.path());
    app.wait_for("本机记录不可用")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "待保存")?;
    app.press_key("mod+enter")?;
    assert_eq!(app.screen().input_text("label:记录内容")?, Some("待保存"));
    Ok(())
}

#[test]
fn failed_commit_keeps_multiline_draft_for_retry() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON captures BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
    let draft = "第一行\n第二行";
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", draft)?;
    app.press("label:保存记录")?;
    app.wait_for("未能保存，请重试")?;
    assert_eq!(app.screen().input_text("label:记录内容")?, Some(draft));
    assert!(app.shows("写下第一个念头"));
    db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    app.wait_for(draft)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM captures", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    Ok(())
}

#[test]
fn login_in_settings_sheet_discloses_guest_binding_and_preserves_draft() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "本机记录")?;
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    app.wait_for("本机记录")?;

    // Leave an unsaved draft and collapse composer — capsule previews the draft
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "未提交的草稿")?;
    app.press("label:收起输入")?;
    app.wait_for("未提交的草稿")?;

    // Open slide-out drawer -> user avatar popover -> Settings modal sheet
    app.press("label:菜单")?;
    app.press("label:用户菜单")?;
    app.press("label:设置")?;
    app.wait_for("登录后，这 1 条本机记录将绑定并上传到你的账号。")?;
    assert!(app.shows("登录云端账号"));
    app.press("label:登录云端账号")?;
    app.wait_for("请检查 Emblem 和 Murmur 的服务配置。")?;
    app.press("label:完成")?;

    // Draft and record are both preserved
    app.wait_for("未提交的草稿")?;
    assert!(app.shows("本机记录"));
    Ok(())
}

#[test]
fn manifest_routes_online_and_development_callbacks() {
    use murmur_core::auth::{DEVELOPMENT_CALLBACK, ONLINE_CALLBACK};
    let json = include_str!("../nsh.json");
    let manifest: nsh_core::JsonValue = json.parse().unwrap();
    let (links, ignored) = nsh_core::url_scheme::AppLinks::from_json_lenient(&manifest);
    assert!(ignored.is_empty());
    assert!(
        links
            .check(&format!("{ONLINE_CALLBACK}?code=test&state=test"))
            .is_ok()
    );
    assert!(
        links
            .check(&format!("{DEVELOPMENT_CALLBACK}?code=test&state=test"))
            .is_ok()
    );
    assert!(links.check("murmur://oauth/callback?code=test").is_err());
}

#[test]
fn design_spec_user_journeys_layout_in_light_and_dark() -> Result<(), String> {
    use nsh_core::{geometry::Size, platform::ColorScheme, prelude::px};

    for (w, h, scheme) in [
        (375.0_f32, 812.0_f32, ColorScheme::Light),
        (375.0_f32, 812.0_f32, ColorScheme::Dark),
        (960.0_f32, 640.0_f32, ColorScheme::Dark),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = start(dir.path());
        app.set_viewport(Size::new(px(w), px(h)))?;
        app.set_environment("appearance", |env| {
            env.color_scheme = scheme;
            env.reduce_motion = scheme == ColorScheme::Dark;
        })?;
        app.wait_for("写下第一个念头")?;

        // Home chrome: 44pt touch targets, unclipped, drawer hidden by default
        for sel in ["label:菜单", "label:搜索", "label:写一条记录", "label:语音"] {
            let info = app
                .screen()
                .layout(sel)?
                .ok_or_else(|| format!("missing {sel}"))?;
            assert!(!info.clipped && !info.hidden, "{sel} clipped or hidden");
            assert!(
                info.bounds.size.height >= px(44.0),
                "{sel} height < 44pt: {:?}",
                info.bounds.size.height
            );
        }
        // Open slide-push drawer -> verify nav & footer controls
        app.press("label:菜单")?;
        app.wait_for("Murmur")?;
        assert!(!app.shows("label:话题") && !app.shows("label:立即同步"));
        for sel in [
            "label:念念",
            "label:脉络",
            "label:余念",
            "label:回顾",
            "label:用户菜单",
        ] {
            let info = app
                .screen()
                .layout(sel)?
                .ok_or_else(|| format!("missing {sel}"))?;
            assert!(!info.clipped && !info.hidden, "{sel} clipped or hidden");
            assert!(
                info.bounds.size.height >= px(44.0),
                "{sel} height < 44pt: {:?}",
                info.bounds.size.height
            );
        }

        // Open user avatar popover -> Settings modal sheet -> close via 完成
        app.press("label:用户菜单")?;
        app.wait_for("设置")?;
        app.press("label:设置")?;
        app.wait_for("登录云端账号")?;
        if w < 760. {
            for label in [
                "label:完成",
                "label:实时语音转写",
                "label:自动",
                "label:浅色",
                "label:深色",
            ] {
                let bounds = app
                    .screen()
                    .layout(label)?
                    .ok_or_else(|| format!("missing {label}"))?
                    .bounds;
                assert!(
                    bounds.size.height >= px(44.) && bounds.size.width >= px(44.),
                    "{label}: {bounds:?}"
                );
            }
        }
        app.press("label:完成")?;
        app.wait_for("写下第一个念头")?;
    }
    Ok(())
}

#[test]
fn long_press_on_idle_bar_opens_voice_login_instead_of_typing() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.wait_for("长按说话")?;
    app.long_press("text:记一句…")?;
    app.wait_for("登录后可录音并上传转写。")?;
    drop(app);
    let mut app = start(dir.path());
    app.wait_for("记一句…")?;
    assert!(app.shows("长按说话"));
    assert!(!app.shows("label:记录内容"));
    Ok(())
}

#[test]
fn undo_trash_and_permanent_delete_are_distinct() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "记得买花")?;
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    app.long_press("text:记得买花")?;
    app.press("label:复制正文")?;
    assert_eq!(app.screen().clipboard(), Some("记得买花"));
    for undo in [true, false] {
        app.wait_for("记得买花")?;
        app.long_press("text:记得买花")?;
        app.press("label:删除记录")?;
        assert!(!app.shows("确定删除"));
        app.wait_for("已移入余念")?;
        app.wait_for("写下第一个念头")?;
        if undo {
            app.press("label:撤销")?;
        }
    }
    app.press("label:菜单")?;
    app.press("label:余念")?;
    app.wait_for("记得买花")?;
    app.press("label:永久删除")?;
    app.press("label:取消")?;
    app.wait_for("恢复")?;
    app.press("label:永久删除")?;
    app.press("label:确认永久删除")?;
    app.wait_for("这里没有遗落的念头")?;
    Ok(())
}

#[test]
fn quick_delete_protects_an_unsubmitted_edit() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "带伞")?;
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    app.press("text:带伞")?;
    app.wait_for("label:编辑记录内容")?;
    app.type_text("label:编辑记录内容", "和水")?;
    app.back()?;
    app.wait_for("记一句…")?;
    app.long_press("text:带伞")?;
    app.press("label:删除记录")?;
    assert!(!app.shows("确定删除"));
    app.wait_for("还有未保存的修改，请先保存或还原正文")?;
    app.press("text:带伞")?;
    app.wait_for("label:编辑记录内容")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some("带伞和水")
    );
    app.press("label:更多操作")?;
    app.press("label:还原正文")?;
    app.press("label:取消还原")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some("带伞和水")
    );
    app.press("label:还原正文")?;
    app.press("label:确认还原")?;
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    app.wait_until(
        "discard persisted",
        std::time::Duration::from_secs(4),
        |screen| {
            screen.input_text("label:编辑记录内容") == Ok(Some("带伞"))
                && db
                    .query_row("SELECT count(*) FROM editor_drafts", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap()
                    == 0
        },
    )?;
    drop(app);
    let mut app = start(dir.path());
    app.wait_for("带伞")?;
    app.press("text:带伞")?;
    app.wait_for("label:编辑记录内容")?;
    assert_eq!(app.screen().input_text("label:编辑记录内容")?, Some("带伞"));
    Ok(())
}

#[test]
fn continuous_capture_keeps_composer_until_disabled() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    assert!(
        !app.shows("刚闪过的念头") && !app.shows("想留下的一句话") && !app.shows("还没想透的问题")
    );
    app.press("label:菜单")?;
    app.press("label:用户菜单")?;
    app.press("label:设置")?;
    app.press("label:连续记录")?;
    app.press("label:完成")?;
    drop(app);
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.wait_for("连续中")?;
    for note in ["带伞", "带书"] {
        app.type_text("label:记录内容", note)?;
        app.press("label:保存记录")?;
        app.wait_until(
            "ready for another note",
            std::time::Duration::from_secs(5),
            |s| s.input_text("label:记录内容") == Ok(Some("")),
        )?;
    }
    app.press("label:连续记录")?;
    app.type_text("label:记录内容", "带水")?;
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    for note in ["带伞", "带书", "带水"] {
        app.wait_for(note)?;
    }
    app.press("label:搜索")?;
    app.type_text("label:搜索念头", "带伞")?;
    app.press("text:带伞")?;
    app.wait_for("label:编辑记录内容")?;
    app.press("label:更多操作")?;
    app.press("label:回到时间线")?;
    app.wait_for("带水")?;
    app.wait_for("带伞")?;
    assert!(!app.shows("label:搜索念头"));
    Ok(())
}

fn seed_timeline() -> Result<tempfile::TempDir, String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "第一条")?;
    app.press("label:保存记录")?;
    app.wait_for("记一句…")?;
    drop(app);
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    for i in 1..=80 {
        db.execute(
            "INSERT INTO captures(local_id, owner, content, created_ms, input_type, delivery)
            SELECT ?1,owner,?2,created_ms-?3,?4,delivery FROM captures WHERE content='第一条'",
            rusqlite::params![
                uuid::Uuid::new_v4().to_string(),
                format!("片段{i}"),
                i * 1000,
                if i == 40 { "voice" } else { "text" }
            ],
        )
        .unwrap();
    }
    Ok(dir)
}

#[test]
fn search_returns_to_the_same_part_of_the_timeline() -> Result<(), String> {
    use nsh_core::{geometry::Size, prelude::px};
    let dir = seed_timeline()?;
    let mut app = start(dir.path());
    app.set_viewport(Size::new(px(390.), px(844.)))?;
    app.wait_for("第一条")?;
    app.scroll("id:timeline-list", px(1800.))?;
    let middle=(1..=80).map(|i| format!("片段{i}")).find(|s|{
        matches!(app.screen().layout(&format!("text:{s}")), Ok(Some(v)) if (200.0..470.).contains(&v.bounds.origin.y.0))
    }).expect("a visible note in the middle of the scrolled list");
    app.press("label:搜索")?;
    app.type_text("label:搜索念头", "片段40")?;
    app.wait_for("片段40")?;
    app.type_text("label:搜索念头", "无匹配内容")?;
    app.wait_for("没有找到匹配的念头")?;
    app.press("label:取消搜索")?;
    app.wait_until("original reading position",std::time::Duration::from_secs(3),|s|{
        matches!(s.layout(&format!("text:{middle}")),Ok(Some(v)) if !v.hidden && !v.clipped && (60.0..740.).contains(&v.bounds.origin.y.0))
    })
}

#[test]
fn locate_filtered_voice_in_a_long_timeline() -> Result<(), String> {
    let dir = seed_timeline()?;
    let mut app = start(dir.path());
    app.wait_for("第一条")?;
    app.press("label:搜索")?;
    app.press("label:筛选记录")?;
    assert!(app.screen().selected("label:筛选全部")?);
    app.press("label:筛选语音")?;
    assert!(app.screen().selected("label:筛选语音")?);
    assert!(!app.screen().selected("label:筛选全部")?);
    app.press("label:应用筛选")?;
    app.wait_for("片段40")?;
    assert!(!app.shows("片段39"));
    app.press("text:片段40")?;
    app.wait_for("label:编辑记录内容")?;
    app.press("label:更多操作")?;
    app.press("label:回到时间线")?;
    app.wait_until(
        "target and neighbours visible",
        std::time::Duration::from_secs(5),
        |s| {
            ["片段39", "片段40", "片段41"]
                .iter()
                .all(|label| matches!(s.layout(label),Ok(Some(v)) if !v.hidden && !v.clipped))
        },
    )?;
    Ok(())
}

#[test]
fn counter_only_appears_near_limit() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("记一句…")?;
    app.press("label:写一条记录")?;
    assert!(!app.shows("label:连续记录"));
    app.type_text("label:记录内容", "念")?;
    assert!(!app.shows("1 / 5000"));
    app.paste(
        "label:记录内容",
        &nsh_core::PasteEvent::new("念".repeat(4498)),
    )?;
    assert!(!app.shows("4499 / 5000"));
    app.type_text("label:记录内容", "念")?;
    assert_eq!(
        app.screen()
            .input_text("label:记录内容")?
            .unwrap()
            .chars()
            .count(),
        4500
    );
    app.wait_for("4500 / 5000")
}

#[test]
fn compact_composer_grows_with_wrapping_and_keeps_actions_above_keyboard() -> Result<(), String> {
    use nsh_core::{geometry::Size, prelude::px};
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.set_viewport(Size::new(px(320.), px(568.)))?;
    app.wait_for("写下第一个念头")?;
    let bounds = |app: &Headless, label: &str| {
        let info = app.screen().layout(label).unwrap().unwrap();
        assert!(!info.clipped && !info.hidden, "{label} clipped or hidden");
        info.bounds
    };
    assert!(bounds(&app, "label:添加图片").size.width >= px(44.));
    app.press("label:写一条记录")?;
    app.set_environment("keyboard", |env| env.keyboard_height = px(260.))?;
    let field = "label:记录内容";
    let short = bounds(&app, field).size.height;
    app.type_text(field, &"沿着河岸一直走，".repeat(14))?;
    let wrapped = bounds(&app, field).size.height;
    assert!(wrapped > short, "{wrapped:?} vs {short:?}");
    app.type_text(field, &"\n另一段".repeat(25))?;
    let tall = bounds(&app, field).size.height;
    assert!(tall >= wrapped && tall <= px(100.), "{tall:?}");
    let mut end = px(0.);
    for label in [
        "label:收起输入",
        "label:添加图片",
        "label:继续语音输入",
        "label:保存记录",
    ] {
        let b = bounds(&app, label);
        assert!(b.size.width >= px(44.) && b.size.height >= px(44.));
        assert!(b.origin.x >= end && b.origin.y + b.size.height <= px(308.));
        end = b.origin.x + b.size.width;
    }
    assert!(end <= px(320.));
    app.clear(field)?;
    assert_eq!(bounds(&app, field).size.height, short);
    app.type_text(field, "草稿")?;
    app.press("label:收起输入")?;
    app.press("label:写一条记录")?;
    assert_eq!(app.screen().input_text(field)?, Some("草稿"));
    Ok(())
}

#[test]
fn compact_search_shortcuts_and_actions_fit_and_do_not_change_the_draft() -> Result<(), String> {
    use nsh_core::{geometry::Size, prelude::px};
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.set_viewport(Size::new(px(320.), px(568.)))?;
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    app.type_text("label:记录内容", "还没写完")?;
    app.press("label:收起输入")?;
    app.press("label:搜索")?;
    for label in ["label:筛选记录", "label:浏览话题", "label:查看图片记录"] {
        let view = app.screen().layout(label)?.unwrap();
        assert!(!view.clipped && !view.hidden && view.bounds.size.height >= px(44.));
    }
    app.press("label:查看图片记录")?;
    app.wait_for("label:清除筛选")?;
    app.press("label:清除筛选")?;
    app.wait_for("label:浏览话题")?;
    app.type_text("label:搜索念头", "河边")?;
    assert!(app.screen().layout("label:浏览话题")?.is_none());
    let input = app.screen().layout("label:搜索念头")?.unwrap().bounds;
    assert!(input.size.width >= px(148.), "{input:?}");
    let mut end = input.origin.x + input.size.width;
    for label in ["label:清空搜索", "label:筛选记录", "label:取消搜索"] {
        let b = app.screen().layout(label)?.unwrap().bounds;
        assert!(
            b.origin.x >= end && b.size.width >= px(44.) && b.size.height >= px(44.),
            "{label}: {b:?}"
        );
        end = b.origin.x + b.size.width;
    }
    assert!(end <= px(320.));
    app.press("label:清空搜索")?;
    app.wait_for("label:浏览话题")?;
    app.press("label:取消搜索")?;
    app.wait_for("还没写完")
}

#[test]
fn many_short_lines_fold_without_losing_the_original() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for("写下第一个念头")?;
    app.press("label:写一条记录")?;
    let note = "一\n二\n三\n四\n五\n六\n雨后🌿";
    app.type_text("label:记录内容", note)?;
    app.press("label:保存记录")?;
    app.wait_for("一\n二\n三\n四\n五\n六…")?;
    app.press("label:展开全文")?;
    app.wait_for(note)?;
    app.press("label:收起全文")?;
    app.press("label:搜索")?;
    app.type_text("label:搜索念头", "雨后")?;
    app.wait_for(note)
}
