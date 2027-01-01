//! One spine in full: how it developed, what it connects to, and the
//! conversation about it.
use super::{
    action, body, caption, card, date, evidence_list, frame, heading, primary_action,
    proposal_card, subtitle,
};
use crate::ui::icons;
use crate::{
    spines::Detail,
    store::{Capture, Page},
    ui::theme::*,
};
use murmur_core::spines::{AssertionKind, Speaker, SpineDetail, Status, Visibility};
use nsh_base::{button, input};
use nsh_core::prelude::*;

/// What the page's spine holds, read in a binding.
fn read<T>(detail: &Detail, f: impl FnOnce(&SpineDetail) -> T) -> Option<T> {
    let spine = detail.spine.get();
    spine.as_ref().as_ref().map(f)
}

pub(in crate::ui) fn content(state: Capture, serial: u64, detail: Detail) -> impl IntoElement {
    let manage_open = signal(false);

    let loaded = computed(move || read(&detail, |_| ()).is_some());
    let active =
        computed(move || read(&detail, |d| d.spine.status == Status::Active).unwrap_or(false));
    let title = computed(move || read(&detail, |d| d.spine.title.clone()).unwrap_or_default());
    let successors =
        computed(move || read(&detail, |d| d.spine.successor_ids.clone()).unwrap_or_default());
    let predecessors =
        computed(move || read(&detail, |d| d.spine.predecessor_ids.clone()).unwrap_or_default());
    let connections =
        computed(move || read(&detail, |d| d.connections.clone()).unwrap_or_default());
    let messages = computed(move || read(&detail, |d| d.messages.clone()).unwrap_or_default());
    let locked = move || detail.busy.get() || detail.loading.get();
    // The shortcut sends for the page in front only: a page below keeps its draft.
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if state
                .nav
                .routes
                .with_untracked(|r| r.last().is_some_and(|t| t.serial == serial))
            {
                detail.send(state);
            }
        },
    );
    // A message that arrives brings the conversation into view.
    let scroller = element_ref();
    let content = element_ref();
    let result = element_ref();
    let editor = element_ref();
    let seen = stored(None::<usize>);
    // Measure after the result is mounted. Both views share the same scroll
    // offset, so the difference remains valid even in a long conversation.
    effect(move || {
        if detail.adjustment.with(Option::is_some) {
            spawn(async move {
                let _ = next_frame().await;
                if let (Some(top), Some(target)) = (content.measure().await, result.measure().await)
                {
                    scroller.scroll_to_offset(
                        px((target.page.y.0 - top.page.y.0 - 12.).max(0.)),
                        !reduce_motion(),
                    );
                }
            });
        }
    });
    effect(move || {
        if let Some(count) = read(&detail, |d| d.messages.len()) {
            if seen.get().is_some_and(|n| count > n)
                && detail.adjustment.with_untracked(Option::is_none)
            {
                scroller.scroll_to_end(!reduce_motion());
            }
            seen.replace(Some(count));
        }
    });
    frame(
        view()
            .flex_1()
            .child(when(move || !loaded.get(), move || status(state, detail)))
            .child(when(
                move || loaded.get(),
                move || {
                    scroll()
                        .flex_1()
                        .element_ref(&scroller)
                        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                        .child(
                            view()
                                .element_ref(&content)
                                .p_5()
                                .pb_6()
                                .gap_4()
                                .child(when(
                                    move || !detail.error.get().is_empty(),
                                    move || {
                                        text(move || crate::i18n::tr(detail.error.get()))
                                            .text_size(px(14.))
                                            .text_color(ERROR)
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w_0()
                                                .child(heading(move || title.get())),
                                        )
                                        .child(when(
                                            move || active.get(),
                                            move || {
                                                action(
                                                    "spines.manage",
                                                    || false,
                                                    move || manage_open.update(|v| *v = !*v),
                                                )
                                                .test_id(crate::test_ids::SPINE_MANAGE)
                                            },
                                        )),
                                )
                                .child(when(
                                    move || !active.get(),
                                    move || {
                                        view()
                                            .gap_2()
                                            .child(caption(crate::i18n::s(
                                                "spines.archived_notice",
                                            )))
                                            .child(each(
                                                successors,
                                                |id| id.clone(),
                                                move |item, _| {
                                                    let id = item.get_untracked();
                                                    action(
                                                        "spines.view_successor",
                                                        locked,
                                                        move || state.open(Page::Spine(id.clone())),
                                                    )
                                                    .test_id(crate::test_ids::SPINE_SUCCESSOR)
                                                },
                                            ))
                                    },
                                ))
                                .child(when(
                                    move || active.get() && manage_open.get(),
                                    move || {
                                        card()
                                            .child(
                                                input()
                                                    .test_id(crate::test_ids::SPINE_RENAME_INPUT)
                                                    .label(crate::i18n::s("spines.name_label"))
                                                    .placeholder(move || title.get())
                                                    .placeholder_color(|| color(MUTED))
                                                    .caret_color(|| color(ACCENT))
                                                    .value(move || detail.name.get())
                                                    .readonly(locked)
                                                    .max_length(200)
                                                    .on_change(move |s: &str| {
                                                        detail.name.set(s.to_owned())
                                                    })
                                                    .on_submit(move |_: &str| detail.rename(state))
                                                    .on_composition_change(
                                                        move |c: &Composition| {
                                                            detail.composing.set(c.composing)
                                                        },
                                                    )
                                                    .h(px(46.))
                                                    .px_3()
                                                    .rounded(px(12.))
                                                    .border_1()
                                                    .border_color(RULE)
                                                    .bg(PAPER)
                                                    .text_size(px(15.))
                                                    .text_color(INK),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        primary_action(
                                                            "spines.save_name",
                                                            move || {
                                                                locked()
                                                                    || detail
                                                                        .name
                                                                        .with(|n| n.trim().is_empty())
                                                            },
                                                            move || detail.rename(state),
                                                        )
                                                        .test_id(crate::test_ids::SPINE_RENAME_SAVE),
                                                    )
                                                    .child(
                                                        when(
                                                            move || {
                                                                read(&detail, |d| {
                                                                    d.spine.visibility
                                                                        == Visibility::Hidden
                                                                })
                                                                .unwrap_or(false)
                                                            },
                                                            move || {
                                                                action(
                                                                    "spines.restore_visibility",
                                                                    locked,
                                                                    move || {
                                                                        detail.set_hidden(
                                                                            state, false,
                                                                        )
                                                                    },
                                                                )
                                                                .test_id(
                                                                    crate::test_ids::SPINE_RESTORE,
                                                                )
                                                            },
                                                        )
                                                        .otherwise(move || {
                                                            action(
                                                                "spines.hide",
                                                                locked,
                                                                move || {
                                                                    detail.set_hidden(state, true)
                                                                },
                                                            )
                                                            .test_id(crate::test_ids::SPINE_HIDE)
                                                        }),
                                                    ),
                                            )
                                    },
                                ))
                                .child(timeline(state, detail, active))
                                .child(when(
                                    move || predecessors.with(|p| !p.is_empty()),
                                    move || {
                                        view()
                                            .gap_2()
                                            .child(caption(crate::i18n::s(
                                                "spines.predecessors_heading",
                                            )))
                                            .child(each(
                                                predecessors,
                                                |id| id.clone(),
                                                move |item, _| {
                                                    let id = item.get_untracked();
                                                    action(
                                                        "spines.view_predecessor",
                                                        locked,
                                                        move || state.open(Page::Spine(id.clone())),
                                                    )
                                                    .test_id(crate::test_ids::SPINE_PREDECESSOR)
                                                },
                                            ))
                                    },
                                ))
                                .child(each(
                                    connections,
                                    |c| c.id.clone(),
                                    move |item, _| {
                                        card()
                                            .child(subtitle(crate::i18n::s(
                                                "spines.connections_heading",
                                            )))
                                            .child(body(move || item.with(|c| c.text.clone())))
                                            .child(evidence_list(
                                                state,
                                                computed(move || item.with(|c| c.evidence.clone())),
                                            ))
                                    },
                                ))
                                .child(when(
                                    move || active.get(),
                                    move || {
                                        view()
                                            .gap_3()
                                            .child(each(
                                                messages,
                                                |m| m.id.clone(),
                                                move |item, _| {
                                                    card()
                                                        .bg(move || {
                                                            if item
                                                                .with(|m| m.role == Speaker::User)
                                                            {
                                                                OWN
                                                            } else {
                                                                SURFACE
                                                            }
                                                        })
                                                        .child(caption(move || {
                                                            if item
                                                                .with(|m| m.role == Speaker::User)
                                                            {
                                                                crate::i18n::tr("spines.speaker_me")
                                                            } else {
                                                                crate::i18n::tr(
                                                                    "spines.speaker_murmur",
                                                                )
                                                            }
                                                        }))
                                                        .child(body(move || {
                                                            item.with(|m| m.content.clone())
                                                        }))
                                                        .child(evidence_list(
                                                            state,
                                                            computed(move || {
                                                                item.with(|m| m.evidence.clone())
                                                            }),
                                                        ))
                                                },
                                            ))
                                            .child(suggestions(
                                                state, detail, result, editor, scroller,
                                            ))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(subtitle(move || {
                                                        if detail.adjusting.get() {
                                                            crate::i18n::tr("spines.adjust_title")
                                                        } else {
                                                            crate::i18n::tr("spines.chat_title")
                                                        }
                                                    }))
                                                    .child(
                                                        when(
                                                            move || detail.adjusting.get(),
                                                            move || {
                                                                action(
                                                                    "spines.back_to_chat",
                                                                    move || detail.busy.get(),
                                                                    move || detail.switch_mode(),
                                                                )
                                                                .test_id(
                                                                    crate::test_ids::SPINE_ADJUST_BACK_CHAT,
                                                                )
                                                            },
                                                        )
                                                        .otherwise(move || {
                                                            action(
                                                                "spines.adjust_title",
                                                                move || detail.busy.get(),
                                                                move || detail.switch_mode(),
                                                            )
                                                            .test_id(
                                                                crate::test_ids::SPINE_ADJUST_TOGGLE,
                                                            )
                                                        }),
                                                    ),
                                            )
                                            .child(caption(move || {
                                                if detail.adjusting.get() {
                                                    crate::i18n::tr("spines.adjust_hint")
                                                } else {
                                                    crate::i18n::tr("spines.chat_hint")
                                                }
                                            }))
                                            .child(
                                                glass_panel(
                                                    view()
                                                        .relative()
                                                        .w_full()
                                                        .p_3()
                                                        .gap_2()
                                                        .rounded(px(20.))
                                                        .overflow_hidden(),
                                                )
                                                .child(
                                                    input()
                                                        .test_id(crate::test_ids::SPINE_CHAT_INPUT)
                                                        .element_ref(&editor)
                                                        .multiline(true)
                                                        .label(move || {
                                                            if detail.adjusting.get() {
                                                                crate::i18n::tr(
                                                                    "spines.adjust_input_label",
                                                                )
                                                            } else {
                                                                crate::i18n::tr(
                                                                    "spines.chat_input_label",
                                                                )
                                                            }
                                                        })
                                                        .placeholder(move || {
                                                            if detail.adjusting.get() {
                                                                crate::i18n::tr(
                                                                    "spines.adjust_placeholder",
                                                                )
                                                            } else {
                                                                crate::i18n::tr(
                                                                    "spines.chat_placeholder",
                                                                )
                                                            }
                                                        })
                                                        .placeholder_color(|| color(MUTED))
                                                        .caret_color(|| color(ACCENT))
                                                        .value(move || detail.draft.get())
                                                        .readonly(locked)
                                                        .max_length(10000)
                                                        .on_change(move |s: &str| {
                                                            detail.draft.set(s.to_owned())
                                                        })
                                                        .on_composition_change(
                                                            move |c: &Composition| {
                                                                detail.composing.set(c.composing)
                                                            },
                                                        )
                                                        .min_h(px(56.))
                                                        .max_h(px(140.))
                                                        .px_1()
                                                        .py_1()
                                                        .text_size(px(15.5))
                                                        .text_color(INK),
                                                )
                                                .child(
                                                    view()
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_end()
                                                        .child(
                                                            when(
                                                                move || detail.adjusting.get(),
                                                                move || {
                                                                    primary_action(
                                                                        "spines.adjust_submit",
                                                                        move || {
                                                                            locked()
                                                                                || detail
                                                                                    .draft
                                                                                    .with(|d| {
                                                                                        d.trim()
                                                                                        .is_empty()
                                                                                    })
                                                                        },
                                                                        move || detail.send(state),
                                                                    )
                                                                    .test_id(
                                                                        crate::test_ids::SPINE_ADJUST_SUBMIT,
                                                                    )
                                                                },
                                                            )
                                                            .otherwise(move || {
                                                                press_button(
                                                                    button()
                                                                        .test_id(
                                                                            crate::test_ids::SPINE_CHAT_SEND,
                                                                        )
                                                                        .accessibility_label(
                                                                            crate::i18n::a11y(
                                                                                "spines.send_a11y",
                                                                            ),
                                                                        )
                                                                        .disabled(move || {
                                                                            locked()
                                                                                || detail
                                                                                    .draft
                                                                                    .with(|d| {
                                                                                        d.trim()
                                                                                        .is_empty()
                                                                                    })
                                                                        })
                                                                        .on_press(move || {
                                                                            detail.send(state)
                                                                        })
                                                                        .w(px(44.0))
                                                                        .h(px(44.0))
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .disabled_style(|s| {
                                                                            s.opacity(0.35)
                                                                        })
                                                                        .focus_visible(|s| {
                                                                            s.outline(px(2.0))
                                                                                .outline_color(RING)
                                                                        }),
                                                                    0.92,
                                                                )
                                                                .child(
                                                                    view()
                                                                        .w(px(34.0))
                                                                        .h(px(34.0))
                                                                        .rounded_full()
                                                                        .bg(SEND)
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .child(icons::send(
                                                                            ON_SEND,
                                                                        )),
                                                                )
                                                            }),
                                                        ),
                                                )
                                                .child(crate::ui::shaders::border_beam_overlay(
                                                    20.0,
                                                    0.45,
                                                    move || detail.busy.get(),
                                                    false,
                                                )),
                                            )
                                    },
                                )),
                        )
                },
            )),
    )
}

fn timeline(state: Capture, detail: Detail, active: Memo<bool>) -> impl IntoElement {
    let history_open = signal(false);
    let locked = move || detail.busy.get() || detail.loading.get();
    let assertions = computed(move || {
        let mut rows = read(&detail, |d| d.spine.assertions.clone()).unwrap_or_default();
        rows.reverse();
        rows.sort_by_cached_key(|a| {
            std::cmp::Reverse(chrono::DateTime::parse_from_rfc3339(&a.created_at).ok())
        });
        rows
    });
    let visible = computed(move || {
        assertions.with(|rows| {
            if history_open.get() {
                rows.clone()
            } else {
                rows.iter().take(1).cloned().collect()
            }
        })
    });
    view()
        .test_id(crate::test_ids::SPINE_DETAIL_TIMELINE)
        .gap_3()
        .child(subtitle(crate::i18n::s("spines.timeline_heading")))
        .child(when(
            move || assertions.with(|a| a.is_empty()),
            || caption(crate::i18n::s("spines.evidence_retracted")),
        ))
        .child(each(
            visible,
            |a| a.id.clone(),
            move |item, _| {
                let id = item.get_untracked().id;
                let proof_open = signal(false);
                card()
                    .child(caption(move || {
                        format!(
                            "{} · {}",
                            date(&item.with(|a| a.created_at.clone())),
                            crate::i18n::tr(item.with(|a| match a.kind {
                                AssertionKind::CurrentState => "spines.assertion_current",
                                AssertionKind::Summary => "spines.assertion_summary",
                            }))
                        )
                    }))
                    .child(body(move || item.with(|a| a.text.clone())))
                    .child(
                        crate::ui::disclosure_toggle(
                            "spines.evidence_a11y",
                            move || {
                                let n = item.with(|a| a.evidence.len());
                                if proof_open.get() {
                                    crate::i18n::tr_args(
                                        "spines.evidence_collapse",
                                        &[("count", &n)],
                                    )
                                } else {
                                    crate::i18n::tr_args("spines.evidence_expand", &[("count", &n)])
                                }
                            },
                            move || proof_open.get(),
                            move || proof_open.update(|v| *v = !*v),
                        )
                        .test_id(crate::test_ids::SPINE_ASSERTION_EVIDENCE),
                    )
                    .child(when(proof_open, move || {
                        let id = id.clone();
                        view()
                            .gap_2()
                            .child(evidence_list(
                                state,
                                computed(move || item.with(|a| a.evidence.clone())),
                            ))
                            .child(when(
                                move || active.get(),
                                move || {
                                    let id = id.clone();
                                    action("spines.deny_link", locked, move || {
                                        detail.deny(state, id.clone())
                                    })
                                    .test_id(crate::test_ids::SPINE_ASSERTION_DENY)
                                },
                            ))
                    }))
            },
        ))
        .child(when(
            move || assertions.with(|rows| rows.len() > 1),
            move || {
                crate::ui::disclosure_toggle(
                    "spines.earlier_a11y",
                    move || {
                        let extra = assertions.with(|rows| rows.len().saturating_sub(1));
                        if history_open.get() {
                            crate::i18n::tr("spines.earlier_collapse")
                        } else {
                            crate::i18n::tr_args("spines.earlier_expand", &[("count", &extra)])
                        }
                    },
                    move || history_open.get(),
                    move || history_open.update(|v| *v = !*v),
                )
                .test_id(crate::test_ids::SPINE_EARLIER)
            },
        ))
}

fn suggestions(
    state: Capture,
    detail: Detail,
    result: ElementRef,
    editor: ElementRef,
    scroller: ElementRef,
) -> impl IntoElement {
    let locked = move || detail.busy.get() || detail.loading.get();
    let proposals = computed(move || {
        let mut rows = read(&detail, |d| {
            d.proposals
                .iter()
                .filter(|p| p.spine_ids.contains(&d.spine.id))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        detail.adjustment.with(|a| {
            if let Some(a) = a {
                rows.sort_by_key(|p| !a.new_ids.contains(&p.id));
            }
        });
        rows
    });
    view()
        .element_ref(&result)
        .gap_2()
        .child(when(
            move || detail.adjustment.with(Option::is_some),
            move || {
                view()
                    .gap_1()
                    .child(caption(crate::i18n::s("spines.my_adjust_request")))
                    .child(
                        text(move || {
                            detail
                                .adjustment
                                .with(|a| a.as_ref().map(|a| a.request.clone()).unwrap_or_default())
                        })
                        .text_size(px(15.))
                        .text_color(INK)
                        .truncate(),
                    )
                    .child(caption(move || {
                        crate::i18n::tr(detail.adjustment.with(|a| {
                            if a.as_ref().is_some_and(|a| !a.new_ids.is_empty()) {
                                "spines.adjust_new_first"
                            } else {
                                "spines.adjust_no_new"
                            }
                        }))
                    }))
                    .child(
                        action(
                            "spines.continue_adjust",
                            move || locked() || detail.composing.get(),
                            move || {
                                if !detail.adjusting.get_untracked() {
                                    detail.switch_mode();
                                }
                                if detail.draft.with_untracked(String::is_empty)
                                    && let Some(a) = detail.adjustment.get_untracked()
                                {
                                    detail.draft.set(a.request);
                                }
                                scroller.scroll_to_end(!reduce_motion());
                                editor.focus();
                            },
                        )
                        .test_id(crate::test_ids::SPINE_ADJUST_CONTINUE),
                    )
            },
        ))
        .child(when(
            move || proposals.with(|rows| !rows.is_empty()),
            move || {
                view()
                    .gap_2()
                    .child(
                        crate::ui::disclosure_toggle(
                            "spines.proposals_a11y",
                            move || {
                                let n = proposals.with(|rows| rows.len());
                                if detail.suggestions_open.get() {
                                    crate::i18n::tr_args(
                                        "spines.proposals_collapse",
                                        &[("count", &n)],
                                    )
                                } else {
                                    crate::i18n::tr_args(
                                        "spines.proposals_expand",
                                        &[("count", &n)],
                                    )
                                }
                            },
                            move || detail.suggestions_open.get(),
                            move || detail.suggestions_open.update(|v| *v = !*v),
                        )
                        .test_id(crate::test_ids::SPINE_PROPOSALS_TOGGLE),
                    )
                    .child(when(detail.suggestions_open, move || {
                        each(
                            proposals,
                            |p| p.id.clone(),
                            move |item, _| {
                                let is_new = move || {
                                    detail.adjustment.with(|a| {
                                        a.as_ref().map(|a| item.with(|p| a.new_ids.contains(&p.id)))
                                    })
                                };
                                proposal_card(state, item, is_new, locked, move |accept: bool| {
                                    detail.decide(state, item.get_untracked().id, accept)
                                })
                            },
                        )
                    }))
            },
        ))
}

/// What the page shows until the spine is read.
fn status(state: Capture, detail: Detail) -> impl IntoElement {
    view()
        .p_5()
        .gap_3()
        .child(when(
            move || detail.loading.get(),
            || {
                view()
                    .py_2()
                    .gap_2()
                    .opacity(0.55)
                    .child(
                        view()
                            .w(px(140.0))
                            .h(px(10.0))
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
            move || !detail.error.get().is_empty(),
            move || {
                view()
                    .gap_2()
                    .child(
                        text(move || crate::i18n::tr(detail.error.get()))
                            .text_size(px(14.))
                            .text_color(ERROR),
                    )
                    .child(
                        action(
                            "common.retry",
                            move || detail.loading.get() || detail.busy.get(),
                            move || detail.load(state),
                        )
                        .test_id(crate::test_ids::SPINE_DETAIL_RETRY),
                    )
            },
        ))
}
