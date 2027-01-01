//! Shared Rust root for the native desktop and mobile runners.
mod account;
mod export;
pub mod i18n;
mod library;
mod privacy;
mod spines;
mod store;
mod telemetry;
pub mod test_ids;
mod ui;
mod voice;

use nsh_core::desktop::{MenuRole, TitleBarOptions, TitleBarStyle, WindowAttributes};
use nsh_core::element::desktop::{
    MenuItem, current_window, on_reopen, set_application_menu, window as app_window,
};
use nsh_core::geometry::{Point, Size};
use nsh_core::platform::Os;
use nsh_core::prelude::*;
use std::sync::Arc;

/// The status bar's foreground, for every page: light system icons on a dark
/// cold start, dark ones otherwise.
pub(crate) fn status_bar() -> impl IntoReactive<StatusBarSetting> {
    || {
        let style = if dark() {
            StatusBarStyle::Light
        } else {
            StatusBarStyle::Dark
        };
        StatusBarSetting::default().foreground(style)
    }
}

/// Pass in EngineConfig.context to isolate a headless run from the device keychain and network.
pub struct LocalOnly;

/// Pass in EngineConfig.context next to [`LocalOnly`] to restore a headless run into the
/// account a test supplies. The host signs in with it as it would with a verified login.
pub struct TestAccount(pub Arc<dyn murmur_core::Remote>);

#[native_module("murmur/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

fn desktop_window_attributes() -> WindowAttributes {
    let mut title_bar = TitleBarOptions::default();
    title_bar.style = TitleBarStyle::Hidden;
    title_bar.height = Some(px(ui::theme::DESKTOP_TITLEBAR_HEIGHT));
    // Optically center macOS 14×14pt traffic lights inside the 48pt custom title bar: (48 - 14) / 2 = 17pt.
    if os() == Os::MacOs {
        title_bar.controls_offset = Some(Point::new(px(17.0), px(17.0)));
    }
    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(title_bar);
    attrs.min_size = Some(Some(Size::new(px(760.0), px(540.0))));
    attrs
}

fn install_desktop_menu(state: store::Capture) {
    if !os().is_desktop() {
        return;
    }
    effect(move || {
        // Re-install the native application menu whenever the displayed language changes.
        let _ = i18n::is_zh();
        let app_menu = MenuItem::submenu(
            "Murmur",
            [
                MenuItem::role(MenuRole::About),
                MenuItem::separator(),
                MenuItem::new(i18n::tr("menu.settings"))
                    .shortcut("mod+,")
                    .on_select(move || state.nav.settings_open.set(true)),
                MenuItem::separator(),
                MenuItem::role(MenuRole::Hide),
                MenuItem::role(MenuRole::HideOthers),
                MenuItem::role(MenuRole::ShowAll),
                MenuItem::separator(),
                MenuItem::role(MenuRole::Quit),
            ],
        );
        let file_menu = MenuItem::submenu(
            i18n::tr("menu.file"),
            [
                MenuItem::new(i18n::tr("menu.new_thought"))
                    .shortcut("mod+n")
                    .on_select(move || ui::desktop::focus_composer(state)),
                MenuItem::new(i18n::tr("menu.search_thoughts"))
                    .shortcut("mod+k")
                    .on_select(move || ui::desktop::focus_search(state)),
                MenuItem::separator(),
                MenuItem::new(i18n::tr("menu.sync_now"))
                    .shortcut("mod+r")
                    .on_select(move || {
                        if state.signed_in.get_untracked() {
                            state.sync(murmur_core::Loading::Refresh);
                        }
                    }),
                MenuItem::separator(),
                MenuItem::role(MenuRole::Close),
            ],
        );
        let edit_menu = MenuItem::submenu(
            i18n::tr("menu.edit"),
            [
                MenuItem::role(MenuRole::Undo),
                MenuItem::role(MenuRole::Redo),
                MenuItem::separator(),
                MenuItem::role(MenuRole::Cut),
                MenuItem::role(MenuRole::Copy),
                MenuItem::role(MenuRole::Paste),
                MenuItem::new(i18n::tr("menu.paste_image"))
                    .shortcut("mod+shift+v")
                    .on_select(move || {
                        if !state.privacy.locked.get_untracked()
                            && !state.nav.settings_open.get_untracked()
                            && state.nav.section.get_untracked() == store::Section::Timeline
                            && state.nav.routes.with_untracked(Vec::is_empty)
                            && state.nav.selected_record.get_untracked().is_none()
                        {
                            state.open_composer();
                            state.paste_image();
                        }
                    }),
                MenuItem::role(MenuRole::SelectAll),
            ],
        );
        let view_menu = MenuItem::submenu(
            i18n::tr("menu.view"),
            [
                MenuItem::new(i18n::tr("menu.toggle_sidebar"))
                    .shortcut("mod+\\")
                    .on_select(move || state.toggle_sidebar()),
                MenuItem::separator(),
                MenuItem::new(i18n::tr("nav.timeline"))
                    .shortcut("mod+1")
                    .on_select(move || state.select_section(store::Section::Timeline)),
                MenuItem::new(i18n::tr("nav.spines"))
                    .shortcut("mod+2")
                    .on_select(move || state.select_section(store::Section::Spines)),
                MenuItem::new(i18n::tr("nav.review"))
                    .shortcut("mod+3")
                    .on_select(move || state.select_section(store::Section::Review)),
                MenuItem::separator(),
                MenuItem::role(MenuRole::ToggleFullScreen),
            ],
        );
        let window_menu = MenuItem::submenu(
            i18n::tr("menu.window"),
            [
                MenuItem::role(MenuRole::Minimize),
                MenuItem::role(MenuRole::Zoom),
            ],
        );
        set_application_menu(Some(vec![
            app_menu,
            file_menu,
            edit_menu,
            view_menu,
            window_menu,
        ]));
    });
}

fn install_android_back_handler(state: store::Capture) {
    if os() != Os::Android {
        return;
    }
    on_back_press(move || {
        if state.nav.lightbox.with_untracked(Option::is_some) {
            state.nav.lightbox.set(None);
            return true;
        }
        if state.nav.filters_open.get_untracked() {
            state.nav.filters_open.set(false);
            return true;
        }
        if state.nav.settings_open.get_untracked() {
            state.nav.settings_open.set(false);
            return true;
        }
        if state.nav.login_prompt.with_untracked(Option::is_some) {
            state.nav.login_prompt.set(None);
            return true;
        }
        if state.nav.user_menu_open.get_untracked() {
            state.nav.user_menu_open.set(false);
            return true;
        }
        if state.voice.phase.get_untracked() != voice::Phase::Text {
            state.voice.close();
            return true;
        }
        if !state.nav.routes.with_untracked(Vec::is_empty) {
            // Let nav_stack handle its own native page pop and transition.
            return false;
        }
        if state.nav.search_open.get_untracked() {
            state.close_search();
            return true;
        }
        if state.editor.compose_open.get_untracked() {
            state.editor.compose_open.set(false);
            dismiss_keyboard();
            return true;
        }
        if state.nav.section.get_untracked() != store::Section::Timeline {
            state.nav.section.set(store::Section::Timeline);
            return true;
        }
        false
    });
}

#[component]
pub fn App() -> impl IntoElement {
    i18n::init();
    let main_open = signal(true);
    if os().is_desktop() {
        on_reopen(move || {
            main_open.set(true);
        });
    }
    app_window()
        .id("main")
        .title("Murmur")
        .default_size(Size::new(px(1180.0), px(760.0)))
        .restore_bounds(true)
        .attributes(desktop_window_attributes())
        .open(main_open)
        .on_open_change(move |e| {
            main_open.set(e.open);
        })
        .content(move || {
            let win = current_window();
            if os().is_desktop() {
                on_reopen(move || {
                    main_open.set(true);
                    win.show();
                    win.focus();
                });
            }
            let state = store::Capture::start();
            install_desktop_menu(state);
            install_android_back_handler(state);
            when(state.privacy.locked, move || privacy::gate(state)).otherwise(move || {
                when(ui::theme::is_desktop_wide, move || {
                    ui::desktop::workspace(state)
                })
                .otherwise(move || {
                    nsh_base::nav_stack()
                        .flex_1()
                        .child(
                            nsh_base::nav_page()
                                .key("timeline")
                                .header_visible(false)
                                .status_bar(status_bar())
                                .child(ui::timeline(state)),
                        )
                        .child(each(
                            state.nav.routes,
                            |route| route.serial,
                            move |route, _| ui::navigation::page(state, route.get_untracked()),
                        ))
                })
            })
        })
}
