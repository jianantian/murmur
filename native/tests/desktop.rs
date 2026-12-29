//! macOS / desktop Master–Detail workbench, always-live composer, sidebar, shortcuts, and Settings tests.
use nsh_core::geometry::{Points, Size};
use nsh_core::platform::{ColorScheme, Os};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use std::path::Path;

fn start_desktop(dir: &Path, dark: bool) -> Headless {
    let mut config = EngineConfig::new(Root::of::<nsh_app_murmur::App>());
    config.context = config.context.with(nsh_app_murmur::LocalOnly);
    config.data_dir = Some(dir.to_owned());
    config.viewport = Size::new(Points(1180.0), Points(760.0));
    config.environment.os = Os::MacOs;
    config.environment.os_version = (26, 0);
    config.environment.color_scheme = if dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    Headless::start(config).unwrap()
}

#[test]
fn desktop_master_detail_live_composer_sidebar_and_shortcuts() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;

    // Persistent sidebar expanded by default on 1180×760 desktop windows
    assert!(app.shows("Murmur"));
    assert!(app.shows("脉络"));
    assert!(!app.shows("话题") && !app.shows("label:立即同步") && !app.shows("粘贴图片"));
    assert!(app.shows("回顾"));

    // Fixed sidebar toggle collapses and re-expands via button and mod+\
    app.press("label:收起侧边栏")?;
    app.wait_for("label:展开侧边栏")?;
    app.press("label:展开侧边栏")?;
    app.wait_for("label:收起侧边栏")?;
    app.press_key("mod+\\")?;
    app.wait_for("label:展开侧边栏")?;
    app.press_key("mod+\\")?;
    app.wait_for("label:收起侧边栏")?;

    // Always-live top composer: type immediately without clicking a mobile capsule first
    app.type_text("label:记录内容", "桌面端 Master-Detail 体验测试")?;
    app.press_key("mod+enter")?;
    app.wait_until(
        "saved timeline card",
        std::time::Duration::from_secs(5),
        |screen| {
            screen.input_text("label:记录内容") == Ok(Some(""))
                && matches!(
                    screen.press_target("桌面端 Master-Detail 体验测试"),
                    Ok(Some(_))
                )
        },
    )?;

    // Always-live toolbar search filters immediately (highlighting matched segment) and Escape clears
    app.type_text("label:搜索念头", "Master-Detail")?;
    app.wait_for("Master-Detail")?;
    app.press_key("escape")?;
    assert_eq!(app.screen().input_text("label:搜索念头")?, Some(""));
    app.wait_for("桌面端 Master-Detail 体验测试")?;

    app.type_text("label:搜索念头", "没有这条记录")?;
    app.wait_for("没有找到匹配的念头")?;
    assert!(!app.shows("写下第一个念头"));
    app.press("label:查看全部记录")?;
    app.wait_for("桌面端 Master-Detail 体验测试")?;

    // Clicking a thought opens the right Master-Detail Inspector while keeping the timeline visible,
    // and mod+enter saves edits directly inside the inspector.
    app.press("桌面端 Master-Detail 体验测试")?;
    app.wait_for("记录详情")?;
    assert!(app.shows("桌面端 Master-Detail 体验测试"));
    app.type_text("label:编辑记录内容", "（已更新）")?;
    app.press_key("mod+enter")?;
    app.wait_for("已存本机")?;
    app.press("label:关闭详情")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    // Guest clicking voice button opens the same shared login dialog
    app.press("label:语音")?;
    app.wait_for("请先登录")?;
    assert!(app.shows("登录后可录制语音并自动转写整理。"));
    app.press("label:稍后再说")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    // Cloud-only tabs open the single shared login dialog in guest mode without leaving 「念念」
    app.press("label:脉络")?;
    app.wait_for("请先登录")?;
    assert!(app.shows("登录后可自动梳理想法之间的脉络与演进。"));
    app.press("label:稍后再说")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.press("label:筛选记录")?;
    app.press("label:话题")?;
    app.wait_for("请先登录")?;
    assert!(app.shows("登录后可按话题浏览 AI 自动归类的想法。"));
    app.press_key("escape")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.press("label:回顾")?;
    app.wait_for("请先登录")?;
    assert!(app.shows("登录后可查看每日与每周 AI 回顾。"));
    app.press("label:去登录")?;
    app.wait_for("登录云端账号")?;
    app.press("label:完成")?;
    app.wait_for("桌面端 Master-Detail 体验测试（已更新）")?;

    app.long_press("text:桌面端 Master-Detail 体验测试（已更新）")?;
    app.press("label:删除记录")?;
    app.wait_for("已移入余念")?;
    app.wait_for("写下第一个念头")?;
    drop(app);
    let mut reopened = start_desktop(dir.path(), false);
    reopened.wait_for("写下第一个念头")?;
    assert!(!reopened.shows("桌面端 Master-Detail 体验测试（已更新）"));
    Ok(())
}

#[test]
fn desktop_two_column_settings_panel_light_and_dark() -> Result<(), String> {
    for dark in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = start_desktop(dir.path(), dark);
        app.wait_for("写下第一个念头")?;

        // Open desktop Settings via mod+,
        app.press_key("mod+,")?;
        app.wait_for("账号与同步")?;
        assert!(app.shows("语音与输入"));
        assert!(app.shows("外观"));
        assert!(app.shows("登录云端账号"));

        // Switch categories inside the two-column desktop Settings panel
        app.press("label:语音与输入")?;
        app.wait_for("实时语音转写")?;
        app.press("label:连续记录")?;
        app.wait_for("连续中")?;
        assert!(app.shows("识别语言"));

        app.press("label:外观")?;
        app.wait_for("主题")?;
        assert!(app.shows("深色"));

        // Close Settings cleanly
        app.press("label:完成")?;
        app.wait_for("写下第一个念头")?;
    }
    Ok(())
}

#[test]
fn saving_from_filtered_desktop_reveals_the_new_note() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), true);
    app.wait_for("写下第一个念头")?;
    app.type_text("label:搜索念头", "海边")?;
    app.wait_for("没有找到匹配的念头")?;
    app.type_text("label:记录内容", "今天去爬山")?;
    app.press_key("mod+enter")?;
    app.wait_until(
        "saved note visible outside composer",
        std::time::Duration::from_secs(5),
        |screen| {
            screen.input_text("label:记录内容") == Ok(Some(""))
                && matches!(screen.press_target("今天去爬山"), Ok(Some(_)))
        },
    )?;
    assert_eq!(app.screen().input_text("label:搜索念头")?, Some(""));
    Ok(())
}

#[test]
fn both_editors_preserve_unsubmitted_text_across_reopen() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    app.type_text("label:记录内容", "原始文字")?;
    app.press_key("mod+enter")?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text("label:记录内容") == Ok(Some(""))
            && matches!(s.press_target("原始文字"), Ok(Some(_)))
    })?;
    app.press("原始文字")?;
    app.wait_for("记录详情")?;
    app.type_text("label:编辑记录内容", "新增文字")?;
    app.press("label:关闭详情")?;
    app.wait_for_gone("记录详情", std::time::Duration::from_secs(2))?;
    app.press("原始文字")?;
    app.wait_for("记录详情")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some("原始文字新增文字")
    );
    app.press("label:关闭详情")?;
    app.type_text("label:记录内容", "明天继续")?;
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
    assert_eq!(app.screen().input_text("label:记录内容")?, Some("明天继续"));
    app.press("原始文字")?;
    app.wait_for("记录详情")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some("原始文字新增文字")
    );
    Ok(())
}

#[test]
fn desktop_drop_keeps_original_and_previews_saved_image() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    let file = dir.path().join("一张图片.png");
    std::fs::copy("assets/icons/icon.png", &file).unwrap();
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    app.drop_files("label:记录内容", vec![uri.clone()])?;
    app.wait_for("label:移除图片")?;
    app.press("label:移除图片")?;
    assert!(file.exists());
    app.drop_files("label:记录内容", vec![uri])?;
    app.wait_for("label:移除图片")?;
    app.press("label:保存记录")?;
    app.wait_for("label:查看图片")?;
    app.press_key("mod+k")?;
    app.wait_for("label:查看图片记录")?;
    app.press("label:查看图片记录")?;
    app.wait_for("label:清除筛选")?;
    let photo = app.screen().layout("label:查看图片")?.unwrap().bounds;
    assert!(photo.size.height.0 > 100. && photo.size.height.0 <= 280.);
    app.press("label:查看图片")?;
    app.wait_for("label:关闭图片预览")?;
    Ok(())
}

#[test]
fn calendar_and_media_combine_with_keyword_and_reset() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    app.type_text("label:记录内容", "雨后")?;
    app.press("label:保存记录")?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text("label:记录内容") == Ok(Some(""))
    })?;
    app.type_text("label:搜索念头", "雨后")?;
    app.press("label:筛选记录")?;
    app.press("label:上个月")?;
    app.press("label:下个月")?;
    let today = chrono::Local::now()
        .format("label:选择%Y-%m-%d")
        .to_string();
    assert!(!app.screen().selected(&today)?);
    app.press(&today)?;
    assert!(app.screen().selected(&today)?);
    app.press("label:筛选语音")?;
    app.press("label:应用筛选")?;
    app.wait_for("没有找到匹配的念头")?;
    app.press("label:筛选记录")?;
    assert!(app.screen().selected(&today)?);
    assert!(app.screen().selected("label:筛选语音")?);
    app.press("label:筛选全部")?;
    assert!(!app.screen().selected("label:筛选语音")?);
    assert!(app.screen().selected("label:筛选全部")?);
    app.press("label:应用筛选")?;
    app.wait_for("label:清除筛选")?;
    app.press("label:清除筛选")?;
    assert_eq!(app.screen().input_text("label:搜索念头")?, Some("雨后"));
    Ok(())
}

#[test]
fn reorder_before_save_then_swipe_photos() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    let mut urls = vec![];
    for name in ["a.png", "b.png"] {
        let file = dir.path().join(name);
        std::fs::copy("assets/icons/icon.png", &file).unwrap();
        urls.push(url::Url::from_file_path(&file).unwrap().to_string());
    }
    app.drop_files("label:记录内容", urls)?;
    app.wait_for("label:前移第 2 张图片")?;
    app.wait_for("label:移除第 1 张图片")?;
    let back = app
        .screen()
        .layout("label:前移第 2 张图片")?
        .unwrap()
        .bounds;
    let remove = app
        .screen()
        .layout("label:移除第 2 张图片")?
        .unwrap()
        .bounds;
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
    app.press("label:前移第 2 张图片")?;
    app.press("label:保存记录")?;
    app.wait_for("label:查看第 1 张图片")?;
    let first: String = db
        .query_row(
            "SELECT local_path FROM capture_media WHERE sort_order=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(first, expected);
    let left = app
        .screen()
        .layout("label:查看第 1 张图片")?
        .unwrap()
        .bounds;
    let right = app
        .screen()
        .layout("label:查看第 2 张图片")?
        .unwrap()
        .bounds;
    assert!(
        left.size.height.0 > 80. && left.size.height.0 <= 176.,
        "{left:?}"
    );
    assert_eq!(left.size, right.size);
    assert!(left.origin.x + left.size.width < right.origin.x);
    app.press("label:查看第 1 张图片")?;
    app.wait_for("1 / 2")?;
    for (dx, counter) in [(-140., "2 / 2"), (140., "1 / 2")] {
        app.drag(
            "id:lightbox-photo",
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
    app.wait_for("写下第一个念头")?;
    let original = format!("{}回到原点🌿", "散步".repeat(135));
    app.type_text("label:记录内容", &original)?;
    app.press("label:保存记录")?;
    app.wait_for("label:展开全文")?;
    app.press("label:展开全文")?;
    app.wait_for(&original)?;
    assert!(!app.shows("记录详情"));
    app.press("label:收起全文")?;
    app.type_text("label:搜索念头", "回到原点")?;
    let excerpt = format!("…{}回到原点🌿", "散步".repeat(30));
    app.wait_for(&excerpt)?;
    app.press(&excerpt)?;
    app.wait_for("label:编辑记录内容")?;
    assert_eq!(
        app.screen().input_text("label:编辑记录内容")?,
        Some(original.as_str())
    );
    Ok(())
}

#[test]
fn export_reads_back_markdown_json_and_original_image() -> Result<(), String> {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    let original = std::fs::canonicalize("assets/icons/icon.png").unwrap();
    app.drop_files(
        "label:记录内容",
        vec![url::Url::from_file_path(&original).unwrap().to_string()],
    )?;
    app.wait_for("label:移除图片")?;
    app.type_text("label:记录内容", "🌿 这是正文")?;
    app.press("label:保存记录")?;
    app.wait_for("label:查看图片")?;
    app.type_text("label:记录内容", "未提交草稿")?;
    app.press_key("mod+,")?;
    app.press("label:数据与隐私")?;
    let path = dir.path().join("backup.zip");
    app.on_pick_save_path(Some(path.clone()))?;
    app.press("label:导出记录")?;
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
    app.press("label:导出记录")?;
    app.wait_for("文件已存在，请选择新的文件名")?;
    Ok(())
}

#[cfg(target_vendor = "apple")]
#[test]
fn locked_cold_start_hides_records_and_settings_shortcut() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), false);
    app.wait_for("写下第一个念头")?;
    app.type_text("label:记录内容", "私人记录")?;
    app.press("label:保存记录")?;
    app.wait_until("saved", std::time::Duration::from_secs(5), |s| {
        s.input_text("label:记录内容") == Ok(Some(""))
    })?;
    drop(app);
    std::fs::write(dir.path().join("privacy-lock"), b"1").unwrap();
    let mut locked = start_desktop(dir.path(), false);
    locked.wait_for("念念已锁定")?;
    locked.press_key("mod+,")?;
    assert!(
        !locked.shows("数据与隐私") && !locked.shows("私人记录") && !locked.shows("label:记录内容")
    );
    Ok(())
}

#[test]
fn resizing_with_inspector_preserves_edit_and_restores_sidebar_preference() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_desktop(dir.path(), true);
    app.wait_for("写下第一个念头")?;
    let field = "label:记录内容";
    let edit = "label:编辑记录内容";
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
                    && app.screen().layout("label:搜索念头")?.is_none()
            );
            assert_eq!(inspector.size.width.0, 680.);
        } else {
            assert_eq!(
                app.screen().layout("label:收起侧边栏")?.is_some(),
                width >= 1084.,
                "width {width}"
            );
            assert_eq!(app.screen().input_text(field)?, Some("尚未发送"));
            let master = app.screen().layout(field)?.unwrap().bounds;
            assert!(master.size.width.0 >= 390., "{width}: {master:?}");
            let search = app.screen().layout("label:搜索念头")?.unwrap().bounds;
            assert!(
                search.origin.x.0 + search.size.width.0 <= width - 380.,
                "{width}: {search:?}"
            );
        }
    }
    app.press("label:收起侧边栏")?;
    app.set_viewport(Size::new(Points(760.), Points(540.)))?;
    app.press("label:关闭详情")?;
    app.wait_for("label:展开侧边栏")?;
    assert_eq!(app.screen().input_text(field)?, Some("尚未发送"));
    for (key, target, expected) in [
        ("mod+k", "label:搜索念头", "x"),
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
    app.wait_for("写下第一个念头")?;

    // Guard MAC-05: 「余念」 shares the exact sidebar inset and width of primary nav rows.
    let timeline = app.screen().layout("label:念念")?.unwrap().bounds;
    let afterthoughts = app.screen().layout("label:余念")?.unwrap().bounds;
    assert!(
        (timeline.origin.x.0 - afterthoughts.origin.x.0).abs() < 0.5,
        "sidebar inset mismatch: timeline={timeline:?}, afterthoughts={afterthoughts:?}"
    );
    assert!(
        (timeline.size.width.0 - afterthoughts.size.width.0).abs() < 0.5,
        "sidebar width mismatch: timeline={timeline:?}, afterthoughts={afterthoughts:?}"
    );

    // Guard MAC-06: focusing search opens the floating shortcut overlay without shifting the composer.
    let before = app.screen().layout("label:记录内容")?.unwrap().bounds;
    app.press_key("mod+k")?;
    app.wait_for("label:查看图片记录")?;
    let after = app.screen().layout("label:记录内容")?.unwrap().bounds;
    assert!(
        (before.origin.y.0 - after.origin.y.0).abs() < 0.5,
        "composer shifted on search focus: before={before:?}, after={after:?}"
    );

    // Guard centered empty-search CTA alignment (must stay horizontally centered, not pinned left).
    app.type_text("label:搜索念头", "不存在的词")?;
    app.wait_for("没有找到匹配的念头")?;
    let heading = app.screen().layout("没有找到匹配的念头")?.unwrap().bounds;
    let clear = app.screen().layout("label:查看全部记录")?.unwrap().bounds;
    let heading_cx = heading.origin.x.0 + heading.size.width.0 * 0.5;
    let clear_cx = clear.origin.x.0 + clear.size.width.0 * 0.5;
    assert!(
        (heading_cx - clear_cx).abs() < 2.0,
        "empty-search button not centered: heading={heading:?}, clear={clear:?}"
    );

    // Guard #2: desktop Afterthoughts is a peer section without a Back button bar.
    app.press("label:余念")?;
    app.wait_for("这里没有遗落的念头")?;
    assert!(!app.shows("label:返回"));
    Ok(())
}
