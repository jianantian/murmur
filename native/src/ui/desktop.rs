//! Native macOS / desktop Master–Detail Workbench (Obsidian & Silver).
//! - 224pt native macOS `Backdrop::Sidebar` chrome flush against opaque `PAPER` canvas
//! - Single fixed sidebar toggle anchored next to macOS traffic lights (never moves)
//! - Always-live top-of-stream quick capture box (zero "tap pill to open" mobile friction)
//! - Always-live toolbar search input (`⌘K` focuses directly, `Esc` clears)
//! - True Master–Detail right Inspector pane (`380pt`) when inspecting/editing a thought
use super::{
    account, card_context_popover, day, friendly_day_parts, glass_back, highlighted_text, icons,
    library, settings,
    spines::{detail, overview, source},
    theme::*,
    voice,
};
use crate::{
    account::Command,
    spines::{Detail, Excerpt},
    store::{Capture, Page, Route, Section},
};
use chrono::Local;
use murmur_core::Loading;
use nsh_base::{button, input};
use nsh_core::element::desktop::title_bar;
use nsh_core::prelude::*;

pub const DESKTOP_SIDEBAR_WIDTH: f32 = 224.0;
pub const DESKTOP_INSPECTOR_WIDTH: f32 = 380.0;

// Keep room for the search capsule, filter and native title-bar controls.
const MIN_MASTER: f32 = 480.0;

pub(crate) fn constrained_inspector(state: Capture) -> bool {
    state.nav.selected_record.get().is_some()
        && state.nav.section.get() == Section::Timeline
        && state.nav.routes.with(Vec::is_empty)
        && window().width < px(MIN_MASTER + DESKTOP_INSPECTOR_WIDTH + DESKTOP_SIDEBAR_WIDTH)
}

fn detail_only(state: Capture) -> bool {
    constrained_inspector(state) && window().width < px(MIN_MASTER + DESKTOP_INSPECTOR_WIDTH)
}

fn sidebar_visible(state: Capture) -> bool {
    state.nav.sidebar_open.get() && !constrained_inspector(state)
}

pub(crate) fn focus_search(state: Capture) {
    if state.nav.section.get_untracked() != Section::Timeline
        || !state.nav.routes.with_untracked(|r| r.is_empty())
    {
        state.select_section(Section::Timeline);
    }
    if detail_only(state) {
        state.nav.selected_record.set(None);
    }
    focus_after_mount(state.nav.search_field);
}

pub(crate) fn focus_composer(state: Capture) {
    if state.nav.section.get_untracked() != Section::Timeline
        || !state.nav.routes.with_untracked(|r| r.is_empty())
    {
        state.select_section(Section::Timeline);
    }
    state.nav.selected_record.set(None);
    focus_after_mount(state.editor.field);
}

// The compact inspector temporarily unmounts both toolbar and composer.
fn focus_after_mount(field: ElementRef) {
    spawn(async move {
        let _ = next_frame().await;
        field.focus();
    });
}

fn toggle_left_inset() -> Points {
    let inset = title_bar().left;
    if inset > px(0.0) {
        inset + px(10.0)
    } else {
        px(16.0)
    }
}

fn desktop_icon_button(
    id: &'static str,
    name_key: &'static str,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
    icon: impl IntoElement,
) -> impl IntoElement {
    view().window_drag(false).child(
        button()
            .test_id(id)
            .accessibility_label(crate::i18n::a11y(name_key))
            .disabled(disabled)
            .on_press(on_press)
            .w(px(32.0))
            .h(px(32.0))
            .rounded_full()
            .border_curve(BorderCurve::Circular)
            .items_center()
            .justify_center()
            .transition_colors()
            .duration(super::motion::instant)
            .hover(|s| s.bg(hover_wash()))
            .active(|s| s.bg(active_wash()))
            .disabled_style(|s| s.opacity(0.4))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .child(icon),
    )
}

fn sidebar_nav_row(
    id: &'static str,
    name_key: &'static str,
    active: impl Fn() -> bool + Copy + 'static,
    icon: impl IntoElement,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    press_button(
        button()
            .test_id(id)
            .accessibility_label(crate::i18n::a11y(name_key))
            .on_press(on_press)
            .w_full()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .border_curve(BorderCurve::Continuous)
            .flex_row()
            .items_center()
            .justify_between()
            .hover(move |s| if active() { s } else { s.bg(hover_wash()) })
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.97,
    )
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(9.0))
            .child(icon)
            .child(
                text(crate::i18n::s(name_key))
                    .text_size(px(13.5))
                    .font_weight(FontWeight(500))
                    .text_color(move || if active() { INK } else { MUTED }),
            ),
    )
}

fn desktop_sidebar(state: Capture) -> impl IntoElement {
    let today = move || crate::i18n::fmt_month_day(Local::now().date_naive());

    sidebar_chrome(view().w(px(DESKTOP_SIDEBAR_WIDTH)).h_full())
        // 48pt draggable top strip (traffic lights + fixed overlay toggle live here)
        .child(view().h(px(DESKTOP_TITLEBAR_HEIGHT)).window_drag(true))
        // Compact brand row (16px padding, 2x intra-group breathing below)
        .child(
            view()
                .px_4()
                .pt_1()
                .pb_4()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icons::brand_mark(20.0))
                        .child(
                            text("Murmur")
                                .text_size(px(15.5))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                        ),
                )
                .child(text(today).text_size(px(12.0)).text_color(MUTED)),
        )
        // Primary navigation list with traveling Liquid Glass lens (GlassTabs / GlassLens pattern)
        .child(scroll().flex_1().px_3().child({
            let lens_y = move || {
                let is_afterthoughts_route = state.nav.routes.with(|r| {
                    r.last()
                        .is_some_and(|t| t.page == crate::store::Page::Afterthoughts)
                });
                if is_afterthoughts_route {
                    return Some(124.0_f32);
                }
                if !state.nav.routes.with(|r| r.is_empty()) {
                    return None;
                }
                Some(match state.nav.section.get() {
                    Section::Timeline => 0.0,
                    Section::Spines => 36.0,
                    Section::Review => 72.0,
                    Section::Afterthoughts => 124.0,
                })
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
                        .h(px(32.0))
                        .rounded(px(9.0))
                        .opacity(move || if lens_y().is_some() { 1.0_f32 } else { 0.0_f32 })
                        .translate_y(move || px(lens_y().unwrap_or(0.0)))
                        .transition_transform()
                        .duration(super::motion::standard)
                        .ease_spring(super::motion::snappy()),
                ))
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Timeline
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    sidebar_nav_row(
                        crate::test_ids::NAV_TIMELINE,
                        "nav.timeline",
                        active,
                        icons::nav_murmur(active),
                        move || state.select_section(Section::Timeline),
                    )
                })
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Spines
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    sidebar_nav_row(
                        crate::test_ids::NAV_SPINES,
                        "nav.spines",
                        active,
                        icons::nav_spines(active),
                        move || state.select_section(Section::Spines),
                    )
                })
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Review
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    sidebar_nav_row(
                        crate::test_ids::NAV_REVIEW,
                        "nav.review",
                        active,
                        icons::nav_review(active),
                        move || state.select_section(Section::Review),
                    )
                })
                .child(view().mt_4().child({
                    let active = move || {
                        (state.nav.section.get() == Section::Afterthoughts
                            && state.nav.routes.with(|r| r.is_empty()))
                            || state.nav.routes.with(|r| {
                                r.last()
                                    .is_some_and(|t| t.page == crate::store::Page::Afterthoughts)
                            })
                    };
                    sidebar_nav_row(
                        crate::test_ids::NAV_AFTERTHOUGHTS,
                        "nav.afterthoughts",
                        active,
                        icons::nav_afterthoughts(active),
                        move || {
                            state.toast.set(None);
                            state.select_section(Section::Afterthoughts);
                        },
                    )
                }))
        }))
        // Floating user menu above footer
        .child(when(state.nav.user_menu_open, move || {
            let enter = motion().entering(super::motion::menu_swell());
            glass_panel(
                view()
                    .mx(px(10.0))
                    .mb_2()
                    .p_1()
                    .rounded(menu_radius)
                    .gap_1(),
            )
            .bind_motion(&enter)
            .child(
                button()
                    .test_id(crate::test_ids::USER_MENU_SETTINGS)
                    .accessibility_label(crate::i18n::a11y("nav.settings"))
                    .on_press(move || {
                        state.nav.user_menu_open.set(false);
                        state.nav.settings_open.set(true);
                    })
                    .w_full()
                    .h(px(32.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .hover(|s| s.bg(hover_wash()))
                    .active(|s| s.bg(active_wash()))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icons::settings(MUTED))
                            .child(
                                text(crate::i18n::s("nav.settings"))
                                    .text_size(px(13.0))
                                    .text_color(INK),
                            ),
                    )
                    .child(text("⌘,").text_size(px(11.5)).text_color(MUTED)),
            )
            .child(view().mx_2().h(px(1.0)).bg(RULE))
            .child(
                when(state.signed_in, move || {
                    button()
                        .test_id(crate::test_ids::USER_MENU_LOGOUT)
                        .accessibility_label(crate::i18n::a11y("nav.sign_out"))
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
                        .h(px(32.0))
                        .px(px(9.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .hover(|s| s.bg(ERROR_SOFT))
                        .disabled_style(|s| s.opacity(0.45))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .child(icons::log_out(ERROR))
                        .child(
                            text(crate::i18n::s("nav.sign_out"))
                                .text_size(px(13.0))
                                .text_color(ERROR),
                        )
                })
                .otherwise(move || {
                    button()
                        .test_id(crate::test_ids::USER_MENU_LOGIN)
                        .accessibility_label(crate::i18n::a11y("nav.sign_in"))
                        .on_press(move || {
                            state.nav.user_menu_open.set(false);
                            state.nav.settings_open.set(true);
                        })
                        .w_full()
                        .h(px(32.0))
                        .px(px(9.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .hover(|s| s.bg(hover_wash()))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .child(icons::sync_orbital(INK))
                        .child(
                            text(crate::i18n::s("nav.sign_in"))
                                .text_size(px(13.0))
                                .text_color(INK),
                        )
                }),
            )
        }))
        // Bottom anchored footer: strictly 32pt user trigger + 32pt sync button
        .child(
            view()
                .px_3()
                .py_3()
                .border_t_1()
                .border_color(RULE)
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    button()
                        .test_id(crate::test_ids::USER_MENU)
                        .accessibility_label(crate::i18n::a11y("nav.user_menu"))
                        .on_press(move || state.nav.user_menu_open.update(|v| *v = !*v))
                        .flex_1()
                        .min_w_0()
                        .h(px(32.0))
                        .px_2()
                        .rounded(px(8.0))
                        .border_curve(BorderCurve::Continuous)
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .transition_colors()
                        .duration(super::motion::instant)
                        .hover(|s| s.bg(hover_wash()))
                        .active(|s| s.bg(active_wash()))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .child(account::avatar(state, 22.0, 10.5))
                        .child(
                            text(move || account::name(state, "account.not_signed_in"))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight(500))
                                .text_color(INK)
                                .truncate(),
                        ),
                ),
        )
}

fn desktop_toolbar(state: Capture) -> impl IntoElement {
    let search_focused = signal(false);
    let section_title = move || {
        crate::i18n::tr(match state.nav.section.get() {
            Section::Timeline => "nav.timeline",
            Section::Spines => "nav.spines",
            Section::Review => "nav.review",
            Section::Afterthoughts => "nav.afterthoughts",
        })
    };

    let toolbar = view()
        .h(px(DESKTOP_TITLEBAR_HEIGHT))
        .window_drag(true)
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .pl(move || {
            if sidebar_visible(state) {
                px(24.0)
            } else {
                // Smoothly clear traffic lights + fixed 32pt sidebar toggle button
                toggle_left_inset() + px(44.0)
            }
        })
        .pr_5()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                // On 「念念」, the workspace itself is self-evident; only show a title for secondary sections when the sidebar is collapsed.
                .child(when(
                    move || !sidebar_visible(state) && state.nav.section.get() != Section::Timeline,
                    move || {
                        text(section_title)
                            .text_size(px(14.5))
                            .font_weight(FontWeight(600))
                            .text_color(INK)
                    },
                )),
        )
        // Always-live 32pt glass-capsule toolbar search field (strict 32pt row alignment)
        .child(when(
            move || state.nav.section.get() == Section::Timeline,
            move || {
                view()
                    .window_drag(false)
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(super::filters::open_desktop(state))
                    .child(
                        glass_pill(
                            view()
                                .w(move || {
                                    if search_focused.get() {
                                        px(236.0)
                                    } else {
                                        px(210.0)
                                    }
                                })
                                .h(px(32.0))
                                .px_3()
                                .rounded_full()
                                .border_1()
                                .border_color(move || {
                                    if search_focused.get() {
                                        RING
                                    } else {
                                        glass_hairline()
                                    }
                                })
                                .transition_all()
                                .duration(super::motion::standard)
                                .ease_spring(super::motion::snappy())
                                .flex_row()
                                .items_center()
                                .gap_2(),
                        )
                        .child(icons::search(MUTED))
                        .child(
                            input()
                                .test_id(crate::test_ids::SEARCH_INPUT)
                                .element_ref(&state.nav.search_field)
                                .label(crate::i18n::s("search.label"))
                                .placeholder(crate::i18n::s("search.placeholder_desktop"))
                                .placeholder_color(|| color(MUTED))
                                .caret_color(|| color(ACCENT))
                                .text_color(INK)
                                .text_size(px(13.0))
                                .flex_1()
                                .min_w_0()
                                .value(move || state.nav.search_query.get())
                                .on_change(move |s: &str| state.nav.search_query.set(s.to_owned()))
                                .on_focus(move || search_focused.set(true))
                                .on_blur(move || search_focused.set(false)),
                        )
                        .child(when(
                            move || state.nav.search_query.with(|s| !s.is_empty()),
                            move || {
                                button()
                                    .test_id(crate::test_ids::SEARCH_CLEAR)
                                    .accessibility_label(crate::i18n::a11y("search.clear"))
                                    .on_press(move || state.clear_search_query())
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(hover_wash()))
                                    .child(icons::close(MUTED))
                            },
                        )),
                    )
            },
        ));
    view().relative().z_index(20).child(toolbar).child(when(
        move || {
            search_focused.get()
                && state.nav.section.get() == Section::Timeline
                && super::filters::shortcut_mode(state)
        },
        move || {
            view()
                .absolute()
                .top(px(DESKTOP_TITLEBAR_HEIGHT - 2.0))
                .right(px(20.0))
                .z_index(30)
                .child(super::filters::shortcuts(state, true))
        },
    ))
}

/// Always-live top-of-stream desktop capture card (zero extra click to start typing).
fn desktop_live_composer(state: Capture) -> impl IntoElement {
    let focused = signal(false);
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            // Only submit the top composer when not editing inside the detail inspector or a pushed page.
            if state.nav.selected_record.get_untracked().is_none()
                && state.nav.routes.with_untracked(|r| r.is_empty())
            {
                state.submit();
            }
        },
    );

    view().px_6().pt_5().pb_2().child(
        when(
            move || state.voice.phase.get() != crate::voice::Phase::Text,
            move || {
                let enter = motion().entering(surface_enter());
                view()
                    .w_full()
                    .bind_motion(&enter)
                    .child(voice::controls(state.voice))
            },
        )
        .otherwise(move || {
            view()
                .w_full()
                .p_4()
                .rounded(px(16.0))
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(move || if focused.get() { RING } else { RULE })
                .gap_3()
                .on_file_drop(move |event: &FileDropEvent| state.drop_images(event))
                .child(super::media::draft_strip(state))
                .child(
                    input()
                        .test_id(crate::test_ids::COMPOSER_INPUT)
                        .element_ref(&state.editor.field)
                        .multiline(true)
                        .readonly(move || {
                            !state.ready.get() && !state.editor.failed.get() || state.busy.get()
                        })
                        .max_length(5000)
                        .label(crate::i18n::s("capture.composer_label"))
                        .placeholder(crate::i18n::s("capture.desktop_placeholder"))
                        .placeholder_color(|| color(MUTED))
                        .caret_color(|| color(ACCENT))
                        .text_color(INK)
                        .text_size(px(14.5))
                        .min_h(px(64.0))
                        .max_h(move || px((window().height.0 * 0.22).min(180.0)))
                        .value(move || state.editor.draft.get())
                        .on_change(move |s: &str| state.editor.set_text(s.to_owned()))
                        .on_focus(move || focused.set(true))
                        .on_blur(move || focused.set(false))
                        .on_composition_change(move |c: &Composition| {
                            state.editor.composing.set(c.composing)
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .pt(px(2.0))
                        .child(
                            text(move || {
                                if state.editor.failed.get() {
                                    if state.ready.get() {
                                        crate::i18n::tr("capture.save_failed")
                                    } else {
                                        crate::i18n::tr("capture.storage_open_failed")
                                    }
                                } else {
                                    let count = state.editor.draft.with(|s| s.chars().count());
                                    if count >= 4500 {
                                        format!("{count} / 5000")
                                    } else {
                                        String::new()
                                    }
                                }
                            })
                            .text_size(px(12.0))
                            .text_color(move || {
                                if state.editor.failed.get() {
                                    ERROR
                                } else {
                                    MUTED
                                }
                            }),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    // 32pt Liquid Glass photo orb (visually paired with 32pt voice orb & send capsule)
                                    glass_pill(press_button(
                                        button()
                                            .test_id(crate::test_ids::CAPTURE_PHOTO)
                                            .accessibility_label(crate::i18n::a11y(
                                                "capture.add_photo",
                                            ))
                                            .disabled(move || state.image_busy())
                                            .on_press(move || state.pick_draft_images())
                                            .w(px(32.0))
                                            .h(px(32.0))
                                            .rounded_full()
                                            .border_curve(BorderCurve::Circular)
                                            .border_1()
                                            .border_color(glass_hairline)
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.bg(hover_wash()))
                                            .disabled_style(|s| s.opacity(0.35))
                                            .focus_visible(|s| {
                                                s.outline(px(2.0)).outline_color(RING)
                                            }),
                                        0.93,
                                    ))
                                    .child(icons::photo(INK)),
                                )
                                .child(when(state.editor.continuous, move || {
                                    super::continuous(state)
                                }))
                                .child(
                                    // 32pt Voice capture orb (Editorial Vermilion tinted glass control)
                                    press_button(
                                        button()
                                            .test_id(crate::test_ids::CAPTURE_VOICE)
                                            .accessibility_label(crate::i18n::a11y("capture.voice"))
                                            .disabled(move || {
                                                state.busy.get()
                                                    || state.waiting.get()
                                                    || !state.ready.get()
                                                    || state.editor.saving.get()
                                            })
                                            .on_press(move || state.voice.open(state))
                                            .w(px(32.0))
                                            .h(px(32.0))
                                            .rounded_full()
                                            .border_curve(BorderCurve::Circular)
                                            .bg(ERROR)
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.opacity(0.88))
                                            .disabled_style(|s| s.opacity(0.35))
                                            .focus_visible(|s| {
                                                s.outline(px(2.0)).outline_color(RING)
                                            }),
                                        0.93,
                                    )
                                    .child(icons::mic(15.0, ON_ERROR)),
                                )
                                .child(
                                    // 32pt Emerald Send CTA capsule (paired opposite Vermilion mic orb)
                                    press_button(
                                        button()
                                            .test_id(crate::test_ids::COMPOSER_SAVE)
                                            .accessibility_label(crate::i18n::a11y(
                                                "capture.save_record",
                                            ))
                                            .disabled(move || state.disabled())
                                            .on_press(move || state.submit())
                                            .h(px(32.0))
                                            .px_4()
                                            .rounded_full()
                                            .border_curve(BorderCurve::Circular)
                                            .bg(SEND)
                                            .hover(|s| s.opacity(0.92))
                                            .disabled_style(|s| s.opacity(0.32))
                                            .focus_visible(|s| {
                                                s.outline(px(2.0)).outline_color(RING)
                                            })
                                            .items_center()
                                            .justify_center(),
                                        0.96,
                                    )
                                    .child(
                                        text(crate::i18n::s("capture.record_cta"))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight(500))
                                            .text_color(ON_SEND),
                                    ),
                                ),
                        ),
                )
        }),
    )
}

/// Desktop-proportioned virtualized timeline stream with selection state for Master–Detail.
fn desktop_feed(
    indices: Memo<Vec<usize>>,
    state: Capture,
    card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>>,
) -> nsh_core::element::List {
    list(
        move || indices.with(|v| v.len()),
        move |at| {
            let row = computed(move || {
                let pos = at.index();
                let list_idx = indices.with(|v| v.get(pos).copied())?;
                let prev_idx = pos
                    .checked_sub(1)
                    .and_then(|p| indices.with(|v| v.get(p).copied()));
                state.snapshot.with(|s| {
                    let entry = s.entries.get(list_idx)?;
                    let date = day(entry.created_ms);
                    let start = match prev_idx.and_then(|pi| s.entries.get(pi)) {
                        None => true,
                        Some(prev) => day(prev.created_ms).date_naive() != date.date_naive(),
                    };
                    let metadata = crate::library::display_fragment(entry).cloned();
                    let enriching = !entry.sync.needs_attention()
                        && (matches!(entry.sync, murmur_core::SyncState::Pending(_))
                            || metadata.as_ref().is_some_and(|f| {
                                f.enrichment_status == murmur_core::Enrichment::Pending
                            }));
                    Some((
                        start,
                        date,
                        entry.text.clone(),
                        entry.input_type == "voice",
                        metadata,
                        enriching,
                        entry.local_id,
                        crate::library::sync_label(entry),
                        entry.media.clone(),
                    ))
                })
            });
            let card_ref = element_ref();
            let is_selected = move || {
                row.with(|r| r.as_ref().map(|x| x.6)).is_some_and(|id| {
                    state.nav.selected_record.get() == Some(id)
                        || state.nav.located.get() == Some(id)
                })
            };
            let select_card = move || {
                if let Some(local_id) = row.with_untracked(|r| r.as_ref().map(|x| x.6)) {
                    state.nav.selected_record.set(Some(local_id));
                }
            };
            let open_menu = move || {
                // A conflict card hides the cloud text. Show both versions before allowing deletion.
                if row.with_untracked(|r| r.as_ref().is_some_and(|r| r.7.is_some())) {
                    select_card();
                    return;
                }
                if let Some(local_id) = row.with_untracked(|r| r.as_ref().map(|r| r.6))
                    && let Some(target) = crate::library::DeleteTarget::capture(state, local_id)
                {
                    card_menu.set(Some((target, card_ref)));
                }
            };
            let title = move || {
                row.with(|r| {
                    let row = r.as_ref()?;
                    let title = &row.4.as_ref()?.title;
                    (!title.is_empty() && title != &row.2).then(|| title.clone())
                })
            };
            let tags = move || {
                row.with(|r| {
                    r.as_ref()
                        .and_then(|r| r.4.as_ref())
                        .map(|f| library::tags(&f.tags))
                        .unwrap_or_default()
                })
            };

            view()
                .px_6()
                .child(when(
                    move || row.with(|r| r.as_ref().is_some_and(|r| r.0)),
                    move || {
                        view()
                            .pt_4()
                            .pb_2()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| friendly_day_parts(r.1).0)
                                            .unwrap_or_default()
                                    })
                                })
                                .font_family(editorial_serif())
                                .text_size(px(17.0))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                            )
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| friendly_day_parts(r.1).1)
                                            .unwrap_or_default()
                                    })
                                })
                                .text_size(px(12.0))
                                .text_color(MUTED),
                            )
                            .child(view().flex_1().h(px(1.0)).bg(RULE).opacity(0.65))
                    },
                ))
                .child(
                    press_view(
                        view()
                            .element_ref(&card_ref)
                            .on_press(select_card)
                            .on_long_press(open_menu)
                            .relative()
                            .overflow_hidden()
                            .w_full()
                            .mb_3()
                            .p_4()
                            .gap_2()
                            .rounded(px(16.0))
                            .border_curve(BorderCurve::Continuous)
                            .bg(move || if is_selected() { CARD_HOVER } else { SURFACE })
                            .border_1()
                            .border_color(move || if is_selected() { RING } else { RULE })
                            .hover(|s| s.bg(CARD_HOVER).border_color(RING)),
                        0.992,
                    )
                    .child(super::shaders::border_beam_overlay(
                        16.0,
                        0.38,
                        move || {
                            state.signed_in.get() && row.with(|r| r.as_ref().is_some_and(|r| r.5))
                        },
                        false,
                    ))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| r.1.format("%H:%M").to_string())
                                            .unwrap_or_default()
                                    })
                                })
                                .text_size(px(12.0))
                                .text_color(MUTED),
                            )
                            .child(when(
                                move || row.with(|r| r.as_ref().is_some_and(|r| r.7.is_some())),
                                move || {
                                    text(move || {
                                        row.with(|r| r.as_ref().and_then(|r| r.7))
                                            .map(crate::i18n::tr)
                                            .unwrap_or_default()
                                    })
                                    .text_size(px(12.0))
                                    .text_color(ERROR)
                                },
                            ))
                            .child(when(
                                move || row.with(|r| r.as_ref().is_some_and(|r| r.3)),
                                || icons::voice_mini(ERROR),
                            )),
                    )
                    .child(when(
                        move || title().is_some(),
                        move || {
                            highlighted_text(
                                move || title().unwrap_or_default(),
                                state.nav.search_query,
                                14.5,
                                Some(FontWeight(600)),
                                INK,
                                1.4,
                            )
                        },
                    ))
                    .child(super::note_body(
                        move || row.with(|r| r.as_ref().map(|r| r.2.clone()).unwrap_or_default()),
                        state.nav.search_query,
                    ))
                    .child(when(
                        move || row.with(|r| r.as_ref().is_some_and(|r| !r.8.is_empty())),
                        move || {
                            super::media::card_media_grid(
                                state,
                                row.with(|r| r.as_ref().map(|r| r.8.clone()).unwrap_or_default()),
                            )
                        },
                    ))
                    .child(
                        when(
                            move || !tags().is_empty(),
                            move || {
                                highlighted_text(
                                    tags,
                                    state.nav.search_query,
                                    12.0,
                                    None,
                                    MUTED,
                                    1.4,
                                )
                            },
                        )
                        .otherwise(move || {
                            when(
                                move || {
                                    state.signed_in.get()
                                        && row.with(|r| r.as_ref().is_some_and(|r| r.5))
                                },
                                || {
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .pt(px(2.0))
                                        .opacity(0.55)
                                        .child(icons::sparkle(MUTED))
                                        .child(
                                            view()
                                                .w(px(40.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(ACCENT_SOFT),
                                        )
                                        .child(
                                            view()
                                                .w(px(28.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(ACCENT_SOFT),
                                        )
                                },
                            )
                        }),
                    ),
                )
        },
    )
    .key_at(move |i| {
        indices.with(|v| v.get(i).copied()).and_then(|idx| {
            state
                .snapshot
                .with(|s| s.entries.get(idx).map(|e| e.local_id))
        })
    })
    .header(view().child(super::search_scope(state)))
    .footer(account::more(state))
    .on_load_more(move || {
        if state
            .snapshot
            .with_untracked(|s| s.has_more && s.page_error.is_none())
        {
            state.sync(murmur_core::Loading::More)
        }
    })
    .estimated_item_size(px(108.0))
    .element_ref(&state.nav.list)
    .flex_1()
}

/// Right-hand Master–Detail Inspector pane for the selected thought.
fn record_inspector(state: Capture, local_id: murmur_core::Uuid) -> impl IntoElement {
    view()
        .w(move || {
            if detail_only(state) {
                window().width
            } else {
                px(DESKTOP_INSPECTOR_WIDTH)
            }
        })
        .h_full()
        .bg(SURFACE)
        .border_l_1()
        .border_color(RULE)
        .child(
            view()
                .h(px(DESKTOP_TITLEBAR_HEIGHT))
                .window_drag(true)
                .pr_4()
                .pl(move || {
                    if detail_only(state) {
                        toggle_left_inset()
                    } else {
                        px(16.0)
                    }
                })
                .border_b_1()
                .border_color(RULE)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(crate::i18n::s("detail.header"))
                        .test_id(crate::test_ids::DETAIL_HEADER)
                        .text_size(px(13.5))
                        .font_weight(FontWeight(600))
                        .text_color(INK),
                )
                .child(desktop_icon_button(
                    crate::test_ids::DETAIL_CLOSE,
                    "detail.close",
                    || false,
                    move || state.nav.selected_record.set(None),
                    icons::close(MUTED),
                )),
        )
        .child(
            view()
                .flex_1()
                .min_w_0()
                .child(library::record(state, 0, local_id, false)),
        )
}

fn detail_view(state: Capture, route: Route) -> impl IntoElement {
    let serial = route.serial;
    let (title, content): (Reactive<SharedString>, AnyElement) = match &route.page {
        Page::Record { local_id, confirm } => (
            crate::i18n::reactive("nav.record"),
            library::record(state, serial, *local_id, *confirm).into_element(),
        ),
        Page::Topics => (crate::i18n::reactive("nav.topics"), library::threads(state)),
        Page::Thread(id) => (
            crate::i18n::reactive("nav.topic_detail"),
            library::thread(state, id).into_element(),
        ),
        Page::Afterthoughts => (
            crate::i18n::reactive("nav.afterthoughts"),
            super::afterthoughts::page(state).into_element(),
        ),
        Page::Spine(id) => {
            let d = Detail::new(state, id);
            let title = Reactive::Bound(std::rc::Rc::new(move || -> SharedString {
                d.spine
                    .with(|s| s.as_ref().as_ref().map(|x| x.spine.title.clone()))
                    .unwrap_or_else(|| crate::i18n::tr("nav.spines"))
                    .into()
            }));
            (title, detail::content(state, serial, d).into_element())
        }
        Page::Source(evidence) => (
            crate::i18n::reactive("nav.full_record"),
            source::content(state, Excerpt::new(state, evidence)).into_element(),
        ),
    };

    view()
        .flex_1()
        .min_w_0()
        .bg(PAPER)
        .child(
            view()
                .h(px(DESKTOP_TITLEBAR_HEIGHT))
                .window_drag(true)
                .border_b_1()
                .border_color(RULE)
                .flex_row()
                .items_center()
                .justify_between()
                .pl(move || {
                    if sidebar_visible(state) {
                        px(20.0)
                    } else {
                        toggle_left_inset() + px(40.0)
                    }
                })
                .pr(px(20.0))
                .child(
                    view()
                        .window_drag(false)
                        .child(glass_back(move || state.leave(serial))),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w_0()
                        .text_center()
                        .truncate()
                        .text_size(px(14.5))
                        .font_weight(FontWeight(600))
                        .text_color(INK),
                )
                .child(view().w(px(64.0))),
        )
        .child(view().flex_1().min_w_0().child(content))
}

fn timeline_master(
    state: Capture,
    card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>>,
) -> impl IntoElement {
    view().flex_1().min_w_0().items_center().child(
        view()
            .w_full()
            .max_w(px(720.0))
            .flex_1()
            .child(desktop_live_composer(state))
            .child(super::filters::summary(state))
            .child(super::timeline_results(state, move |indices| {
                desktop_feed(indices, state, card_menu)
            })),
    )
}

/// Primary macOS / desktop Master–Detail workbench.
pub fn workspace(state: Capture) -> impl IntoElement {
    let card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>> = signal(None);

    // Clear inspector automatically if the selected record was deleted.
    effect(move || {
        if let Some(id) = state.nav.selected_record.get() {
            let exists = state
                .snapshot
                .with(|s| s.entries.iter().any(|e| e.local_id == id));
            if !exists {
                state.nav.selected_record.set(None);
            }
        }
    });

    // Desktop keyboard shortcuts
    on_key_with(
        "mod+\\",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.toggle_sidebar(),
    );
    on_key_with(
        "mod+k",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| focus_search(state),
    );
    on_key_with(
        "mod+n",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| focus_composer(state),
    );
    on_key_with(
        "mod+,",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.nav.settings_open.set(true),
    );
    on_key_with(
        "mod+1",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.select_section(Section::Timeline),
    );
    on_key_with(
        "mod+2",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.select_section(Section::Spines),
    );
    on_key_with(
        "mod+3",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.select_section(Section::Review),
    );
    on_key_with(
        "mod+r",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if state.signed_in.get_untracked() {
                state.sync(Loading::Refresh);
            }
        },
    );
    on_key_with(
        "escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if state.nav.login_prompt.with_untracked(Option::is_some) {
                state.nav.login_prompt.set(None);
            } else if state.nav.filters_open.get_untracked() {
                state.nav.filters_open.set(false);
            } else if state.searching() {
                state.close_search();
            } else if state.nav.user_menu_open.get_untracked() {
                state.nav.user_menu_open.set(false);
            } else if state.nav.selected_record.get_untracked().is_some() {
                state.nav.selected_record.set(None);
            } else if let Some(top) = state
                .nav
                .routes
                .with_untracked(|r| r.last().map(|x| x.serial))
            {
                state.leave(top);
            }
        },
    );

    let top_route = computed(move || {
        state
            .nav
            .routes
            .with(|r| r.last().cloned().into_iter().collect::<Vec<_>>())
    });
    let inspected = computed(move || {
        state
            .nav
            .selected_record
            .get()
            .filter(|_| {
                state.nav.section.get() == Section::Timeline
                    && state.nav.routes.with(|r| r.is_empty())
            })
            .into_iter()
            .collect::<Vec<_>>()
    });

    view()
        .flex_1()
        .flex_row()
        .overflow_hidden()
        // Left persistent collapsible sidebar (224pt, animated cleanly via `animate_layout`)
        .child(
            view()
                .w(move || {
                    if sidebar_visible(state) {
                        px(DESKTOP_SIDEBAR_WIDTH)
                    } else {
                        px(0.0)
                    }
                })
                .h_full()
                .overflow_hidden()
                .child(desktop_sidebar(state)),
        )
        // Center master workspace canvas (flush 1px hairline border, zero seam)
        .child(when(
            move || !detail_only(state),
            move || {
                view()
                    .flex_1()
                    .min_w_0()
                    .bg(PAPER)
                    .border_l_1()
                    .border_color(move || {
                        if sidebar_visible(state) {
                            RULE
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .child(
                        when(
                            move || top_route.with(|v| !v.is_empty()),
                            move || {
                                view().flex_1().min_w_0().child(each(
                                    top_route,
                                    |r| r.serial,
                                    move |route, _| detail_view(state, route.get_untracked()),
                                ))
                            },
                        )
                        .otherwise(move || {
                            view()
                                .flex_1()
                                .min_w_0()
                                .child(desktop_toolbar(state))
                                .child(
                                    when(
                                        move || state.nav.section.get() == Section::Timeline,
                                        move || {
                                            let enter =
                                                motion().entering(super::motion::section_enter());
                                            view()
                                                .flex_1()
                                                .min_w_0()
                                                .bind_motion(&enter)
                                                .child(timeline_master(state, card_menu))
                                        },
                                    )
                                    .otherwise(move || {
                                        when(
                                            move || state.nav.section.get() == Section::Spines,
                                            move || {
                                                let enter = motion()
                                                    .entering(super::motion::section_enter());
                                                view()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .bind_motion(&enter)
                                                    .child(overview::workspace_content(state))
                                            },
                                        )
                                        .otherwise(
                                            move || {
                                                when(
                                                    move || {
                                                        state.nav.section.get()
                                                            == Section::Afterthoughts
                                                    },
                                                    move || {
                                                        let enter = motion().entering(
                                                            super::motion::section_enter(),
                                                        );
                                                        view()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .bind_motion(&enter)
                                                        .child(
                                                            super::afterthoughts::desktop_section(
                                                                state,
                                                            ),
                                                        )
                                                    },
                                                )
                                                .otherwise(move || {
                                                    let enter = motion()
                                                        .entering(super::motion::section_enter());
                                                    view()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .bind_motion(&enter)
                                                        .child(library::review(state))
                                                })
                                            },
                                        )
                                    }),
                                )
                        }),
                    )
            },
        ))
        // Right Master–Detail Inspector pane (opens on demand when a record is selected)
        .child(each(
            inspected,
            |id| *id,
            move |id, _| record_inspector(state, id.get_untracked()),
        ))
        // Single fixed sidebar toggle anchored right next to the macOS traffic lights (never jumps!)
        .child(when(
            move || !detail_only(state),
            move || {
                view()
                    .absolute()
                    .top_0()
                    .left(toggle_left_inset)
                    .h(px(DESKTOP_TITLEBAR_HEIGHT))
                    .items_center()
                    .justify_center()
                    .child(
                        when(
                            move || sidebar_visible(state),
                            move || {
                                desktop_icon_button(
                                    crate::test_ids::SIDEBAR_COLLAPSE,
                                    "nav.sidebar_collapse",
                                    || false,
                                    move || state.toggle_sidebar(),
                                    icons::sidebar_toggle(MUTED),
                                )
                            },
                        )
                        .otherwise(move || {
                            desktop_icon_button(
                                crate::test_ids::SIDEBAR_EXPAND,
                                "nav.sidebar_expand",
                                || false,
                                move || state.toggle_sidebar(),
                                icons::sidebar_toggle(MUTED),
                            )
                        }),
                    )
            },
        ))
        .child(crate::ui::afterthoughts::toast(state))
        .child(card_context_popover(state, card_menu))
        .child(super::login_prompt_dialog(state))
        .child(super::filters::overlay(state))
        .child(super::media::lightbox_overlay(state))
        .child(settings::sheet(state))
}
