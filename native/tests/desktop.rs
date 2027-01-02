//! macOS / desktop Master–Detail workbench, always-live composer, sidebar, shortcuts, and Settings tests.
use nsh_app_murmur::test_ids::{sel, sel_calendar_day, sel_photo_view};
use nsh_core::geometry::{Points, Size};
use nsh_core::platform::{ColorScheme, Languages, Locale, Os};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use std::path::Path;

fn start_desktop(dir: &Path, dark: bool) -> Headless {
    start_desktop_with_locale(dir, dark, "zh-CN")
}

fn start_desktop_with_locale(dir: &Path, dark: bool, tag: &str) -> Headless {
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config.context.with(nsh_app_murmur::LocalOnly);
    config.data_dir = Some(dir.to_owned());
    config.viewport = Size::new(Points(1180.0), Points(760.0));
    config.environment.os = Os::MacOs;
    config.environment.os_version = (26, 0);
    let loc = Locale::parse(tag).unwrap();
    config.environment.locale = loc;
    config.environment.locale_settings.languages = Languages::one(loc);
    config.environment.color_scheme = if dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    Headless::start(config).unwrap()
}

fn has(app: &Headless, selector: &str) -> bool {
    app.screen().matches(selector) == Ok(true)
}

#[test]
fn desktop_master_detail_live_composer_sidebar_and_shortcuts() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;

    // Persistent sidebar expanded by default on 1180×760 desktop windows
    assert!(app.shows("Murmur"));
    assert!(has(&app, sel::NAV_SPINES));
    assert!(
        !has(&app, sel::FILTER_TOPICS)
            && !has(&app, sel::USER_MENU_SYNC)
            && !has(&app, sel::SETTINGS_SYNC)
            && !app.shows("粘贴图片")
    );
    assert!(has(&app, sel::NAV_REVIEW));

    // Fixed sidebar toggle collapses and re-expands via button and mod+\
    app.press(sel::SIDEBAR_COLLAPSE)?;
    app.wait_for(sel::SIDEBAR_EXPAND)?;
    app.press(sel::SIDEBAR_EXPAND)?;
    app.wait_for(sel::SIDEBAR_COLLAPSE)?;
    app.press_key("mod+\\")?;
    app.wait_for(sel::SIDEBAR_EXPAND)?;
    app.press_key("mod+\\")?;
    app.wait_for(sel::SIDEBAR_COLLAPSE)?;

    // Always-live top composer: type immediately without clicking a mobile capsule first
    app.type_text(sel::COMPOSER_INPUT, "桌面端 Master-Detail 体验测试")?;
    app.press_key("mod+enter")?;
    app.wait_until(
        "saved timeline card",
        std::time::Duration::from_secs(5),
        |screen| {
            screen.input_text(sel::COMPOSER_INPUT) == Ok(Some(""))
                && matches!(
                    screen.press_target("桌面端 Master-Detail 体验测试"),
                    Ok(Some(_))
                )
        },
    )?;

    // Always-live toolbar search filters immediately (highlighting matched segment) and Escape clears
    app.type_text(sel::SEARCH_INPUT, "Master-Detail")?;
    app.wait_for("Master-Detail")?;
    app.press_key("escape")?;
    assert_eq!(app.screen().input_text(sel::SEARCH_INPUT)?, Some(""));
    app.wait_for("桌面端 Master-Detail 体验测试")?;

    app.type_text(sel::SEARCH_INPUT, "没有这条记录")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    assert!(!has(&app, sel::TIMELINE_EMPTY));
    app.press(sel::SEARCH_VIEW_ALL)?;
    app.wait_for("桌面端 Master-Detail 体验测试")?;

    // Clicking a thought opens the right Master-Detail Inspector while keeping the timeline visible,
    // and mod+enter saves edits directly inside the inspector.
    app.press("桌面端 Master-Detail 体验测试")?;
    app.wait_for(sel::DETAIL_HEADER)?;
    assert!(app.shows("桌面端 Master-Detail 体验测试"));
    app.type_text(sel::DETAIL_EDITOR, "（已更新）")?;
    app.press_key("mod+enter")?;
    app.wait_for(sel::DETAIL_SAVED_BADGE)?;
    app.press(sel::DETAIL_CLOSE)?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    // Guest clicking voice button opens the same shared login dialog
    app.press(sel::CAPTURE_VOICE)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(app.shows("登录后可录制语音并自动转写整理。"));
    app.press(sel::LOGIN_PROMPT_LATER)?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    // Cloud-only tabs open the single shared login dialog in guest mode without leaving 「念念」
    app.press(sel::NAV_SPINES)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(app.shows("登录后可自动梳理想法之间的脉络与演进。"));
    app.press(sel::LOGIN_PROMPT_LATER)?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.press(sel::FILTER_OPEN)?;
    app.press(sel::FILTER_TOPICS)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(app.shows("登录后可按话题浏览 AI 自动归类的想法。"));
    app.press_key("escape")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.press(sel::NAV_REVIEW)?;
    app.wait_for(sel::LOGIN_PROMPT_CONFIRM)?;
    assert!(app.shows("登录后，系统会在思绪沉淀或产生共鸣时为你自然浮现回顾。"));
    app.press(sel::LOGIN_PROMPT_CONFIRM)?;
    app.wait_for(sel::SETTINGS_LOGIN)?;
    app.press(sel::SETTINGS_CLOSE)?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.long_press("text:桌面端 Master-Detail 体验测试（已更新）")?;
    app.press(sel::CARD_MENU_DELETE)?;
    app.wait_for(sel::TOAST)?;
    app.wait_for(sel::TIMELINE_EMPTY)?;
    drop(app);
    let mut reopened = start_desktop(dir.path(), false);
    reopened.wait_for(sel::TIMELINE_EMPTY)?;
    assert!(!reopened.shows("桌面端 Master-Detail 体验测试（已更新）"));
    Ok(())
}

#[test]
fn desktop_two_column_settings_panel_light_and_dark() -> Result<(), String> {
    for dark in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = start_desktop(dir.path(), dark);
        app.wait_for(sel::TIMELINE_EMPTY)?;

        // Open desktop Settings via mod+,
        app.press_key("mod+,")?;
        app.wait_for(sel::SETTINGS_TAB_ACCOUNT)?;
        assert!(has(&app, sel::SETTINGS_TAB_VOICE));
        assert!(has(&app, sel::SETTINGS_TAB_APPEARANCE));
        assert!(has(&app, sel::SETTINGS_LOGIN));

        // Switch categories inside the two-column desktop Settings panel
        app.press(sel::SETTINGS_TAB_VOICE)?;
        app.wait_for(sel::SETTINGS_LIVE_VOICE)?;
        app.press(sel::SETTINGS_CONTINUOUS)?;
        app.wait_for(sel::COMPOSER_CONTINUOUS)?;
        assert!(app.shows("识别语言"));

        app.press(sel::SETTINGS_TAB_APPEARANCE)?;
        app.wait_for(sel::SETTINGS_THEME_DARK)?;

        // Close Settings cleanly
        app.press(sel::SETTINGS_CLOSE)?;
        app.wait_for(sel::TIMELINE_EMPTY)?;
    }
    Ok(())
}

#[test]
fn saving_from_filtered_desktop_reveals_the_new_note() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), true);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.type_text(sel::SEARCH_INPUT, "海边")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    app.type_text(sel::COMPOSER_INPUT, "今天去爬山")?;
    app.press_key("mod+enter")?;
    app.wait_until(
        "saved note visible outside composer",
        std::time::Duration::from_secs(5),
        |screen| {
            screen.input_text(sel::COMPOSER_INPUT) == Ok(Some(""))
                && matches!(screen.press_target("今天去爬山"), Ok(Some(_)))
        },
    )?;
    assert_eq!(app.screen().input_text(sel::SEARCH_INPUT)?, Some(""));
    Ok(())
}

#[test]
fn both_editors_preserve_unsubmitted_text_across_reopen() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.type_text(sel::COMPOSER_INPUT, "原始文字")?;
    app.press_key("mod+enter")?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text(sel::COMPOSER_INPUT) == Ok(Some(""))
            && matches!(s.press_target("原始文字"), Ok(Some(_)))
    })?;
    app.press("原始文字")?;
    app.wait_for(sel::DETAIL_HEADER)?;
    app.type_text(sel::DETAIL_EDITOR, "新增文字")?;
    app.press(sel::DETAIL_CLOSE)?;
    app.wait_for_gone(sel::DETAIL_HEADER, std::time::Duration::from_secs(2))?;
    app.press("原始文字")?;
    app.wait_for(sel::DETAIL_HEADER)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("原始文字新增文字")
    );
    app.press(sel::DETAIL_CLOSE)?;
    app.type_text(sel::COMPOSER_INPUT, "明天继续")?;
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    // SQLite commits do not invalidate the screen. Pump events between reads,
    // checking the final text, not just the first keystroke in each editor.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let n:i64=db.query_row(
            "SELECT count(*) FROM editor_drafts WHERE
             json_extract(payload,'$.content.text')=CASE WHEN slot='' THEN '明天继续' ELSE '原始文字新增文字' END",
            [], |r|r.get(0)).unwrap();
        if n == 2 {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!("only {n} of 2 final drafts persisted"));
        }
        app.next_change(std::time::Duration::from_millis(25))?;
    }
    drop(app);
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("原始文字")?;
    assert_eq!(
        app.screen().input_text(sel::COMPOSER_INPUT)?,
        Some("明天继续")
    );
    app.press("原始文字")?;
    app.wait_for(sel::DETAIL_HEADER)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some("原始文字新增文字")
    );
    Ok(())
}

#[test]
fn desktop_drop_keeps_original_and_previews_saved_image() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let file = dir.path().join("一张图片.png");
    std::fs::copy("assets/icons/icon.png", &file).unwrap();
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    app.drop_files(sel::COMPOSER_INPUT, vec![uri.clone()])?;
    app.wait_for(sel::DRAFT_PHOTO_REMOVE)?;
    app.press(sel::DRAFT_PHOTO_REMOVE)?;
    assert!(file.exists());
    app.drop_files(sel::COMPOSER_INPUT, vec![uri])?;
    app.wait_for(sel::DRAFT_PHOTO_REMOVE)?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::PHOTO_VIEW_SINGLE)?;
    app.press_key("mod+k")?;
    app.wait_for(sel::FILTER_SHORTCUT_IMAGES)?;
    app.press(sel::FILTER_SHORTCUT_IMAGES)?;
    app.wait_for(sel::FILTER_CLEAR)?;
    let photo = app.screen().layout(sel::PHOTO_VIEW_SINGLE)?.unwrap().bounds;
    assert!(photo.size.height.0 > 100. && photo.size.height.0 <= 280.);
    app.press(sel::PHOTO_VIEW_SINGLE)?;
    app.wait_for(sel::LIGHTBOX_CLOSE)?;
    Ok(())
}

#[test]
fn calendar_and_media_combine_with_keyword_and_reset() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.type_text(sel::COMPOSER_INPUT, "雨后")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text(sel::COMPOSER_INPUT) == Ok(Some(""))
    })?;
    app.type_text(sel::SEARCH_INPUT, "雨后")?;
    app.press(sel::FILTER_OPEN)?;
    app.press(sel::FILTER_CAL_PREV)?;
    app.press(sel::FILTER_CAL_NEXT)?;
    let today = sel_calendar_day(chrono::Local::now().date_naive());
    assert!(!app.screen().selected(&today)?);
    app.press(&today)?;
    assert!(app.screen().selected(&today)?);
    app.press(sel::FILTER_MEDIA_VOICE)?;
    app.press(sel::FILTER_APPLY)?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    app.press(sel::FILTER_OPEN)?;
    assert!(app.screen().selected(&today)?);
    assert!(app.screen().selected(sel::FILTER_MEDIA_VOICE)?);
    app.press(sel::FILTER_MEDIA_ALL)?;
    assert!(!app.screen().selected(sel::FILTER_MEDIA_VOICE)?);
    assert!(app.screen().selected(sel::FILTER_MEDIA_ALL)?);
    app.press(sel::FILTER_APPLY)?;
    app.wait_for(sel::FILTER_CLEAR)?;
    app.press(sel::FILTER_CLEAR)?;
    assert_eq!(app.screen().input_text(sel::SEARCH_INPUT)?, Some("雨后"));
    Ok(())
}

#[test]
fn reorder_before_save_then_swipe_photos() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let mut urls = vec![];
    for name in ["a.png", "b.png"] {
        let file = dir.path().join(name);
        std::fs::copy("assets/icons/icon.png", &file).unwrap();
        urls.push(url::Url::from_file_path(&file).unwrap().to_string());
    }
    app.drop_files(sel::COMPOSER_INPUT, urls)?;
    app.wait_for(sel::DRAFT_PHOTO_MOVE_PREV)?;
    let remove_second = format!("{} >> nth=1", sel::DRAFT_PHOTO_REMOVE);
    app.wait_for(&remove_second)?;
    let back = app
        .screen()
        .layout(sel::DRAFT_PHOTO_MOVE_PREV)?
        .unwrap()
        .bounds;
    let remove = app.screen().layout(&remove_second)?.unwrap().bounds;
    for target in [back, remove] {
        assert!(
            target.size.width.0 >= 44. && target.size.height.0 >= 44.,
            "{target:?}"
        );
    }
    assert!(back.origin.x.0 + back.size.width.0 <= remove.origin.x.0);
    let db = rusqlite::Connection::open(dir.path().join("murmur.sqlite3")).unwrap();
    let second = || {
        db.query_row("SELECT json_extract(payload,'$.content.images[1].local_path') FROM editor_drafts WHERE slot=''",[],|r|r.get::<_,String>(0)).ok()
    };
    app.wait_until(
        "persisted photos",
        std::time::Duration::from_secs(4),
        |_| second().is_some(),
    )?;
    let expected = second().unwrap();
    app.press(sel::DRAFT_PHOTO_MOVE_PREV)?;
    app.press(sel::COMPOSER_SAVE)?;
    let photo_1 = sel_photo_view(1);
    let photo_2 = sel_photo_view(2);
    app.wait_for(&photo_1)?;
    let first: String = db
        .query_row(
            "SELECT local_path FROM capture_media WHERE sort_order=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(first, expected);
    let left = app.screen().layout(&photo_1)?.unwrap().bounds;
    let right = app.screen().layout(&photo_2)?.unwrap().bounds;
    assert!(
        left.size.height.0 > 80. && left.size.height.0 <= 176.,
        "{left:?}"
    );
    assert_eq!(left.size, right.size);
    assert!(left.origin.x + left.size.width < right.origin.x);
    app.press(&photo_1)?;
    app.wait_for("1 / 2")?;
    for (dx, counter) in [(-140., "2 / 2"), (140., "1 / 2")] {
        app.drag(
            sel::LIGHTBOX_PHOTO,
            nsh_core::geometry::Point {
                x: Points(dx),
                y: Points(0.),
            },
            Default::default(),
        )?;
        app.wait_for(counter)?;
    }
    Ok(())
}

#[test]
fn long_note_expands_in_place_and_search_shows_deep_match() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let original = format!("{}回到原点🌿", "散步".repeat(135));
    app.type_text(sel::COMPOSER_INPUT, &original)?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::RECORD_EXPAND)?;
    app.press(sel::RECORD_EXPAND)?;
    app.wait_for(&original)?;
    assert!(!has(&app, sel::DETAIL_HEADER));
    app.press(sel::RECORD_COLLAPSE)?;
    app.type_text(sel::SEARCH_INPUT, "回到原点")?;
    let excerpt = format!("…{}回到原点🌿", "散步".repeat(30));
    app.wait_for(&excerpt)?;
    app.press(&excerpt)?;
    app.wait_for(sel::DETAIL_EDITOR)?;
    assert_eq!(
        app.screen().input_text(sel::DETAIL_EDITOR)?,
        Some(original.as_str())
    );
    Ok(())
}

#[test]
fn export_reads_back_markdown_json_and_original_image() -> Result<(), String> {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let original = std::fs::canonicalize("assets/icons/icon.png").unwrap();
    app.drop_files(
        sel::COMPOSER_INPUT,
        vec![url::Url::from_file_path(&original).unwrap().to_string()],
    )?;
    app.wait_for(sel::DRAFT_PHOTO_REMOVE)?;
    app.type_text(sel::COMPOSER_INPUT, "🌿 这是正文")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_for(sel::PHOTO_VIEW_SINGLE)?;
    app.type_text(sel::COMPOSER_INPUT, "未提交草稿")?;
    app.press_key("mod+,")?;
    app.press(sel::SETTINGS_TAB_PRIVACY)?;
    let path = dir.path().join("backup.zip");
    app.on_pick_save_path(Some(path.clone()))?;
    app.press(sel::PRIVACY_EXPORT)?;
    app.wait_for("已导出 1 条记录")?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(archive.len(), 3);
    let mut json = String::new();
    archive
        .by_name("records.json")
        .unwrap()
        .read_to_string(&mut json)
        .unwrap();
    assert!(!json.contains("未提交草稿") && !json.contains("/Users/"));
    let records: serde_json::Value = serde_json::from_str(&json).unwrap();
    let note = &records["records"][0];
    assert_eq!(note["text"], "🌿 这是正文");
    let photo = note["media"][0]["path"].as_str().unwrap();
    let mut bytes = vec![];
    archive
        .by_name(photo)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, std::fs::read(original).unwrap());
    let mut md = String::new();
    archive
        .by_name(note["markdown"].as_str().unwrap())
        .unwrap()
        .read_to_string(&mut md)
        .unwrap();
    assert!(md.contains("🌿 这是正文") && md.contains(&format!("../{photo}")));
    app.on_pick_save_path(Some(path.clone()))?;
    app.press(sel::PRIVACY_EXPORT)?;
    app.wait_for("文件已存在，请选择新的文件名")?;
    Ok(())
}

#[cfg(target_vendor = "apple")]
#[test]
fn locked_cold_start_hides_records_and_settings_shortcut() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    app.type_text(sel::COMPOSER_INPUT, "私人记录")?;
    app.press(sel::COMPOSER_SAVE)?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text(sel::COMPOSER_INPUT) == Ok(Some(""))
    })?;
    drop(app);
    std::fs::write(dir.path().join("privacy-lock"), b"1").unwrap();
    let mut locked = start_desktop(dir.path(), false);
    locked.wait_for(sel::PRIVACY_GATE)?;
    locked.press_key("mod+,")?;
    assert!(
        !has(&locked, sel::SETTINGS_TAB_PRIVACY)
            && !locked.shows("私人记录")
            && !has(&locked, sel::COMPOSER_INPUT)
    );
    Ok(())
}

#[test]
fn resizing_with_inspector_preserves_edit_and_restores_sidebar_preference() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), true);
    app.wait_for(sel::TIMELINE_EMPTY)?;
    let field = sel::COMPOSER_INPUT;
    let edit = sel::DETAIL_EDITOR;
    app.type_text(field, "午后")?;
    app.press_key("mod+enter")?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        matches!(s.press_target("午后"), Ok(Some(_)))
    })?;
    app.type_text(field, "尚未发送")?;
    app.press("午后")?;
    app.wait_for(edit)?;
    app.type_text(edit, "散步")?;
    let draft = app.screen().input_text(edit)?.unwrap().to_owned();
    for width in [1180., 1084., 1083., 860., 859., 760., 940., 1180.] {
        app.set_viewport(Size::new(Points(width), Points(540.)))?;
        assert_eq!(app.screen().input_text(edit)?, Some(draft.as_str()));
        let inspector = app.screen().layout(edit)?.unwrap().bounds;
        assert!(inspector.origin.x.0 + inspector.size.width.0 <= width);
        if width < 860. {
            assert!(
                app.screen().layout(field)?.is_none()
                    && app.screen().layout(sel::SEARCH_INPUT)?.is_none()
            );
            assert_eq!(inspector.size.width.0, 680.);
        } else {
            assert_eq!(
                app.screen().layout(sel::SIDEBAR_COLLAPSE)?.is_some(),
                width >= 1084.,
                "width {width}"
            );
            assert_eq!(app.screen().input_text(field)?, Some("尚未发送"));
            let master = app.screen().layout(field)?.unwrap().bounds;
            assert!(master.size.width.0 >= 390., "{width}: {master:?}");
            let search = app.screen().layout(sel::SEARCH_INPUT)?.unwrap().bounds;
            assert!(
                search.origin.x.0 + search.size.width.0 <= width - 380.,
                "{width}: {search:?}"
            );
        }
    }
    app.press(sel::SIDEBAR_COLLAPSE)?;
    app.set_viewport(Size::new(Points(760.), Points(540.)))?;
    app.press(sel::DETAIL_CLOSE)?;
    app.wait_for(sel::SIDEBAR_EXPAND)?;
    assert_eq!(app.screen().input_text(field)?, Some("尚未发送"));
    for (key, target, expected) in [
        ("mod+k", sel::SEARCH_INPUT, "x"),
        ("mod+n", field, "尚未发送x"),
    ] {
        app.press("午后")?;
        app.wait_for(edit)?;
        app.press_key(key)?;
        app.wait_for(target)?;
        app.wait(std::time::Duration::from_millis(50))?;
        app.press_key("x")?;
        assert_eq!(app.screen().input_text(target)?, Some(expected));
        if key == "mod+k" {
            app.press_key("escape")?;
        }
    }
    Ok(())
}

#[test]
fn desktop_search_focus_keeps_composer_steady_and_aligns_afterthoughts() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), true);
    app.wait_for(sel::TIMELINE_EMPTY)?;

    // Guard MAC-05: 「余念」 shares the exact sidebar inset and width of primary nav rows.
    let timeline = app.screen().layout(sel::NAV_TIMELINE)?.unwrap().bounds;
    let afterthoughts = app.screen().layout(sel::NAV_AFTERTHOUGHTS)?.unwrap().bounds;
    assert!(
        (timeline.origin.x.0 - afterthoughts.origin.x.0).abs() < 0.5,
        "sidebar inset mismatch: timeline={timeline:?}, afterthoughts={afterthoughts:?}"
    );
    assert!(
        (timeline.size.width.0 - afterthoughts.size.width.0).abs() < 0.5,
        "sidebar width mismatch: timeline={timeline:?}, afterthoughts={afterthoughts:?}"
    );

    // Guard MAC-06: focusing search opens the floating shortcut overlay without shifting the composer.
    let before = app.screen().layout(sel::COMPOSER_INPUT)?.unwrap().bounds;
    app.press_key("mod+k")?;
    app.wait_for(sel::FILTER_SHORTCUT_IMAGES)?;
    let after = app.screen().layout(sel::COMPOSER_INPUT)?.unwrap().bounds;
    assert!(
        (before.origin.y.0 - after.origin.y.0).abs() < 0.5,
        "composer shifted on search focus: before={before:?}, after={after:?}"
    );

    // Guard centered empty-search CTA alignment (must stay horizontally centered, not pinned left).
    app.type_text(sel::SEARCH_INPUT, "不存在的词")?;
    app.wait_for(sel::SEARCH_EMPTY)?;
    let heading = app
        .screen()
        .layout(sel::SEARCH_EMPTY_TITLE)?
        .unwrap()
        .bounds;
    let clear = app.screen().layout(sel::SEARCH_VIEW_ALL)?.unwrap().bounds;
    let heading_cx = heading.origin.x.0 + heading.size.width.0 * 0.5;
    let clear_cx = clear.origin.x.0 + clear.size.width.0 * 0.5;
    assert!(
        (heading_cx - clear_cx).abs() < 2.0,
        "empty-search button not centered: heading={heading:?}, clear={clear:?}"
    );

    // Guard #2: desktop Afterthoughts is a peer section without a Back button bar.
    app.press(sel::NAV_AFTERTHOUGHTS)?;
    app.wait_for(sel::AFTERTHOUGHTS_EMPTY)?;
    assert!(!has(&app, sel::NAV_BACK));
    Ok(())
}

#[test]
fn desktop_english_locale_live_switch_updates_sidebar_composer_and_settings() -> Result<(), String>
{
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop_with_locale(dir.path(), false, "en-US");
    app.wait_for(sel::TIMELINE_EMPTY)?;

    assert!(app.shows("Write your first thought"));
    assert!(app.shows("Spines"));
    assert!(app.shows("Review"));
    assert!(app.shows("Afterthoughts"));
    assert!(!app.shows("en."));

    // Open desktop Settings -> Appearance -> verify Theme & Language controls and live-switch to zh.
    app.press(sel::USER_MENU)?;
    app.wait_for(sel::USER_MENU_SETTINGS)?;
    app.press(sel::USER_MENU_SETTINGS)?;
    app.wait_for(sel::SETTINGS_TAB_APPEARANCE)?;
    app.press(sel::SETTINGS_TAB_APPEARANCE)?;
    app.wait_for(sel::SETTINGS_LANG_ZH)?;
    assert!(app.shows("Theme"));
    assert!(app.shows("Language"));
    for target in [
        sel::SETTINGS_LANG_AUTO,
        sel::SETTINGS_LANG_ZH,
        sel::SETTINGS_LANG_EN,
    ] {
        let layout = app.screen().layout(target)?.unwrap();
        assert!(!layout.clipped && !layout.hidden, "{target}: {layout:?}");
    }

    app.press(sel::SETTINGS_LANG_ZH)?;
    app.wait_for("语言")?;
    assert!(app.shows("账号与同步"));
    assert!(app.shows("外观"));
    app.press(sel::SETTINGS_CLOSE)?;
    app.wait_for("写下第一个念头")?;
    assert!(app.shows("脉络"));
    assert!(app.shows("回顾"));
    assert!(app.shows("余念"));
    Ok(())
}
