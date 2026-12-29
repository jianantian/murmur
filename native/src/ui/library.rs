use super::{
    action, action_with, body, caption, card, date, day, frame, guest_login_card, heading, icons,
    moment, primary_action, subtitle, theme::*,
};
use crate::{
    library::{DeleteTarget, Edit, EditBase, Pages, Record, Request, Topic},
    store::{Capture, Page},
};
mod rhythm;
use murmur_core::library::{Period, Summary};
use murmur_core::{SyncState, WriteKind};
use nsh_base::{button, input};
use nsh_core::prelude::*;
use rhythm::{acoustic_rhythm, summary_originals};

pub(super) fn tags(values: &[String]) -> String {
    values
        .iter()
        .map(|v| format!("#{v}"))
        .collect::<Vec<_>>()
        .join("  ")
}

fn feedback(
    state: Capture,
    request: Request,
    retry: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    view()
        .gap_2()
        .child(when(request.busy, || {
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
        }))
        .child(when(
            move || !request.error.get().is_empty(),
            move || {
                view()
                    .gap_2()
                    .child(
                        text(move || request.error.get())
                            .text_size(px(13.0))
                            .text_color(ERROR),
                    )
                    .child(
                        when(request.unauthorized, move || {
                            primary_action(
                                "重新登录",
                                || false,
                                move || {
                                    state.nav.routes.set(Vec::new());
                                    state.nav.settings_open.set(true);
                                },
                            )
                        })
                        .otherwise(move || action("重试", move || request.busy.get(), retry)),
                    )
            },
        ))
}

fn footer<T: serde::de::DeserializeOwned + Clone + PartialEq + 'static>(
    state: Capture,
    pages: Pages<T>,
    empty_title: &'static str,
    empty_subtitle: &'static str,
    empty_icon: impl Fn() -> AnyElement + Copy + 'static,
) -> impl IntoElement {
    view()
        .px_4()
        .py_4()
        .gap_2()
        .child(feedback(state, pages.request, move || {
            pages.fetch(pages.paging.get_untracked())
        }))
        .child(when(
            move || pages.request.error.get().is_empty() && pages.rows.with(|r| r.is_empty()),
            move || super::empty_state(empty_icon(), empty_title, empty_subtitle),
        ))
        .child(when(
            move || {
                pages.more.get()
                    && pages.request.error.get().is_empty()
                    && !pages.request.busy.get()
            },
            move || {
                action(
                    "加载更多",
                    move || pages.request.busy.get(),
                    move || pages.fetch(true),
                )
            },
        ))
}

pub(super) fn threads(state: Capture) -> AnyElement {
    frame(threads_inner(state)).into_element()
}
fn threads_inner(state: Capture) -> AnyElement {
    let top_inset = 12.;
    let Some(session) = state
        .session
        .get()
        .filter(|_| state.signed_in.get_untracked())
    else {
        return scroll()
            .flex_1()
            .child(
                view()
                    .px_4()
                    .pt(px(top_inset))
                    .pb_8()
                    .child(guest_login_card(
                        "登录后可按话题浏览 AI 自动归类的想法。",
                        move || {
                            state.nav.routes.set(Vec::new());
                            state.nav.settings_open.set(true);
                        },
                    )),
            )
            .into_element();
    };
    let generation = state.generation();
    let pages = Pages::new_cached(session.threads(), state.cache.threads_cache.get_untracked());
    let pulling = signal(false);
    effect(move || {
        let _ = state.cache.thread_revision.get();
        untracked(|| pages.fetch(false));
    });
    effect(move || {
        let rows = pages.rows.get();
        let count = rows.len();
        if state.generation() != generation {
            return;
        }

        if count > 0 || (!pages.request.busy.get() && pages.request.error.get().is_empty()) {
            state.cache.threads_cache.set(rows);
        }
    });
    effect(move || {
        if !pages.request.busy.get() {
            pulling.set(false);
        }
    });
    list(
        move || pages.rows.with(|r| r.len()),
        move |at| {
            let row = computed(move || pages.rows.with(|r| r.get(at.index()).cloned()));
            view().px_4().pb_3().child(
                button()
                    .w_full()
                    .items_start()
                    .p_4()
                    .rounded(px(18.0))
                    .bg(SURFACE)
                    .border_1()
                    .border_color(RULE)
                    .gap_2()
                    .transition()
                    .duration(duration)
                    .hover(|s| s.border_color(RING))
                    .active(|s| s.opacity(0.75))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                    .on_press(move || {
                        if let Some(t) = row.get_untracked() {
                            state.open(Page::Thread(t.id))
                        }
                    })
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(move || {
                                    row.get()
                                        .map(|t| format!("# {}", t.title))
                                        .unwrap_or_default()
                                })
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(editorial_serif())
                                .text_size(px(17.0))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                            )
                            .child(icons::chevron_right(MUTED)),
                    )
                    .child(when(
                        move || row.with(|t| t.as_ref().is_some_and(|t| !t.summary.is_empty())),
                        move || body(move || row.get().map(|t| t.summary).unwrap_or_default()),
                    ))
                    .child(
                        view()
                            .w_full()
                            .pt_1()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                view()
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded_full()
                                    .bg(ACCENT_SOFT)
                                    .child(
                                        text(move || {
                                            row.get()
                                                .map(|t| format!("{} 条记录", t.fragment_count))
                                                .unwrap_or_default()
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(MUTED),
                                    ),
                            )
                            .child(caption(move || {
                                row.get().map(|t| date(&t.updated_at)).unwrap_or_default()
                            })),
                    ),
            )
        },
    )
    .key_at(move |i| pages.rows.with(|r| r.get(i).map(|t| t.id.clone())))
    .header(view().h(px(top_inset + 4.0)))
    .footer(footer(
        state,
        pages,
        "暂无话题",
        "记录积累后会自动归类。",
        || icons::hash(MUTED).into_element(),
    ))
    .on_load_more(move || pages.next())
    .refreshing(move || pulling.get() && pages.request.busy.get())
    .on_refresh(move || {
        pulling.set(true);
        pages.fetch(false);
    })
    .estimated_item_size(px(138.0))
    .flex_1()
    .into_element()
}

pub(super) fn thread(state: Capture, id: &str) -> impl IntoElement {
    let topic = Topic::new(state, id);
    let fragments = computed(move || {
        topic
            .data
            .with(|t| t.as_ref().map(|d| d.fragments.clone()).unwrap_or_default())
    });
    frame(
        scroll().flex_1().child(
            view()
                .p_4()
                .gap_3()
                .child(feedback(state, topic.request, move || {
                    topic.load(state, false)
                }))
                .child(when(
                    move || topic.data.with(|d| d.is_some()),
                    move || {
                        view()
                            .gap_2()
                            .pb_2()
                            .child(heading(move || {
                                topic.data.with(|d| {
                                    d.as_ref()
                                        .map(|d| format!("# {}", d.thread.title))
                                        .unwrap_or_default()
                                })
                            }))
                            .child(body(move || {
                                topic.data.with(|d| {
                                    d.as_ref()
                                        .map(|d| d.thread.summary.clone())
                                        .unwrap_or_default()
                                })
                            }))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .pt_1()
                                    .child(caption(move || {
                                        topic.data.with(|d| {
                                            d.as_ref()
                                                .map(|d| {
                                                    format!("{} 条记录", d.thread.fragment_count)
                                                })
                                                .unwrap_or_default()
                                        })
                                    }))
                                    .child(action_with(
                                        "刷新话题",
                                        move || {
                                            if topic.request.busy.get() {
                                                "整理中…"
                                            } else {
                                                "更新摘要"
                                            }
                                        },
                                        move || topic.request.busy.get(),
                                        move || topic.load(state, true),
                                    )),
                            )
                    },
                ))
                .child(each(
                    fragments,
                    |f| f.id.clone(),
                    move |item, _| {
                        card()
                            .child(caption(move || {
                                item.with(|f| moment(&f.created_at, "%Y-%m-%d %H:%M"))
                            }))
                            .child(when(
                                move || item.with(|f| !f.title.is_empty() && f.title != f.content),
                                move || subtitle(move || item.with(|f| f.title.clone())),
                            ))
                            .child(body(move || item.with(|f| f.content.clone())))
                            .child(when(
                                move || item.with(|f| !f.tags.is_empty()),
                                move || caption(move || item.with(|f| tags(&f.tags))),
                            ))
                    },
                )),
        ),
    )
}

fn period_label(s: &Summary) -> String {
    let start = s.date_range_start.split('T').next().unwrap_or_default();
    let end = s.date_range_end.split('T').next().unwrap_or_default();
    match s.period {
        Period::Daily => format!("日报 · {start}"),
        Period::Weekly => format!("周报 · {start} 至 {end}"),
    }
}

pub(super) fn review(state: Capture) -> AnyElement {
    view()
        .flex_1()
        .w_full()
        .max_w(px(720.0))
        .self_center()
        .child(review_inner(state, false))
        .into_element()
}

/// Full-bleed peer tab view for iOS/narrow windows scrolling underneath the floating Liquid Glass `☰` bar.
pub(super) fn review_tab(state: Capture) -> AnyElement {
    review_inner(state, true)
}

fn review_inner(state: Capture, floating_top: bool) -> AnyElement {
    let top_inset = if floating_top { 62.0 } else { 12.0 };
    let horiz = move || {
        if floating_top {
            px(16.0)
        } else if is_desktop_wide() {
            px(24.0)
        } else {
            px(20.0)
        }
    };
    let Some(session) = state
        .session
        .get()
        .filter(|_| state.signed_in.get_untracked())
    else {
        return scroll()
            .flex_1()
            .child(
                view()
                    .px(horiz)
                    .pt(px(top_inset))
                    .pb_8()
                    .gap_4()
                    .child(when(
                        move || !floating_top,
                        || {
                            view()
                                .h(px(44.0))
                                .flex_row()
                                .items_center()
                                .child(heading("回顾"))
                        },
                    ))
                    .child(acoustic_rhythm(state))
                    .child(guest_login_card(
                        "登录后可生成每日与每周 AI 回顾。",
                        move || {
                            state.nav.routes.set(Vec::new());
                            state.nav.settings_open.set(true);
                        },
                    )),
            )
            .into_element();
    };
    let pages = Pages::new_cached(
        session.summaries(None),
        state.cache.summaries_cache.get_untracked(),
    );
    let pulling = signal(false);
    pages.fetch(false);
    effect(move || {
        let rows = pages.rows.get();
        if !rows.is_empty() {
            state.cache.summaries_cache.set(rows);
        }
    });
    effect(move || {
        if !pages.request.busy.get() {
            pulling.set(false);
        }
    });
    list(
        move || pages.rows.with(|r| r.len()),
        move |at| {
            let row = computed(move || pages.rows.with(|r| r.get(at.index()).cloned()));
            view().px(horiz).pb_3().child(
                view()
                    .p(px(14.0))
                    .rounded(card_radius)
                    .border_curve(BorderCurve::Continuous)
                    .bg(SURFACE)
                    .border_1()
                    .border_color(RULE)
                    .gap_2()
                    .child(
                        text(move || {
                            row.with(|s| s.as_ref().map(period_label).unwrap_or_default())
                        })
                        .text_size(px(11.5))
                        .font_weight(FontWeight(500))
                        .text_color(MUTED),
                    )
                    .child(
                        text(move || row.get().map(|s| s.content).unwrap_or_default())
                            .text_size(px(14.5))
                            .line_height(px(22.0))
                            .text_color(INK),
                    )
                    .child(summary_originals(state, row)),
            )
        },
    )
    .key_at(move |i| pages.rows.with(|r| r.get(i).map(|t| t.id.clone())))
    .header(
        view()
            .px(horiz)
            .pt(px(top_inset))
            .pb_4()
            .gap_4()
            .child(when(
                move || !floating_top,
                || {
                    view()
                        .h(px(44.0))
                        .flex_row()
                        .items_center()
                        .child(heading("回顾"))
                },
            ))
            .child(acoustic_rhythm(state)),
    )
    .footer(footer(
        state,
        pages,
        "暂无回顾",
        "记录积累后，这里会自动生成每日与每周回顾。",
        || icons::calendar(MUTED).into_element(),
    ))
    .on_load_more(move || pages.next())
    .refreshing(move || pulling.get() && pages.request.busy.get())
    .on_refresh(move || {
        pulling.set(true);
        pages.fetch(false);
    })
    .estimated_item_size(px(140.0))
    .flex_1()
    .into_element()
}

pub(super) fn record(
    state: Capture,
    serial: u64,
    local_id: murmur_core::Uuid,
    confirm: bool,
) -> impl IntoElement {
    let record = Record::new(state, serial, local_id, confirm);
    let row = computed(move || record.read(state));
    let menu_open = signal(false);
    // A refresh may replace a clean editor, but a draft must keep its original revision.
    let saved = state.journal.get(&local_id.to_string());
    let initial = saved.and_then(|draft| {
        let (text, version) = draft.base?;
        record.draft.set(draft.content.text);
        Some((text, EditBase::Synced(version)))
    });
    let base = signal(initial);
    effect(move || {
        if record.request.busy.get() && base.with_untracked(Option::is_some) {
            return;
        }
        let Some(item) = row.get() else { return };
        let draft = record.draft.get_untracked();
        if draft != item.text
            && base.with_untracked(|b| b.as_ref().is_some_and(|(text, _)| *text != draft))
        {
            return;
        }
        let source = item
            .fragment
            .map_or(EditBase::Local, |f| EditBase::Synced(f.content_version));
        if draft != item.text {
            record.draft.set(item.text.clone());
        }
        base.set(Some((item.text, source)));
    });
    // Dictation and keyboard edits share one draft. Retain the version at
    // first edit so a background refresh cannot rebase unsaved text.
    effect(move || {
        if record.request.busy.get() || record.composing.get() {
            return;
        }
        let Some((original, source)) = base.get() else {
            return;
        };
        let text = record.draft.get();
        let version = match source {
            EditBase::Synced(v) => v,
            _ => None,
        };
        state.journal.put(
            state,
            local_id.to_string(),
            (original != text).then(|| murmur_core::SavedDraft {
                base: Some((original, version)),
                content: murmur_core::CaptureDraft {
                    text,
                    ..Default::default()
                },
                voice_hash: None,
            }),
        );
    });
    let conflict = computed(move || row.get().and_then(|r| r.conflict));
    let conflicted = move || conflict.with(Option::is_some);
    let deleted = move || row.with(|r| r.as_ref().is_some_and(|item| item.remote_deleted));
    let sync = move || row.with(|r| r.as_ref().map(|r| r.sync));
    let create_conflict = move || sync() == Some(SyncState::CreateConflict);
    let failed_delete = move || sync() == Some(SyncState::Failed(WriteKind::Delete));
    let fork = move || deleted() || create_conflict();
    let unresolved = move || conflicted() || fork() || failed_delete();
    let confirm_delete = move || record.confirm.set(DeleteTarget::capture(state, local_id));
    let resolve = move |local: bool| {
        if let Some(remote) = conflict.get_untracked() {
            let text = if local {
                record.draft.get_untracked().trim().to_owned()
            } else {
                remote.text
            };
            record.apply(
                state,
                serial,
                Edit::Update(EditBase::Resolve(remote.content_version), text),
            );
        }
    };

    let has_remote_fragment = move || {
        state.signed_in.get()
            && !state.snapshot.with(|s| s.needs_login)
            && !failed_delete()
            && row.with(|r| r.as_ref().is_some_and(|r| r.fragment.is_some()))
    };
    let enabled = move || {
        row.with(|r| {
            r.as_ref()
                .and_then(|r| r.fragment.as_ref())
                .is_some_and(|f| f.spine_analysis_enabled)
        })
    };
    let saved_label = move || {
        if state.signed_in.get()
            && state.snapshot.with(|s| !s.needs_login)
            && sync() == Some(SyncState::Synced)
        {
            "已保存"
        } else {
            "已存本机"
        }
    };
    let busy = move || record.request.busy.get();
    let is_dirty = move || {
        !unresolved() && row.with(|r| r.as_ref().is_some_and(|r| r.text != record.draft.get()))
    };
    let save_disabled = move || {
        busy()
            || record.composing.get()
            || record.draft.with(|d| d.trim().is_empty())
            || !is_dirty()
    };
    let save_edit = move || {
        if !save_disabled()
            && let Some((_, source)) = base.get_untracked()
        {
            dismiss_keyboard();
            record.apply(
                state,
                serial,
                Edit::Update(source, record.draft.get_untracked().trim().to_owned()),
            );
        }
    };
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            let active = if serial == 0 {
                state.nav.selected_record.get_untracked() == Some(local_id)
                    && state.nav.routes.with_untracked(|r| r.is_empty())
            } else {
                state
                    .nav
                    .routes
                    .with_untracked(|r| r.last().is_some_and(|t| t.serial == serial))
            };
            if active {
                save_edit();
            }
        },
    );

    frame(
        view()
            .flex_1()
            .child(
                // Minimal top bar inside the note canvas: quiet timestamp on left | Save + ⋯ glass orb on right
                view()
                    .px_5()
                    .pt_2()
                    .pb_2()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(caption(move || {
                        row.with(|r| {
                            r.as_ref()
                                .map(|r| day(r.created_ms).format("%-m月%-d日 · %H:%M").to_string())
                                .unwrap_or_default()
                        })
                    }))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                when(is_dirty, move || {
                                    let enter =
                                        nsh_core::prelude::motion().entering(surface_enter());
                                    press_button(
                                        button()
                                            .accessibility_label("保存修改")
                                            .disabled(save_disabled)
                                            .on_press(save_edit)
                                            .h(px(36.0))
                                            .px_4()
                                            .rounded_full()
                                            .bg(ACCENT)
                                            .items_center()
                                            .justify_center()
                                            .disabled_style(|s| s.opacity(0.4))
                                            .focus_visible(|s| {
                                                s.outline(px(2.0)).outline_color(RING)
                                            }),
                                        0.95,
                                    )
                                    .bind_motion(&enter)
                                    .child(
                                        text("保存")
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight(600))
                                            .text_color(ON_ACCENT),
                                    )
                                })
                                .otherwise(move || {
                                    when(
                                        move || record.saved.get() && !unresolved(),
                                        move || {
                                            let enter = nsh_core::prelude::motion()
                                                .entering(surface_enter());
                                            view()
                                                .bind_motion(&enter)
                                                .h(px(32.0))
                                                .px_3()
                                                .rounded_full()
                                                .bg(ACCENT_SOFT)
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .child(icons::check(INK))
                                                .child(
                                                    text(saved_label)
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight(500))
                                                        .text_color(INK),
                                                )
                                        },
                                    )
                                }),
                            )
                            .child(
                                glass_pill(press_button(
                                    button()
                                        .accessibility_label("更多操作")
                                        .disabled(busy)
                                        .on_press(move || {
                                            dismiss_keyboard();
                                            menu_open.update(|v| *v = !*v);
                                        })
                                        .w(control_height)
                                        .h(control_height)
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(hover_wash()))
                                        .disabled_style(|s| s.opacity(0.45))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                                    0.93,
                                ))
                                .child(icons::more_horizontal(INK)),
                            ),
                    ),
            )
            .child(
                scroll()
                    .flex_1()
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .child(
                        view()
                            .px_5()
                            .pt_2()
                            .pb_10()
                            .gap_4()
                            .child(feedback(state, record.request, move || {
                                record.apply(state, serial, Edit::Read)
                            }))
                            .child(when(failed_delete, move || {
                                card()
                                    .child(subtitle("删除失败"))
                                    .child(caption(
                                        "本机仍保留这条记录。取消删除后将核对云端版本。",
                                    ))
                                    .child(
                                        view()
                                            .flex_row()
                                            .gap_2()
                                            .child(action("重试删除", busy, move || {
                                                record.apply(
                                                    state,
                                                    serial,
                                                    Edit::Retry(SyncState::Failed(
                                                        WriteKind::Delete,
                                                    )),
                                                )
                                            }))
                                            .child(action("取消删除", busy, move || {
                                                record.apply(state, serial, Edit::CancelDelete)
                                            })),
                                    )
                            }))
                            .child(when(
                                move || {
                                    !failed_delete()
                                        && matches!(
                                            sync(),
                                            Some(SyncState::Failed(_) | SyncState::Backoff(_))
                                        )
                                },
                                move || {
                                    card()
                                        .child(subtitle(move || match sync() {
                                            Some(SyncState::Backoff(_)) => {
                                                "同步暂时失败，将自动重试"
                                            }
                                            Some(SyncState::Failed(WriteKind::UploadImage)) => {
                                                "图片未能读取或上传，请检查原图后重试"
                                            }
                                            Some(SyncState::Failed(WriteKind::Create)) => {
                                                "上传失败，原文已保存在本机"
                                            }
                                            Some(SyncState::Failed(WriteKind::Reconcile)) => {
                                                "无法核对云端版本，本机内容已保留"
                                            }
                                            _ => "修改同步失败，本机内容已保留",
                                        }))
                                        .child(action(
                                            "重试同步",
                                            move || busy() || is_dirty() || record.composing.get(),
                                            move || {
                                                if let Some(expected) = sync() {
                                                    record.apply(
                                                        state,
                                                        serial,
                                                        Edit::Retry(expected),
                                                    )
                                                }
                                            },
                                        ))
                                },
                            ))
                            .child(when(fork, move || {
                                card()
                                    .child(subtitle(move || {
                                        if create_conflict() {
                                            "创建冲突"
                                        } else {
                                            "云端记录已删除"
                                        }
                                    }))
                                    .child(caption(move || {
                                        if create_conflict() {
                                            "创建标识已被使用。另存为新记录或丢弃本机副本。"
                                        } else {
                                            "另存仅保留正文和本机图片。接受删除将丢弃本机版本。"
                                        }
                                    }))
                                    .child(
                                        view()
                                            .flex_row()
                                            .gap_2()
                                            .child(action(
                                                "另存为新记录",
                                                move || {
                                                    busy()
                                                        || record.composing.get()
                                                        || record
                                                            .draft
                                                            .with(|d| d.trim().is_empty())
                                                            && !row.with(|r| {
                                                                r.as_ref()
                                                                    .is_some_and(|r| r.has_images)
                                                            })
                                                },
                                                move || {
                                                    record.apply(
                                                        state,
                                                        serial,
                                                        Edit::SaveAsNew(
                                                            record
                                                                .draft
                                                                .get_untracked()
                                                                .trim()
                                                                .to_owned(),
                                                        ),
                                                    )
                                                },
                                            ))
                                            .child(
                                                when(create_conflict, move || {
                                                    action("丢弃本机副本", busy, confirm_delete)
                                                })
                                                .otherwise(move || {
                                                    action("接受删除", busy, confirm_delete)
                                                }),
                                            ),
                                    )
                            }))
                            .child(when(conflicted, move || {
                                card()
                                    .child(subtitle("另一台设备也修改了这条记录"))
                                    .child(caption("云端版本"))
                                    .child(body(move || {
                                        conflict.get().map(|v| v.text).unwrap_or_default()
                                    }))
                                    .child(caption(
                                        "可继续编辑下方的本机版本。选择后，另一版本将被替换。",
                                    ))
                                    .child(
                                        view()
                                            .flex_row()
                                            .gap_2()
                                            .child(action(
                                                "使用本机版本",
                                                move || {
                                                    busy()
                                                        || record.composing.get()
                                                        || record
                                                            .draft
                                                            .with(|d| d.trim().is_empty())
                                                },
                                                move || resolve(true),
                                            ))
                                            .child(action(
                                                "使用云端版本",
                                                move || busy() || record.composing.get(),
                                                move || resolve(false),
                                            )),
                                    )
                            }))
                            // Compact concentric Liquid Glass delete confirmation bubble
                            .child(when(
                                move || record.confirm.get().is_some(),
                                move || {
                                    let enter =
                                        nsh_core::prelude::motion().entering(surface_enter());
                                    view().w_full().items_end().child(
                                        glass_pill(
                                            view()
                                                .p(px(6.0))
                                                .rounded_full()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0)),
                                        )
                                        .bind_motion(&enter)
                                        .child(
                                            press_button(
                                                button()
                                                    .accessibility_label("取消")
                                                    .disabled(busy)
                                                    .on_press(move || record.confirm.set(None))
                                                    .h(px(40.0))
                                                    .px_4()
                                                    .rounded_full()
                                                    .bg(hover_wash())
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(active_wash()))
                                                    .disabled_style(|s| s.opacity(0.45))
                                                    .focus_visible(|s| {
                                                        s.outline(px(2.0)).outline_color(RING)
                                                    }),
                                                0.95,
                                            )
                                            .child(
                                                text("取消")
                                                    .text_size(px(14.0))
                                                    .font_weight(FontWeight(500))
                                                    .text_color(INK),
                                            ),
                                        )
                                        .child(
                                            press_button(
                                                button()
                                                    .accessibility_label("确定删除")
                                                    .disabled(busy)
                                                    .on_press(move || {
                                                        if let Some(target) =
                                                            record.confirm.get_untracked()
                                                        {
                                                            record.apply(
                                                                state,
                                                                serial,
                                                                Edit::Delete(target),
                                                            );
                                                        }
                                                    })
                                                    .h(px(40.0))
                                                    .px_4()
                                                    .rounded_full()
                                                    .bg(ERROR)
                                                    .items_center()
                                                    .justify_center()
                                                    .disabled_style(|s| s.opacity(0.45))
                                                    .focus_visible(|s| {
                                                        s.outline(px(2.0)).outline_color(RING)
                                                    }),
                                                0.95,
                                            )
                                            .child(
                                                text("确定删除")
                                                    .text_size(px(14.0))
                                                    .font_weight(FontWeight(600))
                                                    .text_color(ON_ERROR),
                                            ),
                                        ),
                                    )
                                },
                            ))
                            .child(
                                when(
                                    move || row.with(Option::is_some),
                                    move || {
                                        view()
                                            .gap_3()
                                            // Quiet AI-extracted title (when distinct from body)
                                            .child(when(
                                                move || {
                                                    row.with(|r| {
                                                        r.as_ref().is_some_and(|item| {
                                                            item.fragment.as_ref().is_some_and(
                                                                |f| {
                                                                    !f.title.is_empty()
                                                                        && f.title != item.text
                                                                },
                                                            )
                                                        })
                                                    })
                                                },
                                                move || {
                                                    heading(move || {
                                                        row.with(|r| {
                                                            r.as_ref()
                                                                .and_then(|r| r.fragment.as_ref())
                                                                .map(|f| f.title.clone())
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                },
                                            ))
                                            // Quiet #tags row
                                            .child(when(
                                                move || {
                                                    row.with(|r| {
                                                        r.as_ref()
                                                            .and_then(|r| r.fragment.as_ref())
                                                            .is_some_and(|f| !f.tags.is_empty())
                                                    })
                                                },
                                                move || {
                                                    caption(move || {
                                                        row.with(|r| {
                                                            r.as_ref()
                                                                .and_then(|r| r.fragment.as_ref())
                                                                .map(|f| tags(&f.tags))
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                },
                                            ))
                                            .child(when(unresolved, || caption("本机版本")))
                                            // Direct-edit borderless writing canvas
                                            .child(
                                                input()
                                                    .multiline(true)
                                                    .readonly(move || busy() || failed_delete())
                                                    .max_length(5000)
                                                    .label("编辑记录内容")
                                                    .placeholder("写下你的想法…")
                                                    .placeholder_color(|| color(MUTED))
                                                    .caret_color(|| color(ACCENT))
                                                    .text_color(INK)
                                                    .text_size(px(16.0))
                                                    .min_h(px(240.0))
                                                    .value(move || record.draft.get())
                                                    .on_change(move |s: &str| {
                                                        record.draft.set(s.to_owned());
                                                    })
                                                    .on_composition_change(
                                                        move |c: &Composition| {
                                                            record.composing.set(c.composing)
                                                        },
                                                    ),
                                            )
                                            .child(when(
                                                move || {
                                                    state.snapshot.with(|s| {
                                                        s.entries
                                                            .iter()
                                                            .find(|e| e.local_id == local_id)
                                                            .is_some_and(|e| !e.media.is_empty())
                                                    })
                                                },
                                                move || {
                                                    let items = state.snapshot.with(|s| {
                                                        s.entries
                                                            .iter()
                                                            .find(|e| e.local_id == local_id)
                                                            .map(|e| e.media.clone())
                                                            .unwrap_or_default()
                                                    });
                                                    view().pt_2().child(
                                                        super::media::card_media_grid(state, items),
                                                    )
                                                },
                                            ))
                                    },
                                )
                                .otherwise(move || caption("记录已不在时间线中。")),
                            ),
                    ),
            )
            // Bottom voice dictation dock inside Record Detail editor
            .child(
                view().px_4().pb_4().pt_2().items_end().child(
                    when(
                        move || state.voice.phase.get() != crate::voice::Phase::Text,
                        move || {
                            let enter = nsh_core::prelude::motion().entering(surface_enter());
                            view()
                                .w_full()
                                .max_w(px(440.0))
                                .bind_motion(&enter)
                                .child(super::voice::controls(state.voice))
                        },
                    )
                    .otherwise(move || {
                        glass_pill(press_button(
                            button()
                                .accessibility_label("语音输入")
                                .disabled(move || {
                                    busy() || failed_delete() || !state.signed_in.get()
                                })
                                .on_press(move || state.voice.open_for_draft(state, record.draft))
                                .w(px(48.0))
                                .h(px(48.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(hover_wash()))
                                .disabled_style(|s| s.opacity(0.4))
                                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                            0.93,
                        ))
                        .child(icons::mic(19.0, INK))
                    }),
                ),
            )
            // Tap-outside backdrop when ⋯ menu is open
            .child(when(menu_open, move || {
                view()
                    .on_press(move || menu_open.set(false))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
            }))
            // Floating Liquid Glass ⋯ dropdown menu anchored top-right
            .child(when(menu_open, move || {
                let enter = nsh_core::prelude::motion().entering(super::motion::menu_swell());
                view()
                    .absolute()
                    .top(px(54.0))
                    .right(px(20.0))
                    .w(px(212.0))
                    .child(
                        glass_panel(view().p_1().rounded(menu_radius).gap_1())
                            .bind_motion(&enter)
                            .child(super::menu_item(
                                "回到时间线",
                                "回到时间线",
                                icons::back(MUTED),
                                false,
                                busy,
                                move || {
                                    menu_open.set(false);
                                    state.locate(local_id);
                                },
                            ))
                            .child(when(is_dirty, move || {
                                let confirming = signal(false);
                                when(confirming, move || {
                                    view()
                                        .p_2()
                                        .gap_1()
                                        .child(caption("放弃未保存的修改？"))
                                        .child(super::menu_item(
                                            "取消还原",
                                            "取消还原",
                                            icons::close(MUTED),
                                            false,
                                            busy,
                                            move || confirming.set(false),
                                        ))
                                        .child(super::menu_item(
                                            "确认还原",
                                            "确认还原",
                                            icons::sync_orbital(ERROR),
                                            true,
                                            move || busy() || record.composing.get(),
                                            move || {
                                                let Some(item) = row.get_untracked() else {
                                                    return;
                                                };
                                                let source =
                                                    item.fragment.map_or(EditBase::Local, |f| {
                                                        EditBase::Synced(f.content_version)
                                                    });
                                                base.set(Some((item.text.clone(), source)));
                                                record.draft.set(item.text);
                                                menu_open.set(false);
                                            },
                                        ))
                                })
                                .otherwise(move || {
                                    super::menu_item(
                                        "还原正文",
                                        "还原正文",
                                        icons::sync_orbital(MUTED),
                                        false,
                                        move || busy() || record.composing.get(),
                                        move || confirming.set(true),
                                    )
                                })
                            }))
                            .child(when(has_remote_fragment, move || {
                                view()
                                    .gap_1()
                                    .child(super::menu_item(
                                        "脉络参与设置",
                                        move || {
                                            if enabled() {
                                                "不参与脉络梳理"
                                            } else {
                                                "重新参与脉络梳理"
                                            }
                                        },
                                        icons::branch(MUTED),
                                        false,
                                        busy,
                                        move || {
                                            menu_open.set(false);
                                            record.apply(
                                                state,
                                                serial,
                                                Edit::Participation(!enabled()),
                                            );
                                        },
                                    ))
                                    .child(view().mx_2().h(px(1.0)).bg(RULE))
                            }))
                            .child(super::menu_item(
                                "删除记录",
                                "删除记录",
                                icons::trash(ERROR),
                                true,
                                move || busy() || failed_delete(),
                                move || {
                                    menu_open.set(false);
                                    if let Some(target) = DeleteTarget::capture(state, local_id) {
                                        if target.requires_confirmation(state) {
                                            record.confirm.set(Some(target));
                                        } else {
                                            record.apply(state, serial, Edit::Delete(target));
                                        }
                                    }
                                },
                            )),
                    )
            })),
    )
}
