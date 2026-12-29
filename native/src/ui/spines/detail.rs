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
                                        text(move || detail.error.get())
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
                                                    "管理脉络",
                                                    || false,
                                                    move || manage_open.update(|v| *v = !*v),
                                                )
                                            },
                                        )),
                                )
                                .child(when(
                                    move || !active.get(),
                                    move || {
                                        view()
                                            .gap_2()
                                            .child(caption("结构已调整，这里保留原来的过程。"))
                                            .child(each(
                                                successors,
                                                |id| id.clone(),
                                                move |item, _| {
                                                    let id = item.get_untracked();
                                                    action(
                                                        "查看调整后的脉络",
                                                        locked,
                                                        move || state.open(Page::Spine(id.clone())),
                                                    )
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
                                                    .label("脉络名称")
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
                                                    .child(primary_action(
                                                        "保存名称",
                                                        move || {
                                                            locked()
                                                                || detail
                                                                    .name
                                                                    .with(|n| n.trim().is_empty())
                                                        },
                                                        move || detail.rename(state),
                                                    ))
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
                                                                    "恢复展示",
                                                                    locked,
                                                                    move || {
                                                                        detail.set_hidden(
                                                                            state, false,
                                                                        )
                                                                    },
                                                                )
                                                            },
                                                        )
                                                        .otherwise(move || {
                                                            action(
                                                                "隐藏脉络",
                                                                locked,
                                                                move || {
                                                                    detail.set_hidden(state, true)
                                                                },
                                                            )
                                                        }),
                                                    ),
                                            )
                                    },
                                ))
                                .child(timeline(state, detail, active))
                                .child(when(
                                    move || predecessors.with(|p| !p.is_empty()),
                                    move || {
                                        view().gap_2().child(caption("此前的完整过程")).child(each(
                                            predecessors,
                                            |id| id.clone(),
                                            move |item, _| {
                                                let id = item.get_untracked();
                                                action(
                                                    "回看调整前的脉络",
                                                    locked,
                                                    move || state.open(Page::Spine(id.clone())),
                                                )
                                            },
                                        ))
                                    },
                                ))
                                .child(each(
                                    connections,
                                    |c| c.id.clone(),
                                    move |item, _| {
                                        card()
                                            .child(subtitle("与其他脉络的联系"))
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
                                                                "我"
                                                            } else {
                                                                "念念"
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
                                                            "调整脉络"
                                                        } else {
                                                            "继续聊聊"
                                                        }
                                                    }))
                                                    .child(
                                                        when(
                                                            move || detail.adjusting.get(),
                                                            move || {
                                                                action(
                                                                    "回到对话",
                                                                    move || detail.busy.get(),
                                                                    move || detail.switch_mode(),
                                                                )
                                                            },
                                                        )
                                                        .otherwise(move || {
                                                            action(
                                                                "调整脉络",
                                                                move || detail.busy.get(),
                                                                move || detail.switch_mode(),
                                                            )
                                                        }),
                                                    ),
                                            )
                                            .child(caption(move || {
                                                if detail.adjusting.get() {
                                                    "说说你想怎么调整，先看建议再确认。"
                                                } else {
                                                    "你的发言会参与后续梳理。"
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
                                                        .element_ref(&editor)
                                                        .multiline(true)
                                                        .label(move || {
                                                            if detail.adjusting.get() {
                                                                "调整请求"
                                                            } else {
                                                                "对话内容"
                                                            }
                                                        })
                                                        .placeholder(move || {
                                                            if detail.adjusting.get() {
                                                                "例如：这两条其实是同一个问题…"
                                                            } else {
                                                                "对这条脉络还有什么想法？"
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
                                                                        "看看调整建议",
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
                                                                },
                                                            )
                                                            .otherwise(move || {
                                                                press_button(
                                                                    button()
                                                                        .accessibility_label("发送")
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
        .gap_3()
        .child(subtitle("发展过程"))
        .child(when(
            move || assertions.with(|a| a.is_empty()),
            || caption("相关依据已撤回，等待重新理解。"),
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
                            item.with(|a| match a.kind {
                                AssertionKind::CurrentState => "念念的归纳",
                                AssertionKind::Summary => "念念的理解",
                            })
                        )
                    }))
                    .child(body(move || item.with(|a| a.text.clone())))
                    .child(crate::ui::disclosure_toggle(
                        "查看依据",
                        move || {
                            let n = item.with(|a| a.evidence.len());
                            if proof_open.get() {
                                format!("收起依据 ({n})")
                            } else {
                                format!("查看依据 ({n})")
                            }
                        },
                        move || proof_open.get(),
                        move || proof_open.update(|v| *v = !*v),
                    ))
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
                                    action("这个联系不准确", locked, move || {
                                        detail.deny(state, id.clone())
                                    })
                                },
                            ))
                    }))
            },
        ))
        .child(when(
            move || assertions.with(|rows| rows.len() > 1),
            move || {
                crate::ui::disclosure_toggle(
                    "更早的理解",
                    move || {
                        let extra = assertions.with(|rows| rows.len().saturating_sub(1));
                        if history_open.get() {
                            "收起早期内容".to_owned()
                        } else {
                            format!("查看更早的理解 ({extra})")
                        }
                    },
                    move || history_open.get(),
                    move || history_open.update(|v| *v = !*v),
                )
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
                    .child(caption("我的调整请求"))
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
                        detail.adjustment.with(|a| {
                            if a.as_ref().is_some_and(|a| !a.new_ids.is_empty()) {
                                "新建议在前，确认后才会生效。"
                            } else {
                                "这次没有新增调整建议。"
                            }
                        })
                    }))
                    .child(action(
                        "继续调整",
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
                    ))
            },
        ))
        .child(when(
            move || proposals.with(|rows| !rows.is_empty()),
            move || {
                view()
                    .gap_2()
                    .child(crate::ui::disclosure_toggle(
                        "调整建议",
                        move || {
                            let n = proposals.with(|rows| rows.len());
                            if detail.suggestions_open.get() {
                                format!("收起调整建议 ({n})")
                            } else {
                                format!("查看调整建议 ({n})")
                            }
                        },
                        move || detail.suggestions_open.get(),
                        move || detail.suggestions_open.update(|v| *v = !*v),
                    ))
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
                        text(move || detail.error.get())
                            .text_size(px(14.))
                            .text_color(ERROR),
                    )
                    .child(action(
                        "重试",
                        move || detail.loading.get() || detail.busy.get(),
                        move || detail.load(state),
                    ))
            },
        ))
}
