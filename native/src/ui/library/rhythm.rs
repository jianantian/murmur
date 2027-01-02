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
        .test_id(crate::test_ids::REVIEW_RHYTHM_CARD)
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
                                .child(caption(crate::i18n::s("review.rhythm_title")))
                                .child(when(
                                    move || days.with(|list| list.iter().any(|(_, c)| *c > 0)),
                                    move || {
                                        text(move || {
                                            days.with(|list| {
                                                let total: usize =
                                                    list.iter().map(|(_, c)| *c).sum();
                                                let active =
                                                    list.iter().filter(|(_, c)| *c > 0).count();
                                                crate::i18n::tr_args(
                                                    "review.rhythm_stats",
                                                    &[("total", &total), ("active", &active)],
                                                )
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
                                    .map(|(d, n)| {
                                        let date = crate::i18n::fmt_month_day(*d);
                                        if *n == 0 {
                                            date
                                        } else {
                                            crate::i18n::tr_args(
                                                "review.rhythm_day_count",
                                                &[("date", &date), ("count", n)],
                                            )
                                        }
                                    })
                                    .unwrap_or_default()
                            })
                        })
                        .text_size(px(12.5))
                        .font_weight(FontWeight(500))
                        .text_color(move || {
                            let idx = highlighted();
                            if days.with(|list| list.get(idx).is_some_and(|(_, n)| *n > 0)) {
                                INK
                            } else {
                                MUTED
                            }
                        }),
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
                        .test_id(&crate::test_ids::rhythm_day(idx))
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
                                let target = scrub_day(idx, e.translation.x.0, cell_width.get());
                                selected.set(target);
                                let has_notes = days
                                    .with_untracked(|l| l.get(target).is_some_and(|(_, c)| *c > 0));
                                expanded.set(has_notes);
                            }
                        })
                        .child(
                            button()
                                .test_id(&crate::test_ids::rhythm_day_btn(idx))
                                .w_full()
                                .accessibility_label(move || {
                                    Some(SharedString::from(days.with(|list| {
                                        let (date, count) = list[idx];
                                        let formatted = crate::i18n::fmt_ymd_compact(date);
                                        crate::i18n::tr_args(
                                            "review.rhythm_day_a11y",
                                            &[("date", &formatted), ("count", &count)],
                                        )
                                    })))
                                })
                                .on_press(move || {
                                    let has_notes = days.with_untracked(|l| {
                                        l.get(idx).is_some_and(|(_, c)| *c > 0)
                                    });
                                    expanded.set(
                                        has_notes
                                            && (selected.get_untracked() != idx
                                                || !expanded.get_untracked()),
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
                    || caption(crate::i18n::s("review.rhythm_scrub_hint")),
                ))
                .child(caption(crate::i18n::s("review.rhythm_today"))),
        )
        .child(when(
            move || state.partial_history(),
            move || {
                view()
                    .gap_1()
                    .child(caption(move || {
                        crate::i18n::tr(state.snapshot.with(|s| {
                            if s.needs_login {
                                "review.partial_relogin"
                            } else if s.loading.is_some() {
                                "review.partial_syncing"
                            } else if s.page_error.is_some() {
                                "review.partial_failed"
                            } else {
                                "review.partial_incomplete"
                            }
                        }))
                    }))
                    .child(when(
                        move || {
                            state
                                .snapshot
                                .with(|s| !s.needs_login && s.loading.is_none())
                        },
                        move || {
                            action(
                                "review.sync_older",
                                || false,
                                move || state.sync(murmur_core::Loading::SyncAll),
                            )
                            .test_id(crate::test_ids::REVIEW_SYNC_OLDER)
                        },
                    ))
            },
        ))
        .child(when(
            move || {
                expanded.get() && days.with(|v| v.get(selected.get()).is_some_and(|(_, c)| *c > 0))
            },
            move || {
                originals(
                    state,
                    computed(move || {
                        let d = days.with(|v| v[selected.get()].0);
                        Some((d, d))
                    }),
                    true,
                )
            },
        ))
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
                        let count = e.media.len();
                        crate::i18n::tr_args("review.photo_count", &[("count", &count)])
                    } else {
                        e.text.chars().take(64).collect()
                    };
                    let time_str = if single_day {
                        stamp.format("%H:%M").to_string()
                    } else {
                        crate::i18n::fmt_month_day_hm(stamp)
                    };
                    Some((e.local_id, format!("{time_str}  {preview}")))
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
            || caption(crate::i18n::s("review.period_partial")),
        ))
        .child(when(
            move || notes.with(Vec::is_empty),
            move || {
                caption(crate::i18n::s(if single_day {
                    "review.empty_day"
                } else {
                    "review.empty_period"
                }))
            },
        ))
        .child(each(
            visible,
            |n| n.0,
            move |row, _| {
                button()
                    .test_id(if single_day {
                        crate::test_ids::REVIEW_OPEN_DAY
                    } else {
                        crate::test_ids::REVIEW_OPEN_PERIOD
                    })
                    .accessibility_label(crate::i18n::a11y(if single_day {
                        "review.open_day_a11y"
                    } else {
                        "review.open_period_a11y"
                    }))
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
            move || {
                action(
                    "review.more_records",
                    || false,
                    move || limit.update(|n| *n += 6),
                )
                .test_id(crate::test_ids::REVIEW_MORE_RECORDS)
            },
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
                .child(
                    action_with(
                        "review.view_period",
                        move || {
                            crate::i18n::tr(if open.get() {
                                "review.collapse_period"
                            } else {
                                "review.view_period"
                            })
                        },
                        || false,
                        move || open.update(|v| *v = !*v),
                    )
                    .test_id(crate::test_ids::REVIEW_PERIOD_TOGGLE),
                )
                .child(when(open, move || originals(state, range, false)))
        },
    )
}
