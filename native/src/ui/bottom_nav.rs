//! B2 Frameless Liquid Glass bottom navigation bar & top-left account popover for Murmur mobile.
//!
//! - Zero outer glass container (frameless B2 rail sitting directly on `PAPER`), leaving the
//!   capture capsule above as the sole primary floating Liquid Glass instrument.
//! - True UI-thread traveling Liquid Glass droplet (`68×38pt`, native `GlassEffect::Regular.interactive()`)
//!   with underdamped spring glide, liquid bloom-and-settle swell on tap, and 1:1 horizontal
//!   finger-scrubbing with rubber-band edge damping.
//! - Always pinned at the bottom (never hides on scroll).
use super::{account, icons, motion, theme::*};
use crate::{
    account::Command,
    store::{Capture, Page, Section},
};
use murmur_core::Loading;
use nsh_base::button;
use nsh_core::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

const RAIL_WIDTH: f32 = 300.0;
const SLOT_WIDTH: f32 = RAIL_WIDTH / 3.0;
const DROPLET_WIDTH: f32 = 68.0;
const DROPLET_HEIGHT: f32 = 38.0;
const RAIL_HEIGHT: f32 = 44.0;

const SLOT_0_X: f32 = (SLOT_WIDTH - DROPLET_WIDTH) * 0.5;
const SLOT_1_X: f32 = SLOT_WIDTH + (SLOT_WIDTH - DROPLET_WIDTH) * 0.5;
const SLOT_2_X: f32 = SLOT_WIDTH * 2.0 + (SLOT_WIDTH - DROPLET_WIDTH) * 0.5;

fn slot_x(section: Section) -> f32 {
    match section {
        Section::Spines => SLOT_1_X,
        Section::Review => SLOT_2_X,
        Section::Timeline | Section::Afterthoughts => SLOT_0_X,
    }
}

fn nearest_section(projected_x: f32) -> Section {
    if projected_x < (SLOT_0_X + SLOT_1_X) * 0.5 {
        Section::Timeline
    } else if projected_x < (SLOT_1_X + SLOT_2_X) * 0.5 {
        Section::Spines
    } else {
        Section::Review
    }
}

fn tab_button(
    id: &'static str,
    name_key: &'static str,
    active: impl Fn() -> bool + Copy + 'static,
    badge: impl Fn() -> bool + Copy + 'static,
    icon: impl IntoElement,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(id)
        .accessibility_label(crate::i18n::a11y(name_key))
        .on_press(on_press)
        .w(px(SLOT_WIDTH))
        .h(px(RAIL_HEIGHT))
        .rounded_full()
        .items_center()
        .justify_center()
        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
        .child(
            view()
                .relative()
                .items_center()
                .justify_center()
                .scale(move || {
                    if reduce_motion() {
                        1.0_f32
                    } else if active() {
                        1.10_f32
                    } else {
                        0.95_f32
                    }
                })
                .transition_transform()
                .duration(motion::fast)
                .ease_spring(motion::snappy())
                .child(icon)
                .child(when(badge, || {
                    view()
                        .absolute()
                        .top(px(-2.0))
                        .right(px(-5.0))
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(ERROR)
                })),
        )
}

/// Always-visible B2 frameless icon bar with traveling Liquid Glass droplet & horizontal scrubbing.
pub(super) fn bar(state: Capture) -> impl IntoElement {
    let initial_x = slot_x(state.nav.section.get_untracked());
    let droplet_x = animated_value(initial_x);
    let droplet_scale = animated_value(1.0_f32);
    let dragging = signal(false);
    let from_pan = Rc::new(Cell::new(false));
    let from_pan_effect = from_pan.clone();
    let last_section = stored(state.nav.section.get_untracked());
    let bloom_gen = stored(0u64);

    // Rubber-band edge resistance past the first and third icon slots on the native UI thread.
    let bounded_x = droplet_x.interpolate(
        &[SLOT_0_X - 48.0, SLOT_0_X, SLOT_2_X, SLOT_2_X + 48.0],
        &[SLOT_0_X - 12.0, SLOT_0_X, SLOT_2_X, SLOT_2_X + 12.0],
    );

    // Sync section changes (tap or keyboard/back) into liquid droplet glide + surface-tension bloom.
    effect(move || {
        let next = state.nav.section.get();
        let prev = last_section.get();
        last_section.replace(next);
        if from_pan_effect.take() || dragging.get_untracked() {
            return;
        }
        let target = slot_x(next);
        if reduce_motion() {
            droplet_x.set(target);
            droplet_scale.set(1.0);
        } else {
            let _ = droplet_x.spring(target, motion::droplet(None));
            if prev != next {
                let epoch = bloom_gen.get() + 1;
                bloom_gen.replace(epoch);
                let _ = droplet_scale.spring(1.15, motion::droplet_swell());
                spawn(async move {
                    let _ =
                        background(tokio::time::sleep(std::time::Duration::from_millis(95))).await;
                    if bloom_gen.get() == epoch && !dragging.get_untracked() {
                        let _ = droplet_scale.spring(1.0, motion::droplet(None));
                    }
                });
            }
        }
    });

    let has_proposal = move || {
        state
            .spines
            .view
            .get()
            .as_ref()
            .as_ref()
            .is_some_and(|v| !v.proposals.is_empty())
    };

    view().w_full().items_center().pb(px(6.0)).child(
        view()
            .relative()
            .w(px(RAIL_WIDTH))
            .h(px(RAIL_HEIGHT))
            .flex_row()
            .items_center()
            .pan_values(Some(&droplet_x), None)
            .pan_activation(
                nsh_core::PanActivation::default()
                    .active_offset_x(px(6.0))
                    .fail_offset_y(px(12.0)),
            )
            .on_pan_start(move |_: &nsh_core::element::PanEvent| {
                dragging.set(true);
                bloom_gen.replace(bloom_gen.get() + 1);
                if !reduce_motion() {
                    let _ = droplet_scale.spring(1.16, motion::droplet_swell());
                }
            })
            .on_pan_end(move |e: &nsh_core::element::PanEvent| {
                dragging.set(false);
                let prev = state.nav.section.get_untracked();
                let current = e.value_x.unwrap_or_else(|| slot_x(prev));
                let projected = current + e.velocity_x * 0.08;
                let chosen = if e.cancelled {
                    prev
                } else {
                    nearest_section(projected)
                };
                if chosen != prev {
                    from_pan.set(true);
                    state.select_section(chosen);
                    if state.nav.section.get_untracked() == prev {
                        from_pan.set(false);
                    }
                }
                let actual = state.nav.section.get_untracked();
                if actual != prev {
                    haptic(Haptic::Selection);
                }
                let target = slot_x(actual);
                if reduce_motion() {
                    droplet_x.set(target);
                    droplet_scale.set(1.0);
                } else {
                    let _ = droplet_x.spring(target, motion::droplet(Some(e.velocity_x)));
                    let _ = droplet_scale.spring(1.0, motion::droplet(None));
                }
            })
            // Traveling Liquid Glass Droplet Lens (68×38pt, native UI-thread 120fps)
            .child(
                glass_droplet(
                    view()
                        .pointer_events(PointerEvents::None)
                        .absolute()
                        .top(px((RAIL_HEIGHT - DROPLET_HEIGHT) * 0.5))
                        .left_0()
                        .w(px(DROPLET_WIDTH))
                        .h(px(DROPLET_HEIGHT))
                        .rounded_full(),
                )
                .bind_translate_x(&bounded_x)
                .bind_scale(&droplet_scale),
            )
            .child({
                let active = move || {
                    state.nav.section.get() == Section::Timeline
                        && state.nav.routes.with(|r| r.is_empty())
                };
                tab_button(
                    crate::test_ids::NAV_TIMELINE,
                    "nav.timeline",
                    active,
                    || false,
                    icons::nav_murmur_sized(22.0, active),
                    move || {
                        if state.nav.section.get_untracked() != Section::Timeline {
                            haptic(Haptic::Selection);
                        }
                        state.select_section(Section::Timeline);
                    },
                )
            })
            .child({
                let active = move || {
                    state.nav.section.get() == Section::Spines
                        && state.nav.routes.with(|r| r.is_empty())
                };
                tab_button(
                    crate::test_ids::NAV_SPINES,
                    "nav.spines",
                    active,
                    has_proposal,
                    icons::nav_spines_sized(22.0, active),
                    move || {
                        let prev = state.nav.section.get_untracked();
                        state.select_section(Section::Spines);
                        if state.nav.section.get_untracked() != prev {
                            haptic(Haptic::Selection);
                        }
                    },
                )
            })
            .child({
                let active = move || {
                    state.nav.section.get() == Section::Review
                        && state.nav.routes.with(|r| r.is_empty())
                };
                tab_button(
                    crate::test_ids::NAV_REVIEW,
                    "nav.review",
                    active,
                    || false,
                    icons::nav_review_sized(22.0, active),
                    move || {
                        let prev = state.nav.section.get_untracked();
                        state.select_section(Section::Review);
                        if state.nav.section.get_untracked() != prev {
                            haptic(Haptic::Selection);
                        }
                    },
                )
            }),
    )
}

/// Top-left Liquid Glass account & secondary menu popover (hosts 余念, 设置, sync, and sign-in/out).
pub(super) fn account_popover(state: Capture) -> impl IntoElement {
    when(state.nav.user_menu_open, move || {
        let enter = nsh_core::prelude::motion().entering(motion::menu_swell());
        let afterthoughts_active = move || {
            state.nav.routes.with(|r| {
                r.last()
                    .is_some_and(|t| t.page == crate::store::Page::Afterthoughts)
            })
        };
        view()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .z_index(40)
            .child(
                view()
                    .on_press(move || state.nav.user_menu_open.set(false))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0(),
            )
            .child(
                view().absolute().top(px(60.0)).left(px(16.0)).child(
                    glass_panel(
                        view()
                            .w(px(228.0))
                            .p(px(6.0))
                            .rounded(px(22.0))
                            .gap(px(2.0)),
                    )
                    .bind_motion(&enter)
                    .child(
                        // Profile & quick orbital sync row
                        view()
                            .px(px(10.0))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(account::avatar(state, 32.0, 12.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(1.0))
                                            .child(
                                                text(move || {
                                                    account::name(state, "account.not_signed_in")
                                                })
                                                .text_size(px(14.0))
                                                .font_weight(FontWeight(500))
                                                .text_color(INK)
                                                .truncate(),
                                            )
                                            .child(
                                                text(move || account::status(state))
                                                    .text_size(px(11.5))
                                                    .text_color(MUTED)
                                                    .truncate(),
                                            ),
                                    ),
                            )
                            .child(when(state.signed_in, move || {
                                press_button(
                                    button()
                                        .test_id(crate::test_ids::USER_MENU_SYNC)
                                        .accessibility_label(crate::i18n::a11y("nav.sync_now"))
                                        .disabled(move || {
                                            state.busy.get()
                                                || state.snapshot.with(|s| s.loading.is_some())
                                        })
                                        .on_press(move || {
                                            state.nav.user_menu_open.set(false);
                                            state.sync(Loading::Refresh);
                                        })
                                        .w(px(36.0))
                                        .h(px(36.0))
                                        .rounded_full()
                                        .bg(hover_wash())
                                        .items_center()
                                        .justify_center()
                                        .disabled_style(|s| s.opacity(0.4))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                                    0.92,
                                )
                                .child(icons::sync_orbital(INK))
                            })),
                    )
                    .child(view().mx(px(10.0)).my(px(2.0)).h(px(1.0)).bg(RULE))
                    .child(
                        super::menu_item(
                            "nav.afterthoughts",
                            crate::i18n::s("nav.afterthoughts"),
                            icons::nav_afterthoughts(afterthoughts_active),
                            false,
                            || false,
                            move || {
                                state.nav.user_menu_open.set(false);
                                state.toast.set(None);
                                state.open(Page::Afterthoughts);
                            },
                        )
                        .test_id(crate::test_ids::NAV_AFTERTHOUGHTS),
                    )
                    .child(
                        super::menu_item(
                            "nav.settings",
                            crate::i18n::s("nav.settings"),
                            icons::settings(MUTED),
                            false,
                            || false,
                            move || {
                                state.nav.user_menu_open.set(false);
                                state.nav.settings_open.set(true);
                            },
                        )
                        .test_id(crate::test_ids::USER_MENU_SETTINGS),
                    )
                    .child(view().mx(px(10.0)).my(px(2.0)).h(px(1.0)).bg(RULE))
                    .child(
                        when(state.signed_in, move || {
                            super::menu_item(
                                "nav.sign_out",
                                crate::i18n::s("nav.sign_out"),
                                icons::log_out(ERROR),
                                true,
                                move || {
                                    state.busy.get()
                                        || state.editor.saving.get()
                                        || state.editor.has_draft()
                                },
                                move || {
                                    state.nav.user_menu_open.set(false);
                                    state.command(Command::Logout);
                                },
                            )
                            .test_id(crate::test_ids::USER_MENU_LOGOUT)
                        })
                        .otherwise(move || {
                            super::menu_item(
                                "nav.sign_in",
                                crate::i18n::s("nav.sign_in"),
                                icons::sync_orbital(INK),
                                false,
                                || false,
                                move || {
                                    state.nav.user_menu_open.set(false);
                                    state.nav.settings_open.set(true);
                                },
                            )
                            .test_id(crate::test_ids::USER_MENU_LOGIN)
                        }),
                    ),
                ),
            )
    })
}
