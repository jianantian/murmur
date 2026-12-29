//! Galac-style slide-out left sidebar for Murmur (Obsidian & Silver × Liquid Glass).
use super::{account, icons, theme::*};
use crate::{
    account::Command,
    store::{Capture, Section},
};
use chrono::Local;

use nsh_base::button;
use nsh_core::prelude::*;

pub const DRAWER_WIDTH: f32 = 292.0;

fn nav_row(
    name: &'static str,
    icon: impl IntoElement,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    press_button(
        button()
            .accessibility_label(name)
            .on_press(on_press)
            .w_full()
            .h(px(46.0))
            .px_3()
            .rounded(px(14.0))
            .border_curve(BorderCurve::Continuous)
            .flex_row()
            .items_center()
            .justify_between()
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.97,
    )
    .child(
        view().flex_row().items_center().gap_3().child(icon).child(
            text(name)
                .text_size(px(15.0))
                .font_weight(FontWeight(500))
                .text_color(INK),
        ),
    )
}

pub(super) fn sidebar(state: Capture) -> impl IntoElement {
    let today = Local::now().format("%-m月%-d日").to_string();

    view()
        .w(px(DRAWER_WIDTH))
        .h_full()
        .bg(DRAWER)
        .p_safe_area()
        .child(
            // Brand header with 5-bar Murmur acoustic signature mark
            view()
                .px_5()
                .pt_4()
                .pb_5()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icons::brand_mark(24.0))
                        .child(
                            text("Murmur")
                                .text_size(px(22.0))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                        ),
                )
                .child(text(today).text_size(px(12.0)).text_color(MUTED)),
        )
        .child(
            // Navigation list with traveling Liquid Glass lens indicator (plain flex view: only 4
            // fixed items, avoids unnecessary UIScrollView layout passes on iOS drawer reveal)
            view().flex_1().px_3().child({
                let active_afterthoughts = move || {
                    state.nav.routes.with(|r| {
                        r.last()
                            .is_some_and(|t| t.page == crate::store::Page::Afterthoughts)
                    })
                };
                let lens_y = move || {
                    if active_afterthoughts() {
                        px(166.0)
                    } else {
                        match state.nav.section.get() {
                            Section::Timeline => px(0.0),
                            Section::Spines => px(50.0),
                            Section::Review => px(100.0),
                            Section::Afterthoughts => px(166.0),
                        }
                    }
                };
                view()
                    .relative()
                    .gap_1()
                    .child(glass_pill(
                        view()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(46.0))
                            .rounded(px(14.0))
                            .border_curve(BorderCurve::Continuous)
                            .translate_y(lens_y)
                            .transition_transform()
                            .duration(super::motion::standard)
                            .ease_spring(super::motion::snappy()),
                    ))
                    .child({
                        let active = move || {
                            state.nav.section.get() == Section::Timeline
                                && state.nav.routes.with(|r| r.is_empty())
                        };
                        nav_row("念念", icons::nav_murmur(active), move || {
                            state.nav.section.set(Section::Timeline);
                            state.nav.routes.set(Vec::new());
                            state.close_drawer();
                        })
                    })
                    .child({
                        let active = move || {
                            state.nav.section.get() == Section::Spines
                                && state.nav.routes.with(|r| r.is_empty())
                        };
                        nav_row("脉络", icons::nav_spines(active), move || {
                            state.close_drawer();
                            state.select_section(Section::Spines);
                        })
                    })
                    .child({
                        let active = move || {
                            state.nav.section.get() == Section::Review
                                && state.nav.routes.with(|r| r.is_empty())
                        };
                        nav_row("回顾", icons::nav_review(active), move || {
                            state.close_drawer();
                            state.select_section(Section::Review);
                        })
                    })
                    .child(view().mt_4().child(nav_row(
                        "余念",
                        icons::nav_afterthoughts(active_afterthoughts),
                        move || {
                            state.close_drawer();
                            state.toast.set(None);
                            state.open(crate::store::Page::Afterthoughts);
                        },
                    )))
            }),
        )
        .child(
            // User avatar popover (floats cleanly above the bottom footer with spring entrance)
            when(state.nav.user_menu_open, move || {
                let enter = motion().entering(super::motion::menu_swell());
                glass_panel(view().mx_3().mb_2().p_1().rounded(px(18.0)).gap_1())
                    .bind_motion(&enter)
                    .child(
                        button()
                            .accessibility_label("设置")
                            .on_press(move || {
                                state.nav.user_menu_open.set(false);
                                state.nav.drawer_open.set(false);
                                state.nav.settings_open.set(true);
                            })
                            .w_full()
                            .h(px(44.0))
                            .px_3()
                            .rounded(px(12.0))
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .active(|s| s.opacity(0.72))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                            .child(icons::settings(MUTED))
                            .child(text("设置").text_size(px(14.0)).text_color(INK)),
                    )
                    .child(view().mx_2().h(px(1.0)).bg(RULE))
                    .child(
                        when(state.signed_in, move || {
                            button()
                                .accessibility_label("退出登录")
                                .disabled(move || {
                                    state.busy.get()
                                        || state.editor.saving.get()
                                        || state.editor.has_draft()
                                })
                                .on_press(move || {
                                    state.nav.user_menu_open.set(false);
                                    state.command(Command::Logout);
                                })
                                .w_full()
                                .h(px(44.0))
                                .px_3()
                                .rounded(px(12.0))
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .active(|s| s.opacity(0.72))
                                .disabled_style(|s| s.opacity(0.45))
                                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                                .child(icons::log_out(ERROR))
                                .child(text("退出登录").text_size(px(14.0)).text_color(ERROR))
                        })
                        .otherwise(move || {
                            button()
                                .accessibility_label("登录账号")
                                .on_press(move || {
                                    state.nav.user_menu_open.set(false);
                                    state.nav.drawer_open.set(false);
                                    state.nav.settings_open.set(true);
                                })
                                .w_full()
                                .h(px(44.0))
                                .px_3()
                                .rounded(px(12.0))
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .active(|s| s.opacity(0.72))
                                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                                .child(icons::sync_orbital(INK))
                                .child(text("登录账号").text_size(px(14.0)).text_color(INK))
                        }),
                    )
            }),
        )
        .child(
            // Bottom Footer: Left User Avatar + Name (opens popover) | Right Bespoke Orbital Sync Button
            view()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(RULE)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    button()
                        .accessibility_label("用户菜单")
                        .on_press(move || state.nav.user_menu_open.update(|v| *v = !*v))
                        .flex_1()
                        .min_w_0()
                        .h(px(44.0))
                        .px_1()
                        .rounded(px(12.0))
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .active(|s| s.opacity(0.72))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .child(account::avatar(state, 32.0, 12.0))
                        .child(
                            text(move || account::name(state, "未登录"))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(14.0))
                                .font_weight(FontWeight(500))
                                .text_color(INK)
                                .truncate(),
                        ),
                ),
        )
}
