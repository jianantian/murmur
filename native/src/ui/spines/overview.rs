//! Recent spines and optional connections. Decisions belong to the detail page.
use super::{
    Link, action, action_with, caption, connection, heading, icons, last_record, spine_card,
};
use crate::ui::theme::*;
use crate::{spines::Spines, store::Capture};
use murmur_core::spines::SpineView;
use nsh_core::prelude::*;

/// What the account's view holds, read in a binding.
fn projection<T>(spines: &Spines, f: impl FnOnce(&SpineView) -> T) -> Option<T> {
    let view = spines.view.get();
    view.as_ref().as_ref().map(f)
}

pub(in crate::ui) fn workspace_content(state: Capture) -> impl IntoElement {
    scroll()
        .flex_1()
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .child(
            view()
                .w_full()
                .max_w(px(720.0))
                .self_center()
                .child(section(state, None)),
        )
}

/// Full-bleed peer tab view for iOS/narrow windows scrolling behind the floating Liquid Glass chrome.
pub(in crate::ui) fn mobile_tab(state: Capture) -> impl IntoElement {
    scroll()
        .flex_1()
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .child(
            view()
                .pt(px(crate::ui::TOP_BAR_INSET))
                .pb(px(144.0))
                .child(section_inner(state, None, false)),
        )
}

pub(in crate::ui) fn section(state: Capture, serial: Option<u64>) -> impl IntoElement {
    section_inner(state, serial, true)
}

fn section_inner(state: Capture, serial: Option<u64>, show_heading: bool) -> impl IntoElement {
    let spines = state.spines;
    let list = computed(move || {
        let mut rows = projection(&spines, |v| v.spines.clone()).unwrap_or_default();
        rows.sort_by_cached_key(|s| std::cmp::Reverse(last_record(s)));
        rows
    });
    let links_open = signal(false);
    let links = computed(move || {
        projection(&spines, |v| {
            v.connections
                .iter()
                .map(|c| Link {
                    id: c.id.clone(),
                    hint: c
                        .spine_ids
                        .iter()
                        .filter_map(|id| v.spines.iter().find(|s| &s.id == id))
                        .map(|s| s.title.clone())
                        .collect::<Vec<_>>()
                        .join(" ↔ "),
                    text: c.text.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
    });
    let review_btn = move || {
        when(state.signed_in, move || {
            let radius = if is_desktop_wide() { 17.0 } else { 22.0 };
            view()
                .relative()
                .rounded_full()
                .child(
                    action_with(
                        "spines.refresh_a11y",
                        move || {
                            crate::i18n::tr(if spines.busy.get() {
                                "spines.refresh_busy"
                            } else {
                                "spines.refresh_idle"
                            })
                        },
                        move || spines.busy.get() || spines.loading.get(),
                        move || spines.review(state),
                    )
                    .test_id(crate::test_ids::SPINES_REFRESH),
                )
                .child(crate::ui::shaders::border_beam_overlay(
                    radius,
                    0.45,
                    move || spines.busy.get(),
                    false,
                ))
        })
    };

    view()
        .px(move || {
            if is_desktop_wide() {
                px(24.0)
            } else {
                px(16.0)
            }
        })
        .pt(px(12.0))
        .pb_8()
        .gap_4()
        .child(when(
            move || show_heading,
            move || {
                view()
                    .h(px(44.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(heading(crate::i18n::s("nav.spines")))
                    .child(review_btn())
            },
        ))
        .child(when(
            move || !state.signed_in.get(),
            move || {
                crate::ui::guest_login_card("login.prompt.spines_overview", move || {
                    if let Some(serial) = serial {
                        state.leave(serial);
                    } else {
                        state.nav.section.set(crate::store::Section::Timeline);
                    }
                    state.nav.settings_open.set(true);
                })
            },
        ))
        .child(when(
            move || {
                state.signed_in.get()
                    && spines.loading.get()
                    && spines.view.with(|v| v.is_none())
                    && !state.snapshot.with(|s| s.entries.is_empty())
            },
            || {
                view()
                    .p_4()
                    .rounded(px(18.0))
                    .bg(SURFACE)
                    .border_1()
                    .border_color(RULE)
                    .gap_2()
                    .opacity(0.6)
                    .child(
                        view()
                            .w(px(140.0))
                            .h(px(12.0))
                            .rounded_full()
                            .bg(ACCENT_SOFT),
                    )
                    .child(
                        view()
                            .w(px(220.0))
                            .h(px(10.0))
                            .rounded_full()
                            .bg(ACCENT_SOFT),
                    )
            },
        ))
        .child(when(
            move || state.signed_in.get() && !spines.error.get().is_empty(),
            move || {
                view()
                    .p_4()
                    .rounded(px(16.0))
                    .bg(SURFACE)
                    .border_1()
                    .border_color(RULE)
                    .gap_2()
                    .child(caption(move || crate::i18n::tr(spines.error.get())))
                    .child(
                        action(
                            "common.retry",
                            move || spines.loading.get() || spines.busy.get(),
                            move || spines.retry(state),
                        )
                        .test_id(crate::test_ids::SPINES_RETRY),
                    )
            },
        ))
        .child(when(
            move || {
                let skeleton = spines.loading.get()
                    && spines.view.with(|v| v.is_none())
                    && !state.snapshot.with(|s| s.entries.is_empty());
                state.signed_in.get()
                    && !skeleton
                    && spines.error.get().is_empty()
                    && list.with(Vec::is_empty)
            },
            || {
                crate::ui::empty_state(
                    icons::branch(MUTED),
                    "spines.empty_title",
                    "spines.empty_subtitle",
                )
                .test_id(crate::test_ids::SPINES_EMPTY)
            },
        ))
        // Main spines list with editorial node-rail cards
        .child(each(
            list,
            |s| s.id.clone(),
            move |item, _| spine_card(state, item),
        ))
        // Dedicated Connections section (only shown when connections exist)
        .child(when(
            move || links.with(|l: &Vec<Link>| !l.is_empty()),
            move || {
                view()
                    .pt_2()
                    .gap_2()
                    .child(
                        crate::ui::disclosure_toggle(
                            "spines.links_a11y",
                            move || {
                                let n = links.with(|l: &Vec<Link>| l.len());
                                crate::i18n::tr_args(
                                    if links_open.get() {
                                        "spines.links_collapse"
                                    } else {
                                        "spines.links_expand"
                                    },
                                    &[("count", &n)],
                                )
                            },
                            move || links_open.get(),
                            move || links_open.update(|v| *v = !*v),
                        )
                        .test_id(crate::test_ids::SPINES_LINKS_TOGGLE),
                    )
                    .child(when(links_open, move || {
                        each(links, |c| c.id.clone(), |item, _| connection(item))
                    }))
            },
        ))
        .child(when(
            move || !spines.notice.get().is_empty(),
            move || view().px_2().child(caption(move || spines.notice.get())),
        ))
}
