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
    let lang_choice = signal(crate::i18n::load_preference());
    let active_tab = signal(SettingsTab::Account);

    when(state.nav.settings_open, move || {
        when(is_desktop_wide, move || {
            desktop_panel(
                state,
                busy,
                sync_locked,
                theme_choice,
                lang_choice,
                active_tab,
            )
        })
        .otherwise(move || mobile_sheet(state, busy, sync_locked, theme_choice, lang_choice))
    })
}

fn desktop_panel(
    state: Capture,
    busy: impl Fn() -> bool + Copy + 'static,
    sync_locked: impl Fn() -> bool + Copy + 'static,
    theme_choice: Signal<Appearance>,
    lang_choice: Signal<crate::i18n::Language>,
    active_tab: Signal<SettingsTab>,
) -> impl IntoElement {
    let tab_scroll = element_ref();
    let enter = nsh_core::prelude::motion().entering(surface_enter());
    let tab_title = move || {
        crate::i18n::tr(match active_tab.get() {
            SettingsTab::Account => "settings.tab.account",
            SettingsTab::Appearance => "settings.tab.appearance",
            SettingsTab::Voice => "settings.tab.voice",
            SettingsTab::Privacy => "settings.tab.privacy",
            SettingsTab::About => "settings.tab.about",
        })
    };

    let tab_row =
        move |id: &'static str, key: &'static str, target: SettingsTab, icon: AnyElement| {
            let active = move || active_tab.get() == target;
            press_button(
                button()
                    .test_id(id)
                    .accessibility_label(crate::i18n::a11y(key))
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
                text(crate::i18n::s(key))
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
                            text(crate::i18n::s("nav.settings"))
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
                                crate::test_ids::SETTINGS_TAB_ACCOUNT,
                                "settings.tab.account",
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
                                crate::test_ids::SETTINGS_TAB_APPEARANCE,
                                "settings.tab.appearance",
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
                                crate::test_ids::SETTINGS_TAB_VOICE,
                                "settings.tab.voice",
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
                                crate::test_ids::SETTINGS_TAB_PRIVACY,
                                "settings.tab.privacy",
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
                                crate::test_ids::SETTINGS_TAB_ABOUT,
                                "settings.tab.about",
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
                                        .test_id(crate::test_ids::SETTINGS_CLOSE)
                                        .accessibility_label(crate::i18n::a11y("common.done"))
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
                                    text(crate::i18n::s("common.done"))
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
                                                text(move || crate::i18n::tr(state.notice.get()))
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
                                        view().bind_motion(&tab_enter).child(appearance_group(
                                            theme_choice,
                                            lang_choice,
                                            false,
                                        ))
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
    lang_choice: Signal<crate::i18n::Language>,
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
                    // Header: centered title + right "Done" Liquid Glass pill
                    .child(
                        view()
                            .px_5()
                            .py_3()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(view().w(px(56.0)))
                            .child(
                                text(crate::i18n::s("nav.settings"))
                                    .font_family(editorial_serif())
                                    .text_size(px(17.5))
                                    .font_weight(FontWeight(600))
                                    .text_color(INK),
                            )
                            .child(
                                action(
                                    "common.done",
                                    || false,
                                    move || state.nav.settings_open.set(false),
                                )
                                .test_id(crate::test_ids::SETTINGS_CLOSE),
                            ),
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
                                                text(move || crate::i18n::tr(state.notice.get()))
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
                                .child(appearance_group(theme_choice, lang_choice, true))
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
                            text(move || account::name(state, "account.local_in_use"))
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
                    .test_id(crate::test_ids::SETTINGS_SYNC)
                    .accessibility_label(crate::i18n::a11y("nav.sync_now"))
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
            || {
                view()
                    .px_3()
                    .child(caption(crate::i18n::s("settings.tab.privacy")))
            },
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
                        .test_id(crate::test_ids::SETTINGS_VOICE_BACKFLOW)
                        .accessibility_label(crate::i18n::a11y("settings.voice_backflow"))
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
                                    text(crate::i18n::s("settings.voice_backflow"))
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                )
                                .child(caption(crate::i18n::s("settings.voice_backflow_desc"))),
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
                        .test_id(crate::test_ids::SETTINGS_SHOW_HIDDEN_SPINES)
                        .accessibility_label(crate::i18n::a11y("settings.show_hidden_spines"))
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
                                    text(crate::i18n::s("settings.show_hidden_spines"))
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                )
                                .child(caption(crate::i18n::s("settings.show_hidden_spines_desc"))),
                        )
                        .child(glass_switch(show_hidden)),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE))
                .child(
                    button()
                        .test_id(crate::test_ids::SETTINGS_ADVANCED_DATA)
                        .accessibility_label(crate::i18n::a11y("settings.advanced_data"))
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
                                crate::i18n::tr(if advanced.get() {
                                    "settings.advanced_data_collapse"
                                } else {
                                    "settings.advanced_data"
                                })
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
                            .test_id(crate::test_ids::SETTINGS_RECONCILE_HISTORY)
                            .accessibility_label(crate::i18n::a11y("settings.reconcile_history"))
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
                                text(crate::i18n::s("settings.reconcile_history"))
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
            || {
                view()
                    .px_3()
                    .child(caption(crate::i18n::s("settings.tab.voice")))
            },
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
                        .test_id(crate::test_ids::SETTINGS_CONTINUOUS)
                        .accessibility_label(crate::i18n::a11y("capture.continuous"))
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
                            text(crate::i18n::s("capture.continuous"))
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
                        .test_id(crate::test_ids::SETTINGS_LIVE_VOICE)
                        .accessibility_label(crate::i18n::a11y("settings.live_voice"))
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
                            text(crate::i18n::s("settings.live_voice"))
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
                            text(crate::i18n::s("settings.asr_language"))
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(caption(crate::i18n::s("common.auto")))
                                .child(icons::chevron_right(MUTED)),
                        ),
                ),
        )
}

fn appearance_group(
    choice: Signal<Appearance>,
    lang: Signal<crate::i18n::Language>,
    show_heading: bool,
) -> impl IntoElement {
    use crate::i18n::Language;

    const SEG_W: f32 = 56.0;
    let seg_h: f32 = if show_heading { 44.0 } else { 32.0 };
    let active_idx = move || match choice.get() {
        Appearance::System => 0.0_f32,
        Appearance::Light => 1.0_f32,
        Appearance::Dark => 2.0_f32,
    };
    let lang_idx = move || match lang.get() {
        Language::System => 0.0_f32,
        Language::Zh => 1.0_f32,
        Language::En => 2.0_f32,
    };
    let seg = move |id: &'static str, key: &'static str, target: Appearance| {
        let active = move || choice.get() == target;
        button()
            .test_id(id)
            .accessibility_label(crate::i18n::a11y(key))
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
                text(crate::i18n::s(key))
                    .text_size(px(12.5))
                    .font_weight(FontWeight(500))
                    .text_color(move || if active() { INK } else { MUTED })
                    .transition_colors()
                    .duration(motion::instant),
            )
    };
    let lang_seg = move |id: &'static str, key: &'static str, target: Language| {
        let active = move || lang.get() == target;
        button()
            .test_id(id)
            .accessibility_label(crate::i18n::a11y(key))
            .selected(active)
            .on_press(move || {
                lang.set(target);
                crate::i18n::set_preference(target);
            })
            .w(px(SEG_W))
            .h(px(seg_h))
            .rounded_full()
            .items_center()
            .justify_center()
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .child(
                text(crate::i18n::s(key))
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
            || {
                view()
                    .px_3()
                    .child(caption(crate::i18n::s("settings.tab.appearance")))
            },
        ))
        .child(
            view()
                .rounded(card_radius)
                .border_curve(BorderCurve::Continuous)
                .bg(SURFACE)
                .border_1()
                .border_color(RULE)
                // Row 1: Theme
                .child(
                    view()
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text(crate::i18n::s("settings.theme"))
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
                                .child(seg(
                                    crate::test_ids::SETTINGS_THEME_AUTO,
                                    "settings.theme.auto",
                                    Appearance::System,
                                ))
                                .child(seg(
                                    crate::test_ids::SETTINGS_THEME_LIGHT,
                                    "settings.theme.light",
                                    Appearance::Light,
                                ))
                                .child(seg(
                                    crate::test_ids::SETTINGS_THEME_DARK,
                                    "settings.theme.dark",
                                    Appearance::Dark,
                                )),
                        ),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE))
                // Row 2: Language (Auto / 中文 / EN)
                .child(
                    view()
                        .px_4()
                        .py_3()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            text(crate::i18n::s("settings.language"))
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(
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
                                        .translate_x(move || px(lang_idx() * SEG_W))
                                        .transition_transform()
                                        .duration(motion::standard)
                                        .ease_spring(motion::snappy()),
                                ))
                                .child(lang_seg(
                                    crate::test_ids::SETTINGS_LANG_AUTO,
                                    "settings.language.auto",
                                    Language::System,
                                ))
                                .child(lang_seg(
                                    crate::test_ids::SETTINGS_LANG_ZH,
                                    "settings.language.zh",
                                    Language::Zh,
                                ))
                                .child(lang_seg(
                                    crate::test_ids::SETTINGS_LANG_EN,
                                    "settings.language.en",
                                    Language::En,
                                )),
                        ),
                ),
        )
}

fn about_group(show_heading: bool) -> impl IntoElement {
    view()
        .gap_2()
        .child(when(
            move || show_heading,
            || {
                view()
                    .px_3()
                    .child(caption(crate::i18n::s("settings.tab.about")))
            },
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
                                    text(crate::i18n::s("app.brand_full"))
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight(600))
                                        .text_color(INK),
                                )
                                .child(caption(crate::i18n::s("app.tagline"))),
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
        .child(caption(crate::i18n::s("login.waiting_browser")))
        .child(
            action("login.cancel", busy, move || state.command(Command::Cancel))
                .test_id(crate::test_ids::SETTINGS_CANCEL_LOGIN),
        )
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
                        crate::i18n::tr_args("login.bind_disclosure", &[("count", &n)])
                    })
                },
            ))
            .child(
                primary_action("login.cloud_cta", busy, move || {
                    state.command(Command::Login)
                })
                .test_id(crate::test_ids::SETTINGS_LOGIN),
            )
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
                        text(crate::i18n::s("login.restore_title"))
                            .text_size(px(14.0))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                    )
                    .child(caption(crate::i18n::s("login.restore_subtitle"))),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        press_button(
                            button()
                                .test_id(crate::test_ids::SETTINGS_LOGOUT)
                                .accessibility_label(crate::i18n::a11y("nav.sign_out"))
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
                            text(crate::i18n::s("nav.sign_out"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight(500))
                                .text_color(ERROR),
                        ),
                    )
                    .child(
                        primary_action("login.retry_restore", busy, move || {
                            state.command(Command::Restore)
                        })
                        .test_id(crate::test_ids::SETTINGS_RETRY_RESTORE),
                    ),
            )
    })
}

fn sync_group(state: Capture, busy: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    let sync_issue = move || {
        state.snapshot.with(|s| {
            if s.needs_login {
                Some("settings.issue.expired")
            } else if s.page_error.is_some() {
                Some("settings.issue.network")
            } else if s.has_mutation_errors() {
                Some("settings.issue.mutation")
            } else {
                None
            }
        })
    };

    view()
        .gap_5()
        .child(when(
            move || sync_issue().is_some(),
            move || {
                text(move || sync_issue().map(crate::i18n::tr).unwrap_or_default())
                    .text_color(ERROR)
            },
        ))
        .child(
            view()
                .gap_2()
                .child(
                    press_button(
                        button()
                            .test_id(crate::test_ids::SETTINGS_LOGOUT)
                            .accessibility_label(crate::i18n::a11y("nav.sign_out"))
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
                        text(crate::i18n::s("nav.sign_out"))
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
                            .child(caption(crate::i18n::s("settings.logout_draft_hint")))
                    },
                )),
        )
}
