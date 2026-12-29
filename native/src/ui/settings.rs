//! Native modal Settings sheet (Apple HIG / Galac best practice, aligned to Liquid Glass prototype).
use super::{account, action, caption, icons, motion, primary_action, theme::*};
use crate::{account::Command, store::Capture};
use murmur_core::Loading;
use nsh_base::{button, dialog};
use nsh_core::platform::Appearance;
use nsh_core::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Account,
    Appearance,
    Voice,
    Privacy,
    About,
}

pub(super) fn sheet(state: Capture) -> impl IntoElement {
    let busy = move || state.busy.get() || state.editor.saving.get();
    let sync_locked = move || {
        busy()
            || state
                .snapshot
                .with(|s| s.loading.is_some() || s.needs_login)
    };
    let theme_choice = signal(Appearance::System);
    let active_tab = signal(SettingsTab::Account);

    when(state.nav.settings_open, move || {
        when(is_desktop_wide, move || {
            desktop_panel(state, busy, sync_locked, theme_choice, active_tab)
        })
        .otherwise(move || mobile_sheet(state, busy, sync_locked, theme_choice))
    })
}

fn desktop_panel(
    state: Capture,
    busy: impl Fn() -> bool + Copy + 'static,
    sync_locked: impl Fn() -> bool + Copy + 'static,
    theme_choice: Signal<Appearance>,
    active_tab: Signal<SettingsTab>,
) -> impl IntoElement {
    let tab_scroll = element_ref();
    let enter = nsh_core::prelude::motion().entering(surface_enter());
    let tab_title = move || match active_tab.get() {
        SettingsTab::Account => "账号与同步",
        SettingsTab::Appearance => "外观",
        SettingsTab::Voice => "语音与输入",
        SettingsTab::Privacy => "数据与隐私",
        SettingsTab::About => "关于",
    };

    let tab_row = move |label: &'static str, target: SettingsTab, icon: AnyElement| {
        let active = move || active_tab.get() == target;
        press_button(
            button()
                .accessibility_label(label)
                .on_press(move || {
                    active_tab.set(target);
                    tab_scroll.scroll_to_offset(px(0.0), false);
                })
                .w_full()
                .h(px(32.0))
                .px_3()
                .rounded(px(9.0))
                .border_curve(BorderCurve::Continuous)
                .flex_row()
                .items_center()
                .gap_2()
                .hover(move |s| if active() { s } else { s.bg(hover_wash()) })
                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
            0.97,
        )
        .child(icon)
        .child(
            text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight(500))
                .text_color(move || if active() { INK } else { MUTED }),
        )
    };

    dialog()
        .on_cancel(move || state.nav.settings_open.set(false))
        .flex_1()
        .items_center()
        .justify_center()
        .bg(AdaptiveColor::new(rgba(0x00000038), rgba(0x00000072)))
        .child(
            // Clicking the dimmed backdrop closes the desktop Settings panel.
            view()
                .on_press(move || state.nav.settings_open.set(false))
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0(),
        )
        .child(
            glass_panel(
                view()
                    .w(px(640.0))
                    .h(px(500.0))
                    .rounded(px(20.0))
                    .overflow_hidden()
                    .flex_row(),
            )
            .bind_motion(&enter)
            // Left macOS Settings navigation sidebar (188pt, inherits outer glass_panel translucency)
            .child(
                view()
                    .w(px(188.0))
                    .h_full()
                    .border_r_1()
                    .border_color(RULE)
                    .p_3()
                    .gap_1()
                    .child(
                        view().px(px(10.0)).pt_2().pb_3().child(
                            text("设置")
                                .text_size(px(14.5))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                        ),
                    )
                    .child({
                        let lens_idx = move || match active_tab.get() {
                            SettingsTab::Account => 0.0_f32,
                            SettingsTab::Appearance => 1.0,
                            SettingsTab::Voice => 2.0,
                            SettingsTab::Privacy => 3.0,
                            SettingsTab::About => 4.0,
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
                                    .translate_y(move || px(lens_idx() * 36.0))
                                    .transition_transform()
                                    .duration(motion::standard)
                                    .ease_spring(motion::snappy()),
                            ))
                            .child(tab_row(
                                "账号与同步",
                                SettingsTab::Account,
                                icons::sync_orbital(move || {
                                    if active_tab.get() == SettingsTab::Account {
                                        INK
                                    } else {
                                        MUTED
                                    }
                                })
                                .into_element(),
                            ))
                            .child(tab_row(
                                "外观",
                                SettingsTab::Appearance,
                                icons::appearance(move || {
                                    if active_tab.get() == SettingsTab::Appearance {
                                        INK
                                    } else {
                                        MUTED
                                    }
                                })
                                .into_element(),
                            ))
                            .child(tab_row(
                                "语音与输入",
                                SettingsTab::Voice,
                                icons::mic(15.0, move || {
                                    if active_tab.get() == SettingsTab::Voice {
                                        INK
                                    } else {
                                        MUTED
                                    }
                                })
                                .into_element(),
                            ))
                            .child(tab_row(
                                "数据与隐私",
                                SettingsTab::Privacy,
                                icons::lock(move || {
                                    if active_tab.get() == SettingsTab::Privacy {
                                        INK
                                    } else {
                                        MUTED
                                    }
                                })
                                .into_element(),
                            ))
                            .child(tab_row(
                                "关于",
                                SettingsTab::About,
                                icons::info(move || {
                                    if active_tab.get() == SettingsTab::About {
                                        INK
                                    } else {
                                        MUTED
                                    }
                                })
                                .into_element(),
                            ))
                    }),
            )
            // Right inset-grouped Settings canvas (no iOS grabber)
            .child(
                view()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(PAPER)
                    .child(
                        view()
                            .h(px(48.0))
                            .px_5()
                            .border_b_1()
                            .border_color(RULE)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(tab_title)
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight(600))
                                    .text_color(INK),
                            )
                            .child(
                                glass_pill(press_button(
                                    button()
                                        .accessibility_label("完成")
                                        .on_press(move || state.nav.settings_open.set(false))
                                        .h(px(32.0))
                                        .px_4()
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(hover_wash()))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                                    0.95,
                                ))
                                .child(
                                    text("完成")
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                ),
                            ),
                    )
                    .child(
                        scroll().element_ref(&tab_scroll).flex_1().child(
                            view()
                                .p_5()
                                .gap_4()
                                .child(when(
                                    move || !state.notice.get().is_empty(),
                                    move || {
                                        let shake = nsh_core::prelude::motion()
                                            .entering(motion::error_shake());
                                        view()
                                            .bind_motion(&shake)
                                            .p_3()
                                            .rounded(px(12.0))
                                            .bg(ERROR_SOFT)
                                            .child(
                                                text(move || state.notice.get())
                                                    .text_size(px(13.0))
                                                    .text_color(ERROR),
                                            )
                                    },
                                ))
                                .child(when(
                                    move || active_tab.get() == SettingsTab::Account,
                                    move || {
                                        let tab_enter = nsh_core::prelude::motion()
                                            .entering(motion::section_enter());
                                        view()
                                            .bind_motion(&tab_enter)
                                            .gap_4()
                                            .child(profile_card(state, sync_locked))
                                            .child(when(state.waiting, move || {
                                                waiting_card(state, busy)
                                            }))
                                            .child(when(
                                                move || {
                                                    !state.waiting.get() && !state.signed_in.get()
                                                },
                                                move || guest_card(state, busy),
                                            ))
                                            .child(when(
                                                move || {
                                                    !state.waiting.get() && state.signed_in.get()
                                                },
                                                move || sync_group(state, busy),
                                            ))
                                    },
                                ))
                                .child(when(
                                    move || active_tab.get() == SettingsTab::Appearance,
                                    move || {
                                        let tab_enter = nsh_core::prelude::motion()
                                            .entering(motion::section_enter());
                                        view()
                                            .bind_motion(&tab_enter)
                                            .child(appearance_group(theme_choice, false))
                                    },
                                ))
                                .child(when(
                                    move || active_tab.get() == SettingsTab::Voice,
                                    move || {
                                        let tab_enter = nsh_core::prelude::motion()
                                            .entering(motion::section_enter());
                                        view()
                                            .bind_motion(&tab_enter)
                                            .child(voice_group(state, false))
                                    },
                                ))
                                .child(when(
                                    move || active_tab.get() == SettingsTab::Privacy,
                                    move || {
                                        let tab_enter = nsh_core::prelude::motion()
                                            .entering(motion::section_enter());
                                        view().bind_motion(&tab_enter).child(data_group(
                                            state,
                                            sync_locked,
                                            false,
                                        ))
                                    },
                                ))
                                .child(when(
                                    move || active_tab.get() == SettingsTab::About,
                                    move || {
                                        let tab_enter = nsh_core::prelude::motion()
                                            .entering(motion::section_enter());
                                        view().bind_motion(&tab_enter).child(about_group(false))
                                    },
                                )),
                        ),
                    ),
            ),
        )
}

fn mobile_sheet(
    state: Capture,
    busy: impl Fn() -> bool + Copy + 'static,
    sync_locked: impl Fn() -> bool + Copy + 'static,
    theme_choice: Signal<Appearance>,
) -> impl IntoElement {
    dialog()
        .presentation(ModalPresentation::PageSheet)
        .on_cancel(move || state.nav.settings_open.set(false))
        .flex_1()
        .bg(PAPER)
        .child(
            view().flex_1().p_safe_area().items_center().child(
                view()
                    .w_full()
                    .max_w(px(560.0))
                    .flex_1()
                    // iOS Sheet Grabber
                    .child(
                        view().pt_2().pb_1().items_center().child(
                            view()
                                .w(px(36.0))
                                .h(px(4.0))
                                .rounded_full()
                                .bg(MUTED)
                                .opacity(0.35),
                        ),
                    )
                    // Header: centered title + right "完成" Liquid Glass pill
                    .child(
                        view()
                            .px_5()
                            .py_3()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(view().w(px(56.0)))
                            .child(
                                text("设置")
                                    .font_family(editorial_serif())
                                    .text_size(px(17.5))
                                    .font_weight(FontWeight(600))
                                    .text_color(INK),
                            )
                            .child(action(
                                "完成",
                                || false,
                                move || state.nav.settings_open.set(false),
                            )),
                    )
                    .child(
                        scroll().flex_1().child(
                            view()
                                .px_4()
                                .pb_8()
                                .gap_5()
                                .child(when(
                                    move || !state.notice.get().is_empty(),
                                    move || {
                                        let shake = nsh_core::prelude::motion()
                                            .entering(motion::error_shake());
                                        view()
                                            .bind_motion(&shake)
                                            .p_3()
                                            .rounded(px(14.0))
                                            .bg(ERROR_SOFT)
                                            .child(
                                                text(move || state.notice.get())
                                                    .text_size(px(13.0))
                                                    .text_color(ERROR),
                                            )
                                    },
                                ))
                                // Profile & Live Sync Summary Card
                                .child(profile_card(state, sync_locked))
                                // Login waiting / callback paste flow
                                .child(when(state.waiting, move || waiting_card(state, busy)))
                                // Guest login CTA or restore recovery
                                .child(when(
                                    move || !state.waiting.get() && !state.signed_in.get(),
                                    move || guest_card(state, busy),
                                ))
                                // Group 1: Appearance
                                .child(appearance_group(theme_choice, true))
                                // Group 2: Voice & Input
                                .child(voice_group(state, true))
                                // Group 3: Data & Privacy
                                .child(data_group(state, sync_locked, true))
                                // Group 4: About
                                .child(about_group(true))
                                // Group 3: Data & Sync + Restrained Sign Out (when signed in)
                                .child(when(
                                    move || !state.waiting.get() && state.signed_in.get(),
                                    move || sync_group(state, busy),
                                )),
                        ),
                    ),
            ),
        )
}

fn profile_card(
    state: Capture,
    sync_locked: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    view()
        .p_4()
        .rounded(card_radius)
        .border_curve(BorderCurve::Continuous)
        .bg(SURFACE)
        .border_1()
        .border_color(RULE)
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .flex_1()
                .min_w_0()
                .child(account::avatar(state, 44.0, 15.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(move || account::name(state, "本机使用中"))
                                .font_weight(FontWeight(600))
                                .text_size(px(15.0))
                                .text_color(INK)
                                .truncate(),
                        )
                        .child(caption(move || account::status(state))),
                ),
        )
        .child(when(state.signed_in, move || {
            press_button(
                button()
                    .accessibility_label("立即同步")
                    .disabled(sync_locked)
                    .on_press(move || state.sync(Loading::Refresh))
                    .w(px(44.0))
                    .h(px(44.0))
                    .items_center()
                    .justify_center()
                    .disabled_style(|s| s.opacity(0.45))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                0.92,
            )
            .child(
                view()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded_full()
                    .bg(ACCENT_SOFT)
                    .border_1()
                    .border_color(RULE)
                    .items_center()
                    .justify_center()
                    .child(icons::sync_orbital(INK)),
            )
        }))
}

fn glass_switch(active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    view()
        .w(px(46.0))
        .h(px(26.0))
        .p(px(3.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .bg(move || if active() { ACCENT } else { RULE })
        .transition_colors()
        .duration(motion::fast)
        .child(glass_pill(
            view()
                .w(px(20.0))
                .h(px(20.0))
                .rounded_full()
                .translate_x(move || if active() { px(20.0) } else { px(0.0) })
                .transition_transform()
                .duration(motion::standard)
                .ease_spring(motion::snappy())
                .bg(move || if active() { ON_ACCENT } else { SWITCH_THUMB })
                .shadow_sm(),
        ))
}

fn data_group(
    state: Capture,
    sync_locked: impl Fn() -> bool + Copy + 'static,
    show_heading: bool,
) -> impl IntoElement {
    let advanced = signal(false);
    let show_hidden = move || state.spines.hidden.get();
    let backflow = move || state.voice_backflow.get();
    view()
        .gap_3()
        .child(when(
            move || show_heading,
            || view().px_3().child(caption("数据与隐私")),
        ))
        .child(when(
            || !cfg!(target_os = "android"),
            move || crate::privacy::settings(state),
        ))
        .child(
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                .child(
                    button()
                        .accessibility_label("语音数据回流")
                        .on_press(move || {
                            state.set_voice_backflow(!state.voice_backflow.get_untracked());
                        })
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            view()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    text("语音数据回流")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                )
                                .child(caption("关闭时仅保留匿名基础埋点，不留存语音与转写内容")),
                        )
                        .child(glass_switch(backflow)),
                ),
        )
        .child(when(state.signed_in, move || {
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                .child(
                    button()
                        .accessibility_label("显示已隐藏的脉络")
                        .on_press(move || {
                            state
                                .spines
                                .show_hidden(state, !state.spines.hidden.get_untracked());
                        })
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            view()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    text("显示已隐藏的脉络")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                )
                                .child(caption("在脉络页中显示你曾隐藏的内容")),
                        )
                        .child(glass_switch(show_hidden)),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE))
                .child(
                    button()
                        .accessibility_label("高级数据管理")
                        .on_press(move || advanced.update(|v| *v = !*v))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text(move || {
                                if advanced.get() {
                                    "收起高级数据管理"
                                } else {
                                    "高级数据管理"
                                }
                            })
                            .text_size(px(14.5))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                        )
                        .child(
                            when(advanced, || icons::chevron_up(MUTED))
                                .otherwise(|| icons::chevron_right(MUTED)),
                        ),
                )
                .child(when(advanced, move || {
                    view().child(view().mx_4().h(px(1.0)).bg(RULE)).child(
                        button()
                            .accessibility_label("完整核对历史记录")
                            .disabled(sync_locked)
                            .on_press(move || state.sync(Loading::SyncAll))
                            .disabled_style(|s| s.opacity(0.45))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                            .px_4()
                            .py_3()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                text("完整核对历史记录")
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight(500))
                                    .text_color(INK),
                            )
                            .child(icons::chevron_right(MUTED)),
                    )
                }))
        }))
}

fn voice_group(state: Capture, show_heading: bool) -> impl IntoElement {
    let on = move || state.voice.streaming.get();
    let continuous_on = move || state.editor.continuous.get();
    view()
        .gap_2()
        .child(when(
            move || show_heading,
            || view().px_3().child(caption("语音与输入")),
        ))
        .child(
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                // Row 1: Continuous capture toggle
                .child(
                    button()
                        .accessibility_label("连续记录")
                        .selected(continuous_on)
                        .disabled(move || state.editor.saving.get())
                        .on_press(move || state.editor.toggle_continuous())
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text("连续记录")
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(glass_switch(continuous_on)),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE))
                // Row 2: Real-time voice transcription toggle switch
                .child(
                    button()
                        .accessibility_label("实时语音转写")
                        .selected(on)
                        .disabled(move || state.voice.switching.get())
                        .on_press(move || state.voice.toggle_preference(state))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text("实时语音转写")
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(glass_switch(on)),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE))
                // Row 3: Recognition language
                .child(
                    view()
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text("识别语言")
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(caption("自动"))
                                .child(icons::chevron_right(MUTED)),
                        ),
                ),
        )
}

fn appearance_group(choice: Signal<Appearance>, show_heading: bool) -> impl IntoElement {
    const SEG_W: f32 = 52.0;
    let seg_h: f32 = if show_heading { 44.0 } else { 32.0 };
    let active_idx = move || match choice.get() {
        Appearance::System => 0.0_f32,
        Appearance::Light => 1.0_f32,
        Appearance::Dark => 2.0_f32,
    };
    let seg = move |label: &'static str, target: Appearance| {
        let active = move || choice.get() == target;
        button()
            .accessibility_label(label)
            .selected(active)
            .on_press(move || {
                choice.set(target);
                set_color_scheme(target);
            })
            .w(px(SEG_W))
            .h(px(seg_h))
            .rounded_full()
            .items_center()
            .justify_center()
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .child(
                text(label)
                    .text_size(px(12.5))
                    .font_weight(FontWeight(500))
                    .text_color(move || if active() { INK } else { MUTED })
                    .transition_colors()
                    .duration(motion::instant),
            )
    };

    view()
        .gap_2()
        .child(when(
            move || show_heading,
            || view().px_3().child(caption("外观")),
        ))
        .child(
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                .px_4()
                .py_3()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    text("主题")
                        .text_size(px(14.5))
                        .font_weight(FontWeight(500))
                        .text_color(INK),
                )
                .child(
                    // Spring SlidingIndicator segmented control (Transitions.dev / Galac pattern)
                    view()
                        .p(px(2.0))
                        .rounded_full()
                        .bg(ACCENT_SOFT)
                        .flex_row()
                        .items_center()
                        .child(glass_pill(
                            view()
                                .absolute()
                                .top(px(2.0))
                                .left(px(2.0))
                                .w(px(SEG_W))
                                .h(px(seg_h))
                                .rounded_full()
                                .translate_x(move || px(active_idx() * SEG_W))
                                .transition_transform()
                                .duration(motion::standard)
                                .ease_spring(motion::snappy()),
                        ))
                        .child(seg("自动", Appearance::System))
                        .child(seg("浅色", Appearance::Light))
                        .child(seg("深色", Appearance::Dark)),
                ),
        )
}

fn about_group(show_heading: bool) -> impl IntoElement {
    view()
        .gap_2()
        .child(when(
            move || show_heading,
            || view().px_3().child(caption("关于")),
        ))
        .child(
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                .p_4()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(icons::brand_mark(34.0))
                        .child(
                            view()
                                .gap(px(2.0))
                                .child(
                                    text("念念 · Murmur")
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight(600))
                                        .text_color(INK),
                                )
                                .child(caption("随手记下此刻的想法")),
                        ),
                )
                .child(caption(concat!("v", env!("CARGO_PKG_VERSION")))),
        )
}

fn waiting_card(state: Capture, busy: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    view()
        .p_4()
        .gap_3()
        .rounded(card_radius)
        .border_curve(BorderCurve::Continuous)
        .bg(SURFACE)
        .border_1()
        .border_color(RULE)
        .child(caption("请在浏览器完成授权"))
        .child(action("取消登录", busy, move || {
            state.command(Command::Cancel)
        }))
}

fn guest_card(state: Capture, busy: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    when(state.ready, move || {
        view()
            .p_4()
            .gap_3()
            .rounded(card_radius)
            .border_curve(BorderCurve::Continuous)
            .bg(SURFACE)
            .border_1()
            .border_color(RULE)
            .child(when(
                move || state.snapshot.with(|s| !s.entries.is_empty()),
                move || {
                    caption(move || {
                        let n = state.snapshot.with(|s| s.entries.len());
                        format!("登录后，这 {n} 条本机记录将绑定并上传到你的账号。")
                    })
                },
            ))
            .child(primary_action("登录云端账号", busy, move || {
                state.command(Command::Login)
            }))
    })
    .otherwise(move || {
        view()
            .p_4()
            .rounded(card_radius)
            .border_curve(BorderCurve::Continuous)
            .bg(SURFACE)
            .border_1()
            .border_color(RULE)
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                view()
                    .flex_1()
                    .min_w(px(160.0))
                    .gap(px(2.0))
                    .child(
                        text("恢复登录状态")
                            .text_size(px(14.0))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                    )
                    .child(caption("可重试读取凭据，或退出后重新登录")),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        press_button(
                            button()
                                .accessibility_label("退出登录")
                                .disabled(busy)
                                .on_press(move || state.command(Command::Logout))
                                .h(control_height)
                                .px_3()
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(hover_wash()))
                                .disabled_style(|s| s.opacity(0.4))
                                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                            0.96,
                        )
                        .child(
                            text("退出登录")
                                .text_size(px(13.0))
                                .font_weight(FontWeight(500))
                                .text_color(ERROR),
                        ),
                    )
                    .child(primary_action("重试恢复", busy, move || {
                        state.command(Command::Restore)
                    })),
            )
    })
}

fn sync_group(state: Capture, busy: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    let sync_issue = move || {
        state.snapshot.with(|s| {
            if s.needs_login {
                Some("登录已过期，请重新登录")
            } else if s.page_error.is_some() {
                Some("云端连接失败")
            } else if s.has_mutation_errors() {
                Some("部分记录同步异常")
            } else {
                None
            }
        })
    };

    view()
        .gap_5()
        .child(when(
            move || sync_issue().is_some(),
            move || text(move || sync_issue().unwrap_or_default()).text_color(ERROR),
        ))
        .child(
            view()
                .gap_2()
                .child(
                    press_button(
                        button()
                            .accessibility_label("退出登录")
                            .disabled(move || busy() || state.editor.has_draft())
                            .on_press(move || state.command(Command::Logout))
                            .w_full()
                            .h(px(44.0))
                            .rounded(px(14.0))
                            .bg(SURFACE)
                            .border_1()
                            .border_color(RULE)
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(ERROR_SOFT).border_color(ERROR))
                            .disabled_style(|s| s.opacity(0.45))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.97,
                    )
                    .child(
                        text("退出登录")
                            .text_size(px(14.0))
                            .font_weight(FontWeight(500))
                            .text_color(ERROR),
                    ),
                )
                .child(when(
                    move || state.editor.has_draft(),
                    || {
                        view()
                            .px_3()
                            .child(caption("请先保存草稿或移除未提交的内容"))
                    },
                )),
        )
}
