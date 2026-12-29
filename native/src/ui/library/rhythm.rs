//! Read-only navigation from the three-week waveform and review periods to local records.
use super::{Capture, Page, Summary, action, action_with, caption, card, day};
use crate::ui::{shaders, theme::*};
use chrono::{Duration, Local, NaiveDate};
use nsh_base::button;
use nsh_core::prelude::*;

const DAYS: usize = 21;

fn scrub_day(start: usize, dx: f32, width: f32) -> usize {
    (start as f32 + (dx / width.max(1.)).round()).clamp(0., (DAYS - 1) as f32) as usize
}

/// Murmur's signature 21-day acoustic waveform rhythm card inside 「回顾」.
pub(super) fn acoustic_rhythm(state: Capture) -> impl IntoElement {
    let selected = signal(DAYS - 1);
    // Only the marker and count follow the finger. Rebuild the record list on release.
    let preview = signal(None::<usize>);
    let highlighted = move || preview.get().unwrap_or_else(|| selected.get());
    let cell_width = stored(1.0_f32);
    let mark = move |idx| {
        if preview
            .get_untracked()
            .unwrap_or_else(|| selected.get_untracked())
            != idx
        {
            haptic(Haptic::Selection);
        }
        preview.set(Some(idx));
    };
    let expanded = signal(false);
    let days = computed(move || {
        let today = Local::now().date_naive();
        let mut counts = [0usize; DAYS];
        state.snapshot.with(|s| {
            for e in s.entries.iter() {
                let d = day(e.created_ms).date_naive();
                let diff = today.signed_duration_since(d).num_days();
                if (0..DAYS as i64).contains(&diff) {
                    counts[DAYS - 1 - diff as usize] += 1;
                }
            }
        });
        (0..DAYS)
            .map(|i| {
                let date = today - Duration::days((DAYS - 1 - i) as i64);
                (date, counts[i])
            })
            .collect::<Vec<_>>()
    });

    card()
        .p_5()
        .gap_4()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(shaders::mono_voice_ring(44.0, move || {
                            days.with(|list| {
                                let active = list.iter().filter(|(_, c)| *c > 0).count() as f32;
                                (0.18 + (active / DAYS as f32) * 0.72).clamp(0.18, 0.90)
                            })
                        }))
                        .child(
                            view()
                                .gap(px(2.0))
                                .child(caption("近三周思绪声纹"))
                                .child(when(
                                    move || days.with(|list| list.iter().any(|(_, c)| *c > 0)),
                                    move || {
                                        text(move || {
                                            days.with(|list| {
                                                let total: usize =
                                                    list.iter().map(|(_, c)| *c).sum();
                                                let active =
                                                    list.iter().filter(|(_, c)| *c > 0).count();
                                                format!("{total} 条念头 · {active} 天留痕")
                                            })
                                        })
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK)
                                    },
                                )),
                        ),
                )
                .child(
                    view().items_end().gap(px(2.0)).child(
                        text(move || {
                            let idx = highlighted();
                            days.with(|list| {
                                list.get(idx)
                                    .map(|(d, n)| format!("{} · {n} 条", d.format("%-m月%-d日")))
                                    .unwrap_or_default()
                            })
                        })
                        .text_size(px(12.5))
                        .font_weight(FontWeight(600))
                        .text_color(INK),
                    ),
                ),
        )
        .child(
            view()
                .h(px(56.0))
                .flex_row()
                .items_center()
                .justify_between()
                .children((0..DAYS).map(move |idx| {
                    let down = stored(None::<(f32, f32)>);
                    view()
                        .flex_1()
                        .h_full()
                        .test_id(&format!("rhythm-{idx}"))
                        .on_layout(move |b: &nsh_core::Bounds<Points>| {
                            cell_width.replace(b.size.width.0);
                        })
                        .pan_activation(
                            nsh_core::PanActivation::default()
                                .active_offset_x(px(5.))
                                .fail_offset_y(px(10.)),
                        )
                        .on_touch(move |e: &nsh_core::TouchEvent| {
                            let Some(finger) = e.points.first() else {
                                return;
                            };
                            let (x, y) = (finger.page.x.0, finger.page.y.0);
                            match e.phase {
                                nsh_core::TouchPhase::Start => {
                                    down.replace(Some((x, y)));
                                }
                                nsh_core::TouchPhase::Move => {
                                    if let Some((x0, y0)) = down.get() {
                                        let dx = x - x0;
                                        if preview.get_untracked().is_none() && (y - y0).abs() > 10.
                                        {
                                            down.replace(None);
                                        } else if dx.abs() > 5. || preview.get_untracked().is_some()
                                        {
                                            mark(scrub_day(idx, dx, cell_width.get()));
                                        }
                                    }
                                }
                                nsh_core::TouchPhase::Cancel | nsh_core::TouchPhase::End => {
                                    down.replace(None);
                                    preview.set(None);
                                }
                            }
                        })
                        .on_pan_end(move |e: &nsh_core::element::PanEvent| {
                            preview.set(None);
                            if !e.cancelled {
                                selected.set(scrub_day(idx, e.translation.x.0, cell_width.get()));
                                expanded.set(true);
                            }
                        })
                        .child(
                            button()
                                .w_full()
                                .accessibility_label(move || {
                                    Some(SharedString::from(days.with(|list| {
                                        let (date, count) = list[idx];
                                        format!(
                                            "查看{}，{count} 条记录",
                                            date.format("%Y年%-m月%-d日")
                                        )
                                    })))
                                })
                                .on_press(move || {
                                    expanded.set(
                                        selected.get_untracked() != idx
                                            || !expanded.get_untracked(),
                                    );
                                    selected.set(idx);
                                    haptic(Haptic::Selection);
                                })
                                .h_full()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .child(
                                    view()
                                        .w(px(3.0))
                                        .h(move || {
                                            let c =
                                                days.with(|l| l.get(idx).map(|x| x.1).unwrap_or(0));
                                            let h = match c {
                                                0 => 4.0,
                                                1 => 14.0,
                                                2 => 26.0,
                                                3 => 36.0,
                                                _ => 46.0,
                                            };
                                            px(h)
                                        })
                                        .rounded_full()
                                        .bg(move || if highlighted() == idx { ERROR } else { INK })
                                        .opacity(move || {
                                            let c =
                                                days.with(|l| l.get(idx).map(|x| x.1).unwrap_or(0));
                                            if highlighted() == idx {
                                                1.0_f32
                                            } else if c == 0 {
                                                0.2_f32
                                            } else {
                                                0.45_f32
                                            }
                                        })
                                        .transition_all()
                                        .duration(duration),
                                )
                                .child(
                                    view()
                                        .w(px(4.0))
                                        .h(px(4.0))
                                        .rounded_full()
                                        .bg(ERROR)
                                        .opacity(move || {
                                            if highlighted() == idx {
                                                1.0_f32
                                            } else {
                                                0.0_f32
                                            }
                                        }),
                                ),
                        )
                })),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(move || {
                    days.with(|l| {
                        l.first()
                            .map(|(d, _)| d.format("%-m/%-d").to_string())
                            .unwrap_or_default()
                    })
                }))
                .child(when(
                    move || days.with(|l| l.iter().any(|(_, c)| *c > 0)),
                    || caption("滑动查看每天的记录"),
                ))
                .child(caption("今日")),
        )
        .child(when(
            move || state.partial_history(),
            move || {
                view()
                    .gap_1()
                    .child(caption(move || {
                        state.snapshot.with(|s| {
                            if s.needs_login {
                                "仅统计本机记录，请重新登录"
                            } else if s.loading.is_some() {
                                "正在同步，暂时只统计本机记录"
                            } else if s.page_error.is_some() {
                                "同步失败，暂时只统计本机记录"
                            } else {
                                "历史尚未同步完整，仅统计本机记录"
                            }
                        })
                    }))
                    .child(when(
                        move || {
                            state
                                .snapshot
                                .with(|s| !s.needs_login && s.loading.is_none())
                        },
                        move || {
                            action(
                                "同步更早记录",
                                || false,
                                move || state.sync(murmur_core::Loading::SyncAll),
                            )
                        },
                    ))
            },
        ))
        .child(when(expanded, move || {
            originals(
                state,
                computed(move || {
                    let d = days.with(|v| v[selected.get()].0);
                    Some((d, d))
                }),
                true,
            )
        }))
}

type PeriodRange = (NaiveDate, NaiveDate);

fn period_range(summary: &Summary) -> Option<PeriodRange> {
    let parse = |s: &str| s.split('T').next()?.parse::<NaiveDate>().ok();
    let start = parse(&summary.date_range_start)?;
    let end = parse(&summary.date_range_end)?;
    (start <= end).then_some((start, end))
}

// Summaries carry dates, not source IDs. Show the local timeline for that
// period without implying these are exact citations of the generated text.
fn originals(
    state: Capture,
    range: Memo<Option<PeriodRange>>,
    single_day: bool,
) -> impl IntoElement {
    let limit = signal(6usize);
    effect(move || {
        range.get();
        limit.set(6);
    });
    let notes = computed(move || {
        let Some((start, end)) = range.get() else {
            return Vec::new();
        };
        let take = limit.get();
        state.snapshot.with(|s| {
            s.entries
                .iter()
                .filter_map(|e| {
                    let stamp = day(e.created_ms);
                    if !(start..=end).contains(&stamp.date_naive()) {
                        return None;
                    }
                    let preview = if e.text.is_empty() {
                        format!("{} 张图片", e.media.len())
                    } else {
                        e.text.chars().take(64).collect()
                    };
                    Some((
                        e.local_id,
                        format!(
                            "{}  {preview}",
                            stamp.format(if single_day {
                                "%H:%M"
                            } else {
                                "%-m月%-d日 %H:%M"
                            })
                        ),
                    ))
                })
                .take(take + 1)
                .collect::<Vec<_>>()
        })
    });
    let visible =
        computed(move || notes.with(|n| n.iter().take(limit.get()).cloned().collect::<Vec<_>>()));
    view()
        .gap_1()
        .child(when(
            move || !single_day && state.partial_history(),
            || caption("历史尚未同步完整，仅展示本机记录"),
        ))
        .child(when(
            move || notes.with(Vec::is_empty),
            move || {
                caption(if single_day {
                    "本机还没有这一天的记录"
                } else {
                    "本机还没有这段时间的记录"
                })
            },
        ))
        .child(each(
            visible,
            |n| n.0,
            move |row, _| {
                button()
                    .accessibility_label(if single_day {
                        "打开当日记录"
                    } else {
                        "打开同期记录"
                    })
                    .w_full()
                    .min_h(px(44.))
                    .justify_center()
                    .on_press(move || {
                        state.open(Page::Record {
                            local_id: row.get_untracked().0,
                            confirm: false,
                        })
                    })
                    .child(
                        text(move || row.get().1)
                            .text_size(px(14.))
                            .text_color(INK)
                            .truncate(),
                    )
            },
        ))
        .child(when(
            move || notes.with(|n| n.len() > limit.get()),
            move || action("更多记录", || false, move || limit.update(|n| *n += 6)),
        ))
}

pub(super) fn summary_originals(state: Capture, row: Memo<Option<Summary>>) -> impl IntoElement {
    let range = computed(move || row.with(|s| s.as_ref().and_then(period_range)));
    let open = signal(false);
    when(
        move || range.with(Option::is_some),
        move || {
            view()
                .gap_1()
                .child(action_with(
                    "查看同期记录",
                    move || {
                        if open.get() {
                            "收起同期记录"
                        } else {
                            "查看同期记录"
                        }
                    },
                    || false,
                    move || open.update(|v| *v = !*v),
                ))
                .child(when(open, move || originals(state, range, false)))
        },
    )
}
