use super::{action, body, caption, card, day, heading, motion, theme::*};
use crate::{library::Request, store::Capture};
use murmur_core::Uuid;
use nsh_core::prelude::*;

pub fn toast(state: Capture) -> impl IntoElement {
    when(
        move || state.toast.with(Option::is_some),
        move || {
            let enter = nsh_core::prelude::motion().entering(motion::surface_enter());
            glass_panel(
                view()
                    .test_id(crate::test_ids::TOAST)
                    .absolute()
                    .bottom(move || {
                        if is_desktop_wide() {
                            px(102.0)
                        } else {
                            px(138.0)
                        }
                    })
                    .self_center()
                    .px_4()
                    .py_2()
                    .rounded(px(16.0)),
            )
            .bind_motion(&enter)
            .flex_row()
            .items_center()
            .gap_3()
            .child(
                text(move || {
                    state
                        .toast
                        .get()
                        .map(|t| crate::i18n::tr(t.1))
                        .unwrap_or_default()
                })
                .text_color(INK)
                .text_size(px(14.0)),
            )
            .child(when(
                move || state.toast.get().is_some_and(|(token, _)| token.is_some()),
                move || {
                    action(
                        "afterthoughts.undo",
                        || false,
                        move || {
                            let Some((Some(token), _)) = state.toast.get_untracked() else {
                                return;
                            };
                            let Some(session) = state.session.get() else {
                                return;
                            };
                            let generation = state.generation();
                            state.toast.set(None);
                            state.owner.run(|| {
                                spawn(async move {
                                    let restored = session.recover(token).await.is_ok();
                                    if state.generation() != generation {
                                        return;
                                    }
                                    if restored {
                                        state.cache.thread_revision.update(|n| *n += 1);
                                        state.clear_search_query();
                                        state.notify(None, "toast.restored");
                                    } else {
                                        state.notify(None, "toast.undo_failed");
                                    }
                                })
                            });
                        },
                    )
                    .test_id(crate::test_ids::TOAST_UNDO)
                },
            ))
        },
    )
}

pub fn page(state: Capture) -> impl IntoElement {
    content(state, false)
}

pub fn desktop_section(state: Capture) -> impl IntoElement {
    content(state, true)
}

fn content(state: Capture, show_heading: bool) -> impl IntoElement {
    let cached = state.cache.afterthoughts_cache.get_untracked();
    let items = signal(cached.as_ref().clone());
    let confirm = signal(None::<Uuid>);
    let request = Request::new();
    let listing = Request::new();
    let removed = signal(std::collections::HashSet::<Uuid>::new());
    let busy = move || request.busy.get();
    let load = move || {
        let Some(session) = state.session.get() else {
            return;
        };
        request.error.set("");
        listing.run(async move {
            let rows = session.local_afterthoughts().await?;
            state
                .cache
                .afterthoughts_cache
                .set(std::sync::Arc::new(rows.clone()));
            items.set(rows.clone());
            // Merge cloud afterthoughts asynchronously in the background so UI never blocks on network.
            if session.account_id().is_some() {
                let mut local_rows = rows;
                spawn(async move {
                    if let Ok(remote) = session.cloud_afterthoughts().await {
                        let mut seen: std::collections::HashSet<_> =
                            local_rows.iter().map(|r| r.token).collect();
                        local_rows.extend(remote.into_iter().filter(|r| seen.insert(r.token)));
                        local_rows.sort_by_key(|r| std::cmp::Reverse(r.deleted_ms));
                        local_rows
                            .retain(|r| !removed.with_untracked(|done| done.contains(&r.token)));
                        state
                            .cache
                            .afterthoughts_cache
                            .set(std::sync::Arc::new(local_rows.clone()));
                        items.set(local_rows);
                    }
                });
            }
            Ok(())
        });
    };
    load();
    let apply = move |id: Uuid, restore: bool| {
        let Some(session) = state.session.get() else {
            return;
        };
        request.run(async move {
            if restore {
                session.recover(id).await?;
            } else {
                session.purge(id).await?;
            }
            removed.update(|done| {
                done.insert(id);
            });
            items.update(|rows| rows.retain(|r| r.token != id));
            state
                .cache
                .afterthoughts_cache
                .set(std::sync::Arc::new(items.get_untracked()));
            confirm.set(None);
            state.toast.set(None);
            state.cache.thread_revision.update(|n| *n += 1);
            Ok(())
        });
    };
    scroll().flex_1().child(
        view()
            .w_full()
            .max_w(px(720.0))
            .self_center()
            .px(move || {
                if is_desktop_wide() {
                    px(24.0)
                } else {
                    px(20.0)
                }
            })
            .pt(px(if show_heading { 12.0 } else { 16.0 }))
            .pb_8()
            .gap_4()
            .child(when(
                move || show_heading,
                || {
                    view()
                        .h(px(44.0))
                        .flex_row()
                        .items_center()
                        .child(heading(crate::i18n::s("nav.afterthoughts")))
                },
            ))
            .child(when(
                move || !items.with(Vec::is_empty),
                || caption(crate::i18n::s("afterthoughts.retention_notice")),
            ))
            .child(when(busy, || caption(crate::i18n::s("common.processing"))))
            .child(when(
                move || listing.busy.get() && items.with(Vec::is_empty),
                || caption(crate::i18n::s("afterthoughts.loading")),
            ))
            .child(when(
                move || !listing.error.get().is_empty(),
                move || {
                    view()
                        .gap_2()
                        .child(
                            text(move || crate::i18n::tr(listing.error.get()))
                                .text_size(px(13.5))
                                .text_color(ERROR),
                        )
                        .child(
                            action("common.reload", busy, load)
                                .test_id(crate::test_ids::AFTERTHOUGHTS_RELOAD),
                        )
                },
            ))
            .child(when(
                move || !request.error.get().is_empty(),
                move || {
                    view()
                        .gap_2()
                        .child(
                            text(move || crate::i18n::tr(request.error.get()))
                                .text_size(px(13.5))
                                .text_color(ERROR),
                        )
                        .child(
                            action("common.retry", busy, load)
                                .test_id(crate::test_ids::AFTERTHOUGHTS_RETRY),
                        )
                },
            ))
            .child(when(
                move || {
                    listing.error.get().is_empty()
                        && request.error.get().is_empty()
                        && items.with(Vec::is_empty)
                },
                || {
                    super::empty_state(
                        super::icons::trash(MUTED),
                        "afterthoughts.empty_title",
                        "afterthoughts.retention_notice",
                    )
                    .test_id(crate::test_ids::AFTERTHOUGHTS_EMPTY)
                },
            ))
            .child(each(
                items,
                |r| r.token,
                move |row, _| {
                    let item = row.get_untracked();
                    let id = item.token;
                    let deleted_ms = item.deleted_ms;
                    let image_count = item.images;
                    card()
                        .p_4()
                        .gap_2()
                        .child(caption(move || {
                            let date = crate::i18n::fmt_month_day_hm(day(deleted_ms));
                            let images = if image_count > 0 {
                                crate::i18n::tr_args(
                                    "afterthoughts.image_count_suffix",
                                    &[("count", &image_count)],
                                )
                            } else {
                                String::new()
                            };
                            crate::i18n::tr_args(
                                "afterthoughts.deleted_at",
                                &[("date", &date), ("images", &images)],
                            )
                        }))
                        .child(body(item.text))
                        .child(
                            when(
                                move || confirm.get() == Some(id),
                                move || {
                                    view()
                                        .gap_2()
                                        .child(caption(crate::i18n::s("afterthoughts.purge_warning")))
                                        .child(
                                            view()
                                                .flex_row()
                                                .gap_2()
                                                .child(
                                                    action("common.cancel", busy, move || {
                                                        confirm.set(None)
                                                    })
                                                    .test_id(
                                                        crate::test_ids::AFTERTHOUGHTS_DELETE_CANCEL,
                                                    ),
                                                )
                                                .child(
                                                    action(
                                                        "afterthoughts.confirm_purge",
                                                        busy,
                                                        move || apply(id, false),
                                                    )
                                                    .test_id(
                                                        crate::test_ids::AFTERTHOUGHTS_DELETE_CONFIRM,
                                                    ),
                                                ),
                                        )
                                },
                            )
                            .otherwise(move || {
                                view()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        action("afterthoughts.restore", busy, move || {
                                            apply(id, true)
                                        })
                                        .test_id(crate::test_ids::AFTERTHOUGHTS_RESTORE),
                                    )
                                    .child(
                                        action("afterthoughts.purge", busy, move || {
                                            confirm.set(Some(id))
                                        })
                                        .test_id(crate::test_ids::AFTERTHOUGHTS_DELETE),
                                    )
                            }),
                        )
                },
            )),
    )
}
