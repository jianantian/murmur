use super::{day, icons, motion, theme::*};
use crate::store::{Capture, Filters, MediaFilter};
use chrono::{Datelike, Local, Months, NaiveDate};
use nsh_base::{button, dialog};
use nsh_core::prelude::*;

fn show_calendar(state: Capture) {
    dismiss_keyboard();
    state.nav.filters_open.set(true);
}

fn browse_topics(state: Capture) {
    dismiss_keyboard();
    state.nav.filters_open.set(false);
    if state.signed_in.get_untracked() {
        state.open(crate::store::Page::Topics);
    } else {
        state.nav.login_prompt.set(Some("login.prompt.topics"));
    }
}

pub(super) fn shortcut_mode(state: Capture) -> bool {
    state.nav.search_query.with(|q| q.is_empty()) && state.nav.filters.get() == Filters::default()
}

fn shortcut(
    id: &'static str,
    label_key: &'static str,
    title_key: &'static str,
    icon: impl IntoElement,
    desktop: bool,
    tap: impl Fn() + 'static,
) -> impl IntoElement {
    press_button(
        button()
            .test_id(id)
            .accessibility_label(crate::i18n::a11y(label_key))
            .on_press(tap)
            .h(px(if desktop { 32. } else { 44. }))
            .items_center()
            .justify_center()
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.95,
    )
    .child(
        view()
            .h(px(if desktop { 32. } else { 36. }))
            .px(px(if desktop { 12. } else { 14. }))
            .flex_row()
            .gap(px(6.))
            .justify_center()
            .items_center()
            .rounded_full()
            .bg(ACCENT_SOFT)
            .border_1()
            .border_color(RULE)
            .hover(|s| s.bg(hover_wash()))
            .child(icon)
            .child(
                text(crate::i18n::s(title_key))
                    .text_size(px(if desktop { 13. } else { 14. }))
                    .font_weight(FontWeight(500))
                    .text_color(INK),
            ),
    )
}

pub(super) fn shortcuts(state: Capture, desktop: bool) -> impl IntoElement {
    // Mobile search_bar already animates as a single unit with `search_enter()`; nesting a
    // second `bind_motion(&menu_swell)` on the absolute shortcut row causes frame-0 flicker
    // on Android when the IME opens.
    let row = view().flex_row().items_center().gap_2();
    let row = if desktop {
        let enter = nsh_core::prelude::motion().entering(motion::menu_swell());
        row.justify_end().bind_motion(&enter)
    } else {
        row.w_full()
    };
    row.child(shortcut(
        crate::test_ids::FILTER_OPEN,
        if desktop {
            "filter.by_date"
        } else {
            "filter.records"
        },
        "filter.date_chip",
        icons::calendar(MUTED),
        desktop,
        move || show_calendar(state),
    ))
    .child(shortcut(
        crate::test_ids::SEARCH_BROWSE_TOPICS,
        "filter.browse_topics",
        "filter.topics_chip",
        icons::hash(MUTED),
        desktop,
        move || browse_topics(state),
    ))
    .child(shortcut(
        crate::test_ids::FILTER_SHORTCUT_IMAGES,
        "filter.view_photos",
        "filter.photos_chip",
        icons::photo(MUTED),
        desktop,
        move || {
            dismiss_keyboard();
            state.nav.filters.update(|f| f.media = MediaFilter::Images);
            state.nav.list.scroll_to_offset(px(0.), false);
        },
    ))
}

pub(super) fn open(state: Capture) -> impl IntoElement {
    let active = move || state.nav.filters.get() != Filters::default();
    glass_pill(press_button(
        button()
            .test_id(crate::test_ids::FILTER_OPEN)
            .accessibility_label(crate::i18n::a11y("filter.records"))
            .on_press(move || show_calendar(state))
            .w(px(44.))
            .h(px(44.))
            .rounded_full()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(move || if active() { RING } else { glass_hairline() })
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.92,
    ))
    .child(icons::calendar(INK))
}

pub(super) fn open_desktop(state: Capture) -> impl IntoElement {
    let active = move || state.nav.filters.get() != Filters::default();
    glass_pill(press_button(
        button()
            .test_id(crate::test_ids::FILTER_OPEN)
            .accessibility_label(crate::i18n::a11y("filter.records"))
            .on_press(move || show_calendar(state))
            .w(px(32.))
            .h(px(32.))
            .rounded_full()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(move || if active() { RING } else { glass_hairline() })
            .transition_colors()
            .duration(motion::instant)
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.92,
    ))
    .child(icons::calendar(INK))
}

pub(super) fn summary(state: Capture) -> impl IntoElement {
    when(
        move || state.nav.filters.get() != Filters::default(),
        move || {
            press_button(
                button()
                    .test_id(crate::test_ids::FILTER_CLEAR)
                    .accessibility_label(crate::i18n::a11y("filter.clear"))
                    .self_start()
                    .h(move || {
                        if super::is_desktop_wide() {
                            px(32.)
                        } else {
                            px(44.)
                        }
                    })
                    .px_3()
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(hover_wash()))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                    .on_press(move || state.nav.filters.set(Filters::default())),
                0.96,
            )
            .child(
                text(move || {
                    let f = state.nav.filters.get();
                    let kind = crate::i18n::tr(match f.media {
                        MediaFilter::Images => "filter.media_images",
                        MediaFilter::Voice => "filter.media_voice",
                        MediaFilter::All => "filter.media_all_types",
                    });
                    let date = f
                        .date
                        .map(|d| format!("{} · ", crate::i18n::fmt_ymd_compact(d)))
                        .unwrap_or_default();
                    format!("{date}{kind}  ×")
                })
                .text_size(px(13.))
                .text_color(ACCENT),
            )
        },
    )
}

fn cell(
    month: NaiveDate,
    draft: Signal<Filters>,
    counts: Memo<std::collections::HashSet<NaiveDate>>,
    today: NaiveDate,
    index: i64,
) -> impl IntoElement {
    let d =
        month + chrono::Duration::days(index - i64::from(month.weekday().num_days_from_monday()));
    let date = (d.month() == month.month()).then_some(d);
    let chosen = move || date.is_some() && date == draft.get().date;
    let is_today = move || date == Some(today);
    let has_entry = move || date.is_some_and(|d| counts.with(|c| c.contains(&d)));

    let mut btn = button()
        .w(px(38.))
        .h(px(38.))
        .items_center()
        .justify_center()
        .gap(px(2.))
        .rounded_full()
        .border_curve(BorderCurve::Circular)
        .selected(chosen)
        .disabled(move || date.is_none())
        .accessibility_label(move || {
            date.map(|d| {
                let iso = d.format("%Y-%m-%d").to_string();
                SharedString::from(crate::i18n::tr_args(
                    "filter.select_date",
                    &[("date", &iso)],
                ))
            })
        })
        .bg(move || {
            if chosen() {
                ACCENT
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(move |s| {
            if chosen() {
                s.bg(HOVER)
            } else {
                s.bg(hover_wash())
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
        .on_press(move || draft.update(|f| f.date = if f.date == date { None } else { date }));
    if let Some(d) = date {
        btn = btn.test_id(&crate::test_ids::calendar_day(d));
    }

    view().flex_1().items_center().justify_center().child(
        press_button(btn, 0.90)
            .child(
                text(move || date.map(|d| d.day().to_string()).unwrap_or_default())
                    .text_size(px(14.))
                    .font_weight(FontWeight(500))
                    .text_color(move || {
                        if chosen() {
                            ON_ACCENT
                        } else if is_today() {
                            ERROR
                        } else {
                            INK
                        }
                    }),
            )
            .child(
                view()
                    .h(px(4.))
                    .w(px(4.))
                    .rounded_full()
                    .bg(move || if chosen() { ON_ACCENT } else { ERROR })
                    .opacity(move || if has_entry() { 1.0_f32 } else { 0.0 }),
            ),
    )
}

pub(super) fn overlay(state: Capture) -> impl IntoElement {
    when(state.nav.filters_open, move || {
        let today = Local::now().date_naive();
        let draft = signal(state.nav.filters.get_untracked());
        let month = signal(
            draft
                .get_untracked()
                .date
                .unwrap_or(today)
                .with_day(1)
                .unwrap(),
        );
        let media_filter = computed(move || draft.get().media);
        let counts = computed(move || {
            let media = media_filter.get();
            let mut dates = std::collections::HashSet::new();
            state.snapshot.with(|s| {
                for e in s.entries.iter() {
                    if (Filters { media, date: None }).matches(e) {
                        dates.insert(day(e.created_ms).date_naive());
                    }
                }
            });
            dates
        });
        let has_sixth_week = computed(move || {
            let m = month.get();
            let offset = i64::from(m.weekday().num_days_from_monday());
            let d = m + chrono::Duration::days(35 - offset);
            d.month() == m.month()
        });
        let is_default = move || draft.get() == Filters::default();
        let close = move || state.nav.filters_open.set(false);
        let enter = nsh_core::prelude::motion().entering(motion::surface_enter());
        dialog()
            .on_cancel(close)
            .flex_1()
            .bg(AdaptiveColor::new(rgba(0x00000038), rgba(0x00000072)))
            .items_center()
            .justify_center()
            .px_4()
            .p_safe_area()
            .child(
                view()
                    .on_press(close)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0(),
            )
            .child(
                scroll().w_full().max_w(px(360.)).child(
                    glass_panel(
                        view()
                            .p_5()
                            .gap_4()
                            .rounded(px(26.))
                            .border_curve(BorderCurve::Continuous)
                            .overflow_hidden(),
                    )
                    .bind_motion(&enter)
                    // Minimal top row: editorial month + topic shortcut & circular close orb
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                glass_pill(press_button(
                                    button()
                                        .test_id(crate::test_ids::FILTER_TOPICS)
                                        .accessibility_label(crate::i18n::a11y(
                                            "filter.topics_chip",
                                        ))
                                        .h(px(32.))
                                        .px_3()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(glass_hairline)
                                        .flex_row()
                                        .gap(px(5.))
                                        .items_center()
                                        .hover(|s| s.bg(hover_wash()))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                                        .on_press(move || browse_topics(state)),
                                    0.95,
                                ))
                                .child(icons::hash(MUTED))
                                .child(
                                    text(crate::i18n::s("filter.topics_chip"))
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(500))
                                        .text_color(INK),
                                ),
                            )
                            .child(
                                super::glass_orb(
                                    "filter.cancel",
                                    || false,
                                    close,
                                    icons::close(INK),
                                )
                                .test_id(crate::test_ids::FILTER_CLOSE),
                            ),
                    )
                    // Traveling Liquid Glass segmented media filter
                    .child({
                        const SEG_W: f32 = 92.0;
                        let media_idx = move || match draft.get().media {
                            MediaFilter::All => 0.0_f32,
                            MediaFilter::Images => 1.0_f32,
                            MediaFilter::Voice => 2.0_f32,
                        };
                        view().w_full().items_center().child(
                            view()
                                .relative()
                                .p(px(3.))
                                .rounded_full()
                                .bg(hover_wash())
                                .flex_row()
                                .items_center()
                                .child(glass_pill(
                                    view()
                                        .absolute()
                                        .top(px(3.))
                                        .left(px(3.))
                                        .w(px(SEG_W))
                                        .h(px(32.))
                                        .rounded_full()
                                        .translate_x(move || px(media_idx() * SEG_W))
                                        .transition_transform()
                                        .duration(motion::standard)
                                        .ease_spring(motion::snappy()),
                                ))
                                .children(
                                    [
                                        (
                                            crate::test_ids::FILTER_MEDIA_ALL,
                                            "filter.media_all",
                                            MediaFilter::All,
                                        ),
                                        (
                                            crate::test_ids::FILTER_MEDIA_IMAGES,
                                            "filter.media_images",
                                            MediaFilter::Images,
                                        ),
                                        (
                                            crate::test_ids::FILTER_MEDIA_VOICE,
                                            "filter.media_voice",
                                            MediaFilter::Voice,
                                        ),
                                    ]
                                    .into_iter()
                                    .map(
                                        move |(id, name_key, kind)| {
                                            let selected = move || draft.get().media == kind;
                                            press_button(
                                                button()
                                                    .test_id(id)
                                                    .accessibility_label(move || {
                                                        let name = crate::i18n::tr(name_key);
                                                        Some(SharedString::from(
                                                            crate::i18n::tr_args(
                                                                "filter.media_a11y",
                                                                &[("name", &name)],
                                                            ),
                                                        ))
                                                    })
                                                    .selected(selected)
                                                    .w(px(SEG_W))
                                                    .h(px(32.))
                                                    .rounded_full()
                                                    .items_center()
                                                    .justify_center()
                                                    .focus_visible(|s| {
                                                        s.outline(px(2.0)).outline_color(RING)
                                                    })
                                                    .on_press(move || {
                                                        draft.update(|f| f.media = kind)
                                                    }),
                                                0.96,
                                            )
                                            .child(
                                                text(crate::i18n::s(name_key))
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight(500))
                                                    .text_color(move || {
                                                        if selected() { INK } else { MUTED }
                                                    })
                                                    .transition_colors()
                                                    .duration(motion::instant),
                                            )
                                        },
                                    ),
                                ),
                        )
                    })
                    // Editorial serif month switcher
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                super::glass_orb(
                                    "filter.prev_month",
                                    || false,
                                    move || {
                                        month.update(|m| {
                                            *m = m.checked_sub_months(Months::new(1)).unwrap_or(*m)
                                        })
                                    },
                                    icons::back(INK),
                                )
                                .test_id(crate::test_ids::FILTER_CAL_PREV),
                            )
                            .child(
                                text(move || crate::i18n::fmt_year_month(month.get()))
                                    .font_family(editorial_serif())
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(600))
                                    .text_color(INK),
                            )
                            .child(
                                super::glass_orb(
                                    "filter.next_month",
                                    || false,
                                    move || {
                                        month.update(|m| {
                                            *m = m.checked_add_months(Months::new(1)).unwrap_or(*m)
                                        })
                                    },
                                    icons::chevron_right(INK),
                                )
                                .test_id(crate::test_ids::FILTER_CAL_NEXT),
                            ),
                    )
                    // Weekday header + floating day grid directly on frosted glass
                    .child(
                        view()
                            .gap_1()
                            .child(view().flex_row().pb_1().children((0..7).map(|idx| {
                                view().flex_1().items_center().child(
                                    text(move || crate::i18n::weekday_labels()[idx])
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(MUTED),
                                )
                            })))
                            .child(each(
                                computed(move || vec![month.get()]),
                                |m| *m,
                                move |m, _| {
                                    let m = m.get_untracked();
                                    view()
                                        .gap(px(2.))
                                        .children((0..5).map(move |week| {
                                            view().flex_row().children((0..7).map(move |i| {
                                                cell(m, draft, counts, today, week * 7 + i)
                                            }))
                                        }))
                                        .child(when(has_sixth_week, move || {
                                            view().pt(px(2.)).flex_row().children((0..7).map(
                                                move |i| cell(m, draft, counts, today, 35 + i),
                                            ))
                                        }))
                                },
                            )),
                    )
                    .child(when(
                        move || state.partial_history(),
                        || {
                            view().items_center().child(
                                text(crate::i18n::s("filter.loaded_only_hint"))
                                    .text_size(px(11.5))
                                    .text_color(MUTED),
                            )
                        },
                    ))
                    // Compact footer: quiet Reset + solid Apply
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                super::action_with(
                                    "filter.reset_a11y",
                                    crate::i18n::s("common.reset"),
                                    is_default,
                                    move || draft.set(Filters::default()),
                                )
                                .test_id(crate::test_ids::FILTER_RESET),
                            )
                            .child(
                                press_button(
                                    button()
                                        .test_id(crate::test_ids::FILTER_APPLY)
                                        .accessibility_label(crate::i18n::a11y("filter.apply_a11y"))
                                        .on_press(move || {
                                            state.nav.filters.set(draft.get_untracked());
                                            state.nav.list.scroll_to_offset(px(0.), false);
                                            close();
                                        })
                                        .h(control_height)
                                        .px_5()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(ACCENT)
                                        .hover(|s| s.bg(HOVER))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                                    0.96,
                                )
                                .child(
                                    text(crate::i18n::s("common.apply"))
                                        .text_size(move || {
                                            if is_desktop_wide() {
                                                px(13.0)
                                            } else {
                                                px(14.0)
                                            }
                                        })
                                        .font_weight(FontWeight(600))
                                        .text_color(ON_ACCENT),
                                ),
                            ),
                    ),
                ),
            )
    })
}
