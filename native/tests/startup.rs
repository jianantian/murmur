use nsh_app_murmur::test_ids::sel;
use nsh_core::platform::{Languages, Locale};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use std::path::Path;

fn start(dir: &Path) -> Headless {
    start_with_locale(dir, "zh-CN")
}

fn start_with_locale(dir: &Path, tag: &str) -> Headless {
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config.context.with(nsh_app_murmur::LocalOnly);
    config.data_dir = Some(dir.to_owned());
    let loc = Locale::parse(tag).unwrap();
    config.environment.locale = loc;
    config.environment.locale_settings.languages = Languages::one(loc);
    Headless::start(config).unwrap()
}

fn has(app: &Headless, selector: &str) -> bool {
    app.screen().matches(selector) == Ok(true)
}

#[test]
fn save_search_and_reopen_guest_timeline() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    assert!(has(&app, sel::NAV_TIMELINE));
    assert!(has(&app, sel::CAPTURE_CAPSULE));
    assert!(dir.path().join("murmur.sqlite3").is_file());

    // Open floating composer capsule, verify blank submit does nothing
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "   ")?;
    app.press_key("mod+enter")?;
    assert!(has(&app, sel::TIMELINE_EMPTY));

    // Save first thought via send orb
    app.type_text(sel::COMPOSER_INPUT, "午后去散步🌿")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("午后去散步🌿")?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;

    // Save second thought via mod+enter
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "记得带书")?;
    app.press_key("mod+enter")?;
    // The text is also visible in the editor while the transaction is pending.
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.wait_for("记得带书")?;

    // Live search filters cards cleanly and cancel restores all
    app.press(sel::SEARCH_OPEN)?;
    app.type_text(sel::SEARCH_INPUT, "散步")?;
    assert!(app.shows("午后去散步🌿"));
    assert!(!app.shows("记得带书"));
    app.press(sel::SEARCH_CLEAR)?;
    app.type_text(sel::SEARCH_INPUT, "不存在")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    app.press(sel::SEARCH_VIEW_ALL)?;
    app.wait_for(sel::CAPTURE_OPEN)?;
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
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "待保存")?;
    app.press_key("mod+enter")?;
    assert_eq!(
        app.screen().input_text(sel::COMPOSER_INPUT)?,
        Some("待保存")
    );
    Ok(())
}

#[test]
fn failed_commit_keeps_multiline_draft_for_retry() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON captures BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
    let draft = "第一行\n第二行";
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, draft)?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("未能保存，请重试")?;
    assert_eq!(app.screen().input_text(sel::COMPOSER_INPUT)?, Some(draft));
    assert!(has(&app, sel::TIMELINE_EMPTY));
    db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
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
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "本机记录")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.wait_for("本机记录")?;

    // Leave an unsaved draft and collapse composer — capsule previews the draft
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "未提交的草稿")?;
    app.press(sel::COMPOSER_COLLAPSE)?;
    app.wait_for("未提交的草稿")?;

    // Open top-left user avatar popover -> Settings modal sheet
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.wait_for("登录后，这 1 条本机记录将绑定并上传到你的账号。")?;
    assert!(has(&app, sel::SETTINGS_LOGIN));
    app.press(sel::SETTINGS_LOGIN)?;
    app.wait_for("请检查 Emblem 和 Murmur 的服务配置。")?;
    app.press(sel::SETTINGS_CLOSE)?;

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
        app.wait_for(sel::TIMELINE_EMPTY)?;

        // Home chrome: 44pt touch targets, unclipped, always-visible B2 bottom bar + capture capsule
        for target in [
            sel::USER_MENU,
            sel::SEARCH_OPEN,
            sel::CAPTURE_PHOTO,
            sel::CAPTURE_OPEN,
            sel::CAPTURE_VOICE,
            sel::NAV_TIMELINE,
            sel::NAV_SPINES,
            sel::NAV_REVIEW,
        ] {
            let info = app
                .screen()
                .layout(target)?
                .ok_or_else(|| format!("missing {target}"))?;
            assert!(!info.clipped && !info.hidden, "{target} clipped or hidden");
            assert!(
                info.bounds.size.height >= px(44.0),
                "{target} height < 44pt: {:?}",
                info.bounds.size.height
            );
        }
        // Open top-left user avatar popover -> verify secondary controls & Settings modal sheet
        app.press(sel::USER_MENU)?;
        app.wait_for(sel::USER_MENU_SETTINGS)?;
        assert!(!has(&app, sel::FILTER_TOPICS) && !has(&app, sel::USER_MENU_SYNC));
        for target in [
            sel::NAV_AFTERTHOUGHTS,
            sel::USER_MENU_SETTINGS,
            sel::USER_MENU_LOGIN,
        ] {
            let info = app
                .screen()
                .layout(target)?
                .ok_or_else(|| format!("missing {target}"))?;
            assert!(!info.clipped && !info.hidden, "{target} clipped or hidden");
            assert!(
                info.bounds.size.height >= px(44.0),
                "{target} height < 44pt: {:?}",
                info.bounds.size.height
            );
        }
        app.press(sel::USER_MENU_SETTINGS)?;
        app.wait_for(sel::SETTINGS_LOGIN)?;
        if w < 760. {
            for target in [
                sel::SETTINGS_CLOSE,
                sel::SETTINGS_LIVE_VOICE,
                sel::SETTINGS_THEME_AUTO,
                sel::SETTINGS_THEME_LIGHT,
                sel::SETTINGS_THEME_DARK,
            ] {
                let bounds = app
                    .screen()
                    .layout(target)?
                    .ok_or_else(|| format!("missing {target}"))?
                    .bounds;
                assert!(
                    bounds.size.height >= px(44.) && bounds.size.width >= px(44.),
                    "{target}: {bounds:?}"
                );
            }
        }
        app.press(sel::SETTINGS_CLOSE)?;
        app.wait_for(sel::TIMELINE_EMPTY)?;

        // Secondary pushed pages (Afterthoughts) align their Liquid Glass back orb
        // pixel-for-pixel with the main screen's top-left user orb and top-right search orb.
        if w < 760. {
            let user_orb = app
                .screen()
                .layout(sel::USER_MENU)?
                .ok_or("missing USER_MENU")?
                .bounds;
            let search_orb = app
                .screen()
                .layout(sel::SEARCH_OPEN)?
                .ok_or("missing SEARCH_OPEN")?
                .bounds;
            app.press(sel::USER_MENU)?;
            app.wait_for(sel::NAV_AFTERTHOUGHTS)?;
            app.press(sel::NAV_AFTERTHOUGHTS)?;
            app.wait_for(sel::NAV_BACK)?;
            let back_orb = app
                .screen()
                .layout(sel::NAV_BACK)?
                .ok_or("missing NAV_BACK")?
                .bounds;
            assert!(
                (back_orb.origin.x.0 - user_orb.origin.x.0).abs() < 0.5
                    && (back_orb.origin.y.0 - user_orb.origin.y.0).abs() < 0.5
                    && (back_orb.origin.y.0 - search_orb.origin.y.0).abs() < 0.5
                    && (back_orb.size.width.0 - user_orb.size.width.0).abs() < 0.5
                    && (back_orb.size.height.0 - user_orb.size.height.0).abs() < 0.5,
                "header orb misalignment: user={user_orb:?}, search={search_orb:?}, back={back_orb:?}"
            );
            app.press(sel::NAV_BACK)?;
            app.wait_for(sel::TIMELINE_EMPTY)?;
        }
    }
    Ok(())
}

#[test]
fn long_press_on_idle_bar_opens_voice_login_instead_of_typing() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.wait_for(sel::CAPTURE_HOLD_HINT)?;
    app.long_press(sel::CAPTURE_HOLD_ZONE)?;
    app.wait_for("登录后可录音并上传转写。")?;
    drop(app);
    let mut app = start(dir.path());
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    assert!(has(&app, sel::CAPTURE_HOLD_HINT));
    assert!(!has(&app, sel::COMPOSER_INPUT));
    Ok(())
}

#[test]
fn undo_trash_and_permanent_delete_are_distinct() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "记得买花")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.long_press("text:记得买花")?;
    app.press(sel::CARD_MENU_COPY)?;
    assert_eq!(app.screen().clipboard(), Some("记得买花"));
    for undo in [true, false] {
        app.wait_for("记得买花")?;
        app.long_press("text:记得买花")?;
        app.press(sel::CARD_MENU_DELETE)?;
        assert!(!has(&app, sel::CARD_DELETE_CONFIRM));
        app.wait_for(sel::TOAST)?;
        app.wait_for(sel::TIMELINE_EMPTY)?;
        if undo {
            app.press(sel::TOAST_UNDO)?;
        }
    }
    app.press(sel::USER_MENU)?;
    app.press(sel::NAV_AFTERTHOUGHTS)?;
    app.wait_for("记得买花")?;
    app.press(sel::AFTERTHOUGHTS_DELETE)?;
    app.press(sel::AFTERTHOUGHTS_DELETE_CANCEL)?;
    app.wait_for(sel::AFTERTHOUGHTS_RESTORE)?;
    app.press(sel::AFTERTHOUGHTS_DELETE)?;
    app.press(sel::AFTERTHOUGHTS_DELETE_CONFIRM)?;
    app.wait_for(sel::AFTERTHOUGHTS_EMPTY)?;
    Ok(())
}

#[test]
fn quick_delete_protects_an_unsubmitted_edit() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "带伞")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.press("text:带伞")?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    app.type_text(sel::DETAIL_EDITOR, "和水")?;
    app.back()?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.long_press("text:带伞")?;
    app.press(sel::CARD_MENU_DELETE)?;
    assert!(!has(&app, sel::CARD_DELETE_CONFIRM));
    app.wait_for("还有未保存的修改，请先保存或还原正文")?;
    app.press("text:带伞")?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("带伞和水")
    );
    app.press(sel::DETAIL_MORE)?;
    app.press(sel::DETAIL_REVERT)?;
    app.press(sel::DETAIL_REVERT_CANCEL)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("带伞和水")
    );
    app.press(sel::DETAIL_REVERT)?;
    app.press(sel::DETAIL_REVERT_CONFIRM)?;
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    app.wait_until(
        "discard persisted",
        std::time::Duration::from_secs(4),
        |screen| {
            screen.input_text(sel::DETAIL_EDITOR) == Ok(Some("带伞"))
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
    app.wait_for(sel::DETAIL_EDITOR)?;
    assert_eq!(app.screen().input_text(sel::DETAIL_EDITOR)?, Some("带伞"));
    Ok(())
}

#[test]
fn continuous_capture_keeps_composer_until_disabled() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    assert!(
        !app.shows("刚闪过的念头") && !app.shows("想留下的一句话") && !app.shows("还没想透的问题")
    );
    app.press(sel::USER_MENU)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.press(sel::SETTINGS_CONTINUOUS)?;
    app.press(sel::SETTINGS_CLOSE)?;
    drop(app);
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.wait_for(sel::COMPOSER_CONTINUOUS)?;
    for note in ["带伞", "带书"] {
        app.type_text(sel::COMPOSER_INPUT, note)?;
        app.press(sel::COMPOSER_SAVE)?;
        app.wait_until(
            "ready for another note",
            std::time::Duration::from_secs(5),
            |s| s.input_text(sel::COMPOSER_INPUT) == Ok(Some("")),
        )?;
    }
    app.press(sel::COMPOSER_CONTINUOUS)?;
    app.type_text(sel::COMPOSER_INPUT, "带水")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    for note in ["带伞", "带书", "带水"] {
        app.wait_for(note)?;
    }
    app.press(sel::SEARCH_OPEN)?;
    app.type_text(sel::SEARCH_INPUT, "带伞")?;
    app.press("text:带伞")?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    app.press(sel::DETAIL_MORE)?;
    app.press(sel::DETAIL_LOCATE)?;
    app.wait_for("带水")?;
    app.wait_for("带伞")?;
    assert!(!has(&app, sel::SEARCH_INPUT));
    Ok(())
}

fn seed_timeline() -> Result<tempfile::TempDir, String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "第一条")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::CAPTURE_CAPSULE)?;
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
    app.scroll(sel::TIMELINE_LIST, px(1800.))?;
    let middle=(1..=80).map(|i| format!("片段{i}")).find(|s|{
        matches!(app.screen().layout(&format!("text:{s}")), Ok(Some(v)) if (200.0..470.).contains(&v.bounds.origin.y.0))
    }).expect("a visible note in the middle of the scrolled list");
    app.press(sel::SEARCH_OPEN)?;
    app.type_text(sel::SEARCH_INPUT, "片段40")?;
    app.wait_for("片段40")?;
    app.type_text(sel::SEARCH_INPUT, "无匹配内容")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    app.press(sel::SEARCH_CANCEL)?;
    app.wait_until("original reading position",std::time::Duration::from_secs(3),|s|{
        matches!(s.layout(&format!("text:{middle}")),Ok(Some(v)) if !v.hidden && !v.clipped && (60.0..740.).contains(&v.bounds.origin.y.0))
    })
}

#[test]
fn locate_filtered_voice_in_a_long_timeline() -> Result<(), String> {
    let dir = seed_timeline()?;
    let mut app = start(dir.path());
    app.wait_for("第一条")?;
    app.press(sel::SEARCH_OPEN)?;
    app.press(sel::FILTER_OPEN)?;
    assert!(app.screen().selected(sel::FILTER_MEDIA_ALL)?);
    app.press(sel::FILTER_MEDIA_VOICE)?;
    assert!(app.screen().selected(sel::FILTER_MEDIA_VOICE)?);
    assert!(!app.screen().selected(sel::FILTER_MEDIA_ALL)?);
    app.press(sel::FILTER_APPLY)?;
    app.wait_for("片段40")?;
    assert!(!app.shows("片段39"));
    app.press("text:片段40")?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    app.press(sel::DETAIL_MORE)?;
    app.press(sel::DETAIL_LOCATE)?;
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
    app.wait_for(sel::CAPTURE_CAPSULE)?;
    app.press(sel::CAPTURE_OPEN)?;
    assert!(!has(&app, sel::COMPOSER_CONTINUOUS));
    app.type_text(sel::COMPOSER_INPUT, "念")?;
    assert!(!app.shows("1 / 5000"));
    app.paste(
        sel::COMPOSER_INPUT,
        &nsh_core::PasteEvent::new("念".repeat(4498)),
    )?;
    assert!(!app.shows("4499 / 5000"));
    app.type_text(sel::COMPOSER_INPUT, "念")?;
    assert_eq!(
        app.screen()
            .input_text(sel::COMPOSER_INPUT)?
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
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let bounds = |app: &Headless, target: &str| {
        let info = app.screen().layout(target).unwrap().unwrap();
        assert!(!info.clipped && !info.hidden, "{target} clipped or hidden");
        info.bounds
    };
    assert!(bounds(&app, sel::CAPTURE_PHOTO).size.width >= px(44.));
    app.press(sel::CAPTURE_OPEN)?;
    app.set_environment("keyboard", |env| env.keyboard_height = px(260.))?;
    let field = sel::COMPOSER_INPUT;
    let short = bounds(&app, field).size.height;
    app.type_text(field, &"沿着河岸一直走，".repeat(14))?;
    let wrapped = bounds(&app, field).size.height;
    assert!(wrapped > short, "{wrapped:?} vs {short:?}");
    app.type_text(field, &"\n另一段".repeat(25))?;
    let tall = bounds(&app, field).size.height;
    assert!(tall >= wrapped && tall <= px(100.), "{tall:?}");
    let mut end = px(0.);
    for target in [
        sel::COMPOSER_COLLAPSE,
        sel::CAPTURE_PHOTO,
        sel::COMPOSER_VOICE,
        sel::COMPOSER_SAVE,
    ] {
        let b = bounds(&app, target);
        assert!(b.size.width >= px(44.) && b.size.height >= px(44.));
        assert!(b.origin.x >= end && b.origin.y + b.size.height <= px(308.));
        end = b.origin.x + b.size.width;
    }
    assert!(end <= px(320.));
    app.clear(field)?;
    assert_eq!(bounds(&app, field).size.height, short);
    app.type_text(field, "草稿")?;
    app.press(sel::COMPOSER_COLLAPSE)?;
    app.press(sel::CAPTURE_OPEN)?;
    assert_eq!(app.screen().input_text(field)?, Some("草稿"));
    Ok(())
}

#[test]
fn compact_search_shortcuts_and_actions_fit_and_do_not_change_the_draft() -> Result<(), String> {
    use nsh_core::{geometry::Size, prelude::px};
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.set_viewport(Size::new(px(320.), px(568.)))?;
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    app.type_text(sel::COMPOSER_INPUT, "还没写完")?;
    app.press(sel::COMPOSER_COLLAPSE)?;
    app.press(sel::SEARCH_OPEN)?;
    for target in [
        sel::FILTER_OPEN,
        sel::SEARCH_BROWSE_TOPICS,
        sel::FILTER_SHORTCUT_IMAGES,
    ] {
        let view = app.screen().layout(target)?.unwrap();
        assert!(!view.clipped && !view.hidden && view.bounds.size.height >= px(44.));
    }
    app.press(sel::FILTER_SHORTCUT_IMAGES)?;
    app.wait_for(sel::FILTER_CLEAR)?;
    app.press(sel::FILTER_CLEAR)?;
    app.wait_for(sel::SEARCH_BROWSE_TOPICS)?;
    app.type_text(sel::SEARCH_INPUT, "河边")?;
    assert!(app.screen().layout(sel::SEARCH_BROWSE_TOPICS)?.is_none());
    let input = app.screen().layout(sel::SEARCH_INPUT)?.unwrap().bounds;
    assert!(input.size.width >= px(148.), "{input:?}");
    let mut end = input.origin.x + input.size.width;
    for target in [sel::SEARCH_CLEAR, sel::FILTER_OPEN, sel::SEARCH_CANCEL] {
        let b = app.screen().layout(target)?.unwrap().bounds;
        assert!(
            b.origin.x >= end && b.size.width >= px(44.) && b.size.height >= px(44.),
            "{target}: {b:?}"
        );
        end = b.origin.x + b.size.width;
    }
    assert!(end <= px(320.));
    app.press(sel::SEARCH_CLEAR)?;
    app.wait_for(sel::SEARCH_BROWSE_TOPICS)?;
    app.press(sel::SEARCH_CANCEL)?;
    app.wait_for("还没写完")
}

#[test]
fn many_short_lines_fold_without_losing_the_original() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.press(sel::CAPTURE_OPEN)?;
    let note = "一\n二\n三\n四\n五\n六\n雨后🌿";
    app.type_text(sel::COMPOSER_INPUT, note)?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for("一\n二\n三\n四\n五\n六…")?;
    app.press(sel::RECORD_EXPAND)?;
    app.wait_for(note)?;
    app.press(sel::RECORD_COLLAPSE)?;
    app.press(sel::SEARCH_OPEN)?;
    app.type_text(sel::SEARCH_INPUT, "雨后")?;
    app.wait_for(note)
}

#[test]
fn english_system_locale_and_live_language_switching_with_persistence() -> Result<(), String> {
    use nsh_core::{geometry::Size, prelude::px};

    let dir = tempfile::tempdir().unwrap();
    let mut app = start_with_locale(dir.path(), "en-US");
    app.set_viewport(Size::new(px(390.), px(844.)))?;
    app.wait_for(sel::TIMELINE_EMPTY)?;

    // Boots directly in English when system locale is en-US (zero untranslated keys or Chinese bleed).
    assert!(app.shows("Write your first thought"));
    assert!(app.shows("Capture a thought…"));
    assert!(!app.shows("写下第一个念头"));
    assert!(!app.shows("en."));

    // Open Settings and verify English Appearance & Language controls fit >= 44pt touch targets.
    app.press(sel::USER_MENU)?;
    app.wait_for(sel::USER_MENU_SETTINGS)?;
    assert!(app.shows("Settings"));
    app.press(sel::USER_MENU_SETTINGS)?;
    app.wait_for(sel::SETTINGS_LANG_ZH)?;
    assert!(app.shows("Appearance"));
    assert!(app.shows("Theme"));
    assert!(app.shows("Language"));
    assert!(app.shows("Sign In to Cloud"));
    for target in [
        sel::SETTINGS_LANG_AUTO,
        sel::SETTINGS_LANG_ZH,
        sel::SETTINGS_LANG_EN,
    ] {
        let layout = app.screen().layout(target)?.unwrap();
        assert!(
            !layout.clipped && !layout.hidden && layout.bounds.size.height >= px(44.),
            "{target}: {layout:?}"
        );
    }

    // Switch live to Chinese without restart.
    app.press(sel::SETTINGS_LANG_ZH)?;
    app.wait_for("外观")?;
    assert!(app.shows("主题"));
    assert!(app.shows("语言"));
    assert!(app.shows("登录云端账号"));
    app.press(sel::SETTINGS_CLOSE)?;
    app.wait_for("写下第一个念头")?;
    assert!(app.shows("记一句…"));

    // Persisted Chinese override survives restart even under en-US system locale.
    drop(app);
    let mut reopened = start_with_locale(dir.path(), "en-US");
    reopened.set_viewport(Size::new(px(390.), px(844.)))?;
    reopened.wait_for("写下第一个念头")?;

    // Switch explicitly to EN, then back to Auto (system en-US).
    reopened.press(sel::USER_MENU)?;
    reopened.press(sel::USER_MENU_SETTINGS)?;
    reopened.wait_for(sel::SETTINGS_LANG_EN)?;
    reopened.press(sel::SETTINGS_LANG_EN)?;
    reopened.wait_for("Language")?;
    assert!(reopened.shows("Appearance"));
    reopened.press(sel::SETTINGS_LANG_AUTO)?;
    assert!(!dir.path().join("language").exists());
    reopened.press(sel::SETTINGS_CLOSE)?;
    reopened.wait_for("Write your first thought")?;
    Ok(())
}
