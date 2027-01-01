//! The spine pages: an overview, a spine in full, and the source of a quote.
pub(super) mod detail;
pub(super) mod overview;
pub(super) mod source;

use super::{action, action_with, caption, icons, motion, primary_action, theme::*};
use super::{body, card, date, frame, heading, subtitle};
use crate::store::{Capture, Page};
use murmur_core::spines::{Evidence, Operation, Proposal, Speaker, Spine, Visibility};
use nsh_base::button;
use nsh_core::prelude::*;

/// A connection as the overview lists it: with the titles it joins.
#[derive(Clone, PartialEq)]
pub(super) struct Link {
    pub id: String,
    pub hint: String,
    pub text: String,
}

fn own_words(e: &Evidence) -> bool {
    e.speaker == Speaker::User && !matches!(e.attribution.as_deref(), Some("assistant" | "other"))
}

/// Where a quote comes from, and when it was said.
fn provenance(e: &Evidence) -> String {
    let mut out = String::new();
    if e.speaker == Speaker::Assistant || e.attribution.as_deref() == Some("assistant") {
        out.push_str(&crate::i18n::tr("spines.attr.ai"));
    } else if e.attribution.as_deref() == Some("other") {
        out.push_str(&crate::i18n::tr("spines.attr.other"));
    } else if own_words(e) {
        out.push_str(&crate::i18n::tr("spines.attr.user"));
    }
    if e.temporal_scope.as_deref() == Some("past") {
        out.push_str(&crate::i18n::tr("spines.temporal.past"));
    }
    if e.stance.as_deref() == Some("denied") {
        out.push_str(&crate::i18n::tr("spines.stance.rejected"));
    } else if e.stance.as_deref() == Some("uncertain") {
        out.push_str(&crate::i18n::tr("spines.stance.uncertain"));
    }
    out.push_str(&date(&e.created_at));
    out.push_str(&crate::i18n::tr("spines.view_full_record_suffix"));
    out
}

/// The quotes behind a statement; each opens the record it was taken from.
fn evidence_list(state: Capture, items: Memo<Vec<Evidence>>) -> impl IntoElement {
    each(
        items,
        |e| (e.source_id.clone(), e.start, e.end, e.content_hash.clone()),
        move |item, _| {
            button()
                .w_full()
                .items_start()
                .min_h(px(44.))
                .gap_1()
                .py_1()
                .pl_3()
                .border_l(px(2.))
                .border_color(RULE)
                .transition()
                .duration(duration)
                .hover(|s| s.border_color(RING))
                .active(|s| s.opacity(0.75))
                .focus_visible(|s| s.outline(px(2.)).outline_color(RING))
                .on_press(move || state.open(Page::Source(item.get_untracked())))
                .child(
                    text(move || format!("“{}”", item.with(|e| e.quote.clone())))
                        .font_family(editorial_serif())
                        .text_size(px(16.))
                        .line_height(px(25.))
                        .text_color(move || if item.with(own_words) { INK } else { MUTED }),
                )
                .child(caption(move || provenance(&item.get())))
        },
    )
}

/// A change of structure the server proposes; nothing changes until it is
/// confirmed.
fn proposal_card(
    state: Capture,
    item: ReadSignal<Proposal>,
    is_new: impl Fn() -> Option<bool> + Copy + 'static,
    busy: impl Fn() -> bool + Clone + 'static,
    decide: impl Fn(bool) + Clone + 'static,
) -> impl IntoElement {
    let evidence = computed(move || item.with(|p| p.evidence.clone()));
    let show_evidence = signal(false);
    let keep = decide.clone();
    let before = computed(move || item.with(|p| p.before.clone()));
    let after = computed(move || item.with(|p| p.replacements.clone()));
    let enter = nsh_core::prelude::motion().entering(motion::card_enter());
    card()
        .relative()
        .overflow_hidden()
        .bind_motion(&enter)
        .border_1()
        .border_color(RULE)
        .gap_3()
        .child(super::shaders::border_beam_overlay(
            18.0,
            0.18,
            || true,
            true,
        ))
        // Label pre-existing decisions separately from this round of suggestions.
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(when(
                    move || is_new().is_some(),
                    move || {
                        caption(move || {
                            crate::i18n::tr(if is_new() == Some(true) {
                                "spines.proposal.new"
                            } else {
                                "spines.proposal.existing"
                            })
                        })
                    },
                ))
                .child(
                    text(move || {
                        crate::i18n::tr(match item.with(|p| p.operation.clone()) {
                            Operation::Rename => "spines.proposal.rename",
                            Operation::Merge => "spines.proposal.merge",
                            Operation::Split => "spines.proposal.split",
                        })
                    })
                    .text_size(px(14.0))
                    .font_weight(FontWeight(600))
                    .text_color(INK),
                ),
        )
        // One-line reason
        .child(
            text(move || item.with(|p| p.reason.clone()))
                .text_size(px(13.5))
                .line_height(px(20.0))
                .text_color(MUTED),
        )
        // Compact Before -> After diff block
        .child(
            view()
                .p_3()
                .rounded(px(12.0))
                .bg(PAPER)
                .border_1()
                .border_color(RULE)
                .gap_2()
                .child(
                    view()
                        .gap_1()
                        .child(
                            text(crate::i18n::s("spines.proposal.before"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight(500))
                                .text_color(MUTED),
                        )
                        .child(each(
                            before,
                            |o| (o.title.clone(), o.summary.clone()),
                            |item, _| {
                                text(move || item.with(|o| o.title.clone()))
                                    .text_size(px(14.0))
                                    .text_color(MUTED)
                            },
                        )),
                )
                .child(view().h(px(1.0)).bg(RULE))
                .child(
                    view()
                        .gap_1()
                        .child(
                            text(crate::i18n::s("spines.proposal.after"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(each(
                            after,
                            |r| (r.title.clone(), r.summary.clone()),
                            |item, _| {
                                view()
                                    .gap(px(2.0))
                                    .child(
                                        text(move || item.with(|r| r.title.clone()))
                                            .font_family(editorial_serif())
                                            .text_size(px(15.5))
                                            .font_weight(FontWeight(600))
                                            .text_color(INK),
                                    )
                                    .child(when(
                                        move || item.with(|r| !r.summary.is_empty()),
                                        move || {
                                            text(move || item.with(|r| r.summary.clone()))
                                                .text_size(px(13.0))
                                                .line_height(px(19.0))
                                                .text_color(MUTED)
                                        },
                                    ))
                            },
                        )),
                ),
        )
        .child(when(
            move || item.with(|p| p.result_visibility == Some(Visibility::Hidden)),
            || caption(crate::i18n::s("spines.proposal.keep_hidden")),
        ))
        // Collapsible evidence quotes so overview stays scannable
        .child(when(
            move || evidence.with(|e| !e.is_empty()),
            move || {
                view()
                    .gap_2()
                    .child(
                        button()
                            .test_id(crate::test_ids::SPINE_PROPOSAL_EVIDENCE)
                            .accessibility_label(crate::i18n::a11y("spines.proposal.evidence_a11y"))
                            .min_h(px(44.))
                            .on_press(move || show_evidence.update(|v| *v = !*v))
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                text(move || {
                                    let n = evidence.with(|e| e.len());
                                    crate::i18n::tr_args(
                                        if show_evidence.get() {
                                            "spines.proposal.evidence_collapse"
                                        } else {
                                            "spines.proposal.evidence_expand"
                                        },
                                        &[("count", &n)],
                                    )
                                })
                                .text_size(px(12.5))
                                .text_color(MUTED),
                            ),
                    )
                    .child(when(show_evidence, move || evidence_list(state, evidence)))
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .pt_1()
                .child(
                    action("spines.proposal.keep", busy.clone(), move || {
                        keep.clone()(false)
                    })
                    .test_id(crate::test_ids::SPINE_PROPOSAL_KEEP),
                )
                .child(
                    primary_action("spines.proposal.confirm", busy, move || decide(true))
                        .test_id(crate::test_ids::SPINE_PROPOSAL_CONFIRM),
                ),
        )
}

/// A spine as the overview lists it: editorial thread card with left node-rail.
// Source time is distinct from the time the model wrote an assertion.
fn last_record(s: &Spine) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    s.assertions
        .iter()
        .flat_map(|a| &a.evidence)
        .filter(|e| own_words(e))
        .filter_map(|e| chrono::DateTime::parse_from_rfc3339(&e.created_at).ok())
        .max()
}

fn spine_card(state: Capture, item: ReadSignal<Spine>) -> impl IntoElement {
    let id = item.get_untracked().id;
    let is_hidden = move || item.with(|s| s.visibility == Visibility::Hidden);
    press_button(
        button()
            .w_full()
            .items_start()
            .p_4()
            .rounded(card_radius)
            .border_curve(BorderCurve::Continuous)
            .bg(SURFACE)
            .border_1()
            .border_color(RULE)
            .hover(|s| s.bg(CARD_HOVER).border_color(RING))
            .focus_visible(|s| s.outline(px(2.)).outline_color(RING))
            .on_press(move || state.open(Page::Spine(id.clone()))),
        0.992,
    )
    .child(
        view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap_3()
            // Left vertical node-rail visually expressing an evolving spine
            .child(
                view()
                    .w(px(10.0))
                    .pt(px(7.0))
                    .items_center()
                    .child(
                        view()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded_full()
                            .bg(move || if is_hidden() { MUTED } else { INK }),
                    )
                    .child(
                        view()
                            .flex_1()
                            .w(px(1.5))
                            .mt(px(4.0))
                            .rounded_full()
                            .bg(RULE),
                    ),
            )
            // Right content column
            .child(
                view()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                text(move || {
                                    let mut title = item.with(|s| s.title.clone());
                                    if is_hidden() {
                                        title.push_str(&crate::i18n::tr("spines.hidden_suffix"));
                                    }
                                    title
                                })
                                .flex_1()
                                .min_w_0()
                                .font_family(editorial_serif())
                                .text_size(px(17.5))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                            )
                            .child(icons::chevron_right(MUTED)),
                    )
                    .child(
                        text(move || {
                            item.with(|s| {
                                s.assertions
                                    .iter()
                                    .max_by_key(|a| {
                                        chrono::DateTime::parse_from_rfc3339(&a.created_at).ok()
                                    })
                                    .map(|a| a.text.clone())
                            })
                            .unwrap_or_else(|| crate::i18n::tr("spines.waiting_reunderstand"))
                        })
                        .text_size(px(14.0))
                        .line_height(px(21.5))
                        .text_color(MUTED),
                    )
                    .child(when(
                        move || item.with(last_record).is_some(),
                        move || {
                            caption(move || {
                                item.with(last_record)
                                    .map(|at| {
                                        let formatted = crate::i18n::fmt_ymd_spaced(
                                            at.with_timezone(&chrono::Local),
                                        );
                                        crate::i18n::tr_args(
                                            "spines.last_record",
                                            &[("date", &formatted)],
                                        )
                                    })
                                    .unwrap_or_default()
                            })
                        },
                    )),
            ),
    )
}

fn connection(item: ReadSignal<Link>) -> impl IntoElement {
    view()
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(SURFACE)
        .border_1()
        .border_color(RULE)
        .gap_2()
        .child(
            view().flex_row().items_center().child(
                view()
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(ACCENT_SOFT)
                    .child(
                        text(move || item.with(|c| c.hint.clone()))
                            .text_size(px(11.5))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                    ),
            ),
        )
        .child(
            text(move || item.with(|c| c.text.clone()))
                .text_size(px(14.0))
                .line_height(px(21.0))
                .text_color(MUTED),
        )
}
