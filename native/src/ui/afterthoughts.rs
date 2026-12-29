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
                    .absolute()
                    .bottom(px(102.0))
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
                text(move || state.toast.get().map(|t| t.1).unwrap_or(""))
                    .text_color(INK)
                    .text_size(px(14.0)),
            )
            .child(when(
                move || state.toast.get().is_some_and(|(token, _)| token.is_some()),
                move || {
                    action(
                        "撤销",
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
                                        state.notify(None, "已恢复记录");
                                    } else {
                                        state.notify(None, "未能撤销，请在余念中重试");
                                    }
                                })
                            });
                        },
                    )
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
                        .child(heading("余念"))
                },
            ))
            .child(when(
                move || !items.with(Vec::is_empty),
                || caption("删除的记录在这里保留 30 天，之后将永久删除。"),
            ))
            .child(when(busy, || caption("处理中…")))
            .child(when(
                move || listing.busy.get() && items.with(Vec::is_empty),
                || caption("正在读取余念…"),
            ))
            .child(when(
                move || !listing.error.get().is_empty(),
                move || {
                    view()
                        .gap_2()
                        .child(
                            text(move || listing.error.get())
                                .text_size(px(13.5))
                                .text_color(ERROR),
                        )
                        .child(action("重新加载", busy, load))
                },
            ))
            .child(when(
                move || !request.error.get().is_empty(),
                move || {
                    view()
                        .gap_2()
                        .child(
                            text(move || request.error.get())
                                .text_size(px(13.5))
                                .text_color(ERROR),
                        )
                        .child(action("重试", busy, load))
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
                        "这里没有遗落的念头",
                        "删除的记录在这里保留 30 天，之后将永久删除。",
                    )
                },
            ))
            .child(each(
                items,
                |r| r.token,
                move |row, _| {
                    let item = row.get_untracked();
                    let id = item.token;
                    let date = day(item.deleted_ms).format("%-m月%-d日 %H:%M").to_string();
                    let images = if item.images > 0 {
                        format!(" · {} 张图", item.images)
                    } else {
                        String::new()
                    };
                    card()
                        .p_4()
                        .gap_2()
                        .child(caption(format!("{date} 删除{images}")))
                        .child(body(item.text))
                        .child(
                            when(
                                move || confirm.get() == Some(id),
                                move || {
                                    view().gap_2().child(caption("永久删除后无法恢复。")).child(
                                        view()
                                            .flex_row()
                                            .gap_2()
                                            .child(action("取消", busy, move || {
                                                confirm.set(None)
                                            }))
                                            .child(action("确认永久删除", busy, move || {
                                                apply(id, false)
                                            })),
                                    )
                                },
                            )
                            .otherwise(move || {
                                view()
                                    .flex_row()
                                    .gap_2()
                                    .child(action("恢复", busy, move || apply(id, true)))
                                    .child(action("永久删除", busy, move || {
                                        confirm.set(Some(id))
                                    }))
                            }),
                        )
                },
            )),
    )
}
