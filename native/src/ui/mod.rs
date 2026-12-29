mod account;
mod afterthoughts;
pub(crate) mod desktop;
mod drawer;
mod filters;
pub(crate) mod icons;
mod library;
pub(crate) mod media;
pub(crate) mod motion;
pub(crate) mod navigation;
mod settings;
pub(crate) mod shaders;
pub(crate) mod spines;
pub(crate) mod theme;
pub(crate) mod voice;

use crate::store::{Capture, Page, Section};
use chrono::{DateTime, Local};
use nsh_base::{PopoverEvent, button, input, popover};
use nsh_core::element::ElementTarget;
use nsh_core::prelude::*;
use nsh_core::{TouchEvent, TouchPhase};
use theme::*;

// ============================================================================
// Shared UI Layer Primitives (Obsidian & Silver × Liquid Glass)
// ============================================================================

/// A page's content: the obsidian/alabaster ground, one column, clear of keyboard.
pub(super) fn frame(content: impl IntoElement) -> impl IntoElement {
    view()
        .flex_1()
        .bg(PAPER)
        .p_safe_area()
        .pb_keyboard()
        .items_center()
        .child(
            view()
                .w_full()
                .max_w(move || {
                    if is_desktop_wide() {
                        px(720.0)
                    } else {
                        px(620.0)
                    }
                })
                .flex_1()
                .child(content),
        )
}

pub(super) fn heading(value: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(value)
        .font_weight(FontWeight(600))
        .text_size(px(22.0))
        .text_color(INK)
}

/// Split `haystack` into `(segment, is_match)` chunks using Unicode-safe case-insensitive matching.
fn split_search_matches(haystack: &str, query: &str) -> Vec<(usize, String, bool)> {
    let needle: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() || haystack.is_empty() {
        return vec![(0, haystack.to_owned(), false)];
    }

    // Flatten each source char into its lowercased chars while preserving original byte spans.
    let mut lowered: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_idx, ch) in haystack.char_indices() {
        let end = byte_idx + ch.len_utf8();
        for lc in ch.to_lowercase() {
            lowered.push((lc, byte_idx, end));
        }
    }

    let mut out = Vec::new();
    let mut last_byte = 0usize;
    let mut i = 0usize;
    let mut seq = 0usize;
    while i + needle.len() <= lowered.len() {
        let matched = needle
            .iter()
            .enumerate()
            .all(|(k, &nc)| lowered[i + k].0 == nc);
        if matched {
            let start_byte = lowered[i].1;
            let end_byte = lowered[i + needle.len() - 1].2;
            if start_byte >= last_byte {
                if start_byte > last_byte {
                    out.push((seq, haystack[last_byte..start_byte].to_owned(), false));
                    seq += 1;
                }
                out.push((seq, haystack[start_byte..end_byte].to_owned(), true));
                seq += 1;
                last_byte = end_byte;
                i += needle.len();
                continue;
            }
        }
        i += 1;
    }
    if last_byte < haystack.len() {
        out.push((seq, haystack[last_byte..].to_owned(), false));
    }
    if out.is_empty() {
        out.push((0, haystack.to_owned(), false));
    }
    out
}

// Keep the first match in view even when it occurs deep inside a long note.
fn excerpt(text: &str, query: &str) -> Option<String> {
    // Short lines (lists, poetry) can fill a screen long before the character limit.
    let limit = text.char_indices().nth(180).map_or(text.len(), |(i, _)| i);
    let mut end = text[..limit]
        .match_indices('\n')
        .nth(5)
        .map_or(limit, |(i, _)| i);
    if end == text.len() {
        return None;
    }
    if end == limit {
        // Prefer a nearby sentence boundary without cutting a UTF-8 codepoint.
        if let Some((i, c)) = text[..limit]
            .char_indices()
            .rev()
            .take(36)
            .find(|(_, c)| matches!(c, '。' | '！' | '？' | '\n' | '!' | '?' | '.'))
        {
            end = i + c.len_utf8();
        }
    }
    let mut start = 0;
    let needle = query.trim();

    if !needle.is_empty() {
        let mut offset = 0;
        for (_, segment, hit) in split_search_matches(text, needle) {
            if hit {
                start = text[..offset]
                    .char_indices()
                    .rev()
                    .nth(59)
                    .map_or(0, |p| p.0);
                let after = offset + segment.len();
                end = text[after..]
                    .char_indices()
                    .nth(120)
                    .map_or(text.len(), |p| after + p.0);
                break;
            }
            offset += segment.len();
        }
    }
    (start != 0 || end != text.len()).then(|| {
        format!(
            "{}{}{}",
            if start > 0 { "…" } else { "" },
            &text[start..end],
            if end < text.len() { "…" } else { "" }
        )
    })
}

fn note_body(
    source: impl Fn() -> String + Copy + 'static,
    query: Signal<String>,
) -> impl IntoElement {
    let expanded = signal(false);
    effect(move || {
        query.get();
        expanded.set(false);
    });
    let preview = computed(move || excerpt(&source(), &query.get()));
    view()
        .gap_1()
        .child(highlighted_text(
            move || {
                if expanded.get() {
                    source()
                } else {
                    preview.get().unwrap_or_else(source)
                }
            },
            query,
            15.,
            None,
            INK,
            1.6,
        ))
        .child(when(
            move || preview.with(Option::is_some),
            move || {
                button()
                    .accessibility_label(move || {
                        Some(SharedString::from(if expanded.get() {
                            "收起全文"
                        } else {
                            "展开全文"
                        }))
                    })
                    .on_press(move || expanded.update(|v| *v = !*v))
                    .h(px(44.))
                    .justify_center()
                    .child(
                        text(move || {
                            if expanded.get() {
                                "收起全文"
                            } else {
                                "展开全文"
                            }
                        })
                        .text_size(px(13.))
                        .text_color(ACCENT),
                    )
            },
        ))
}

pub(super) fn highlighted_text(
    source: impl Fn() -> String + Copy + 'static,
    query: Signal<String>,
    size: f32,
    weight: Option<FontWeight>,
    base_color: AdaptiveColor,
    line_height: f32,
) -> impl IntoElement {
    highlighted_text_with_family(
        source,
        move || query.get(),
        size,
        weight,
        base_color,
        line_height,
        None,
    )
}

pub(super) fn highlighted_serif_text(
    source: impl Fn() -> String + Copy + 'static,
    query: Signal<String>,
    size: f32,
    weight: Option<FontWeight>,
    base_color: AdaptiveColor,
    line_height: f32,
) -> impl IntoElement {
    highlighted_text_with_family(
        source,
        move || query.get(),
        size,
        weight,
        base_color,
        line_height,
        Some(editorial_serif()),
    )
}

fn highlighted_text_with_family(
    source: impl Fn() -> String + Copy + 'static,
    query: impl Fn() -> String + Copy + 'static,
    size: f32,
    weight: Option<FontWeight>,
    base_color: AdaptiveColor,
    line_height: f32,
    family: Option<&'static str>,
) -> impl IntoElement {
    let segments = computed(move || {
        let text = source();
        let q = query();
        split_search_matches(&text, &q)
    });
    let mut block = text("")
        .text_size(px(size))
        .text_color(base_color)
        .line_height(nsh_core::LineHeight::Multiple(line_height));
    if let Some(w) = weight {
        block = block.font_weight(w);
    }
    if let Some(f) = family {
        block = block.font_family(f);
    }
    block.child(each(
        segments,
        |(idx, _, hit)| (*idx, *hit),
        move |seg, _| {
            let content = move || seg.with(|s| s.1.clone());
            if seg.with_untracked(|s| s.2) {
                text(content)
                    .bg(SEARCH_HIT)
                    .text_color(SEARCH_HIT_INK)
                    .font_weight(FontWeight(600))
            } else {
                text(content)
            }
        },
    ))
}

/// Renders card tags as refined iconized micro-pills (semantic SVG icon + tag name).
pub(super) fn tag_chips(
    source: impl Fn() -> Vec<String> + Copy + 'static,
    query: Signal<String>,
) -> impl IntoElement {
    let list = computed(source);
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .pt(px(2.0))
        .child(each(
            list,
            |t| t.clone(),
            move |tag, _| {
                let label = tag.get_untracked();
                view()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(ACCENT_SOFT)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(icons::tag_icon(&label, MUTED))
                    .child(highlighted_text_with_family(
                        move || tag.get(),
                        move || query.with(|q| crate::library::tag_query(q.trim()).to_owned()),
                        11.5,
                        Some(FontWeight(500)),
                        MUTED,
                        1.3,
                        None,
                    ))
            },
        ))
}

pub(super) fn subtitle(value: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(value)
        .font_weight(FontWeight(600))
        .text_size(px(15.0))
        .text_color(INK)
}

pub(super) fn body(value: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(value)
        .text_size(px(15.0))
        .text_color(INK)
        .line_height(nsh_core::LineHeight::Multiple(1.62))
}

pub(crate) fn caption(value: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(value).text_size(px(12.5)).text_color(MUTED)
}

/// An opaque reading card on the surface step, 18pt radius, 1px hairline border.
pub(super) fn card() -> View {
    view()
        .p_4()
        .gap_3()
        .rounded(px(18.0))
        .border_curve(BorderCurve::Continuous)
        .bg(SURFACE)
        .border_1()
        .border_color(RULE)
}

/// Unified guest sign-in prompt card shared by Spines, Topics, and Review.
pub(crate) fn guest_login_card(
    copy: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    card()
        .py_6()
        .px_5()
        .items_center()
        .gap_4()
        .child(
            text(copy)
                .text_size(px(14.0))
                .text_color(MUTED)
                .text_center(),
        )
        .child(primary_action("去登录", || false, on_press))
}

/// Circular Liquid Glass control orb (34pt desktop / 44pt mobile) with tactile spring press.
pub(super) fn glass_orb(
    name: &'static str,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
    icon: impl IntoElement,
) -> impl IntoElement {
    glass_pill(press_button(
        button()
            .accessibility_label(name)
            .disabled(disabled)
            .on_press(on_press)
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
    .child(icon)
}

/// Liquid Glass back pill (`‹ 返回`, 34pt desktop / 44pt mobile) with tactile spring press.
pub(super) fn glass_back(on_press: impl Fn() + 'static) -> impl IntoElement {
    glass_pill(press_button(
        button()
            .accessibility_label("返回")
            .on_press(on_press)
            .h(control_height)
            .pl_2()
            .pr(move || {
                if is_desktop_wide() {
                    px(12.0)
                } else {
                    px(16.0)
                }
            })
            .rounded_full()
            .flex_row()
            .items_center()
            .gap_1()
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.95,
    ))
    .child(icons::back(INK))
    .child(
        text("返回")
            .text_size(move || {
                if is_desktop_wide() {
                    px(13.0)
                } else {
                    px(14.0)
                }
            })
            .font_weight(FontWeight(500))
            .text_color(INK),
    )
}

/// A secondary Liquid Glass capsule action (34pt desktop / 44pt mobile).
pub(crate) fn action(
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    action_with(label, label, disabled, run)
}

/// [`action`] whose text changes while its accessibility name stays stable.
pub(crate) fn action_with(
    name: &'static str,
    label: impl IntoReactive<SharedString>,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    glass_pill(press_button(
        button()
            .accessibility_label(name)
            .on_press(run)
            .disabled(disabled)
            .self_start()
            .h(control_height)
            .px(move || {
                if is_desktop_wide() {
                    px(14.0)
                } else {
                    px(16.0)
                }
            })
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(glass_hairline)
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .disabled_style(|s| s.opacity(0.45)),
        0.96,
    ))
    .child(
        text(label)
            .text_size(move || {
                if is_desktop_wide() {
                    px(13.0)
                } else {
                    px(13.5)
                }
            })
            .font_weight(FontWeight(500))
            .text_color(INK),
    )
}

/// A centered secondary action for `items_center()` empty/error/lock states.
pub(crate) fn action_centered(
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    action_centered_with(label, label, disabled, run)
}

/// [`action_centered`] whose visible text changes while its accessibility name stays stable.
pub(crate) fn action_centered_with(
    name: &'static str,
    label: impl IntoReactive<SharedString>,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    glass_pill(press_button(
        button()
            .accessibility_label(name)
            .on_press(run)
            .disabled(disabled)
            .h(control_height)
            .px(move || {
                if is_desktop_wide() {
                    px(14.0)
                } else {
                    px(16.0)
                }
            })
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(glass_hairline)
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .disabled_style(|s| s.opacity(0.45)),
        0.96,
    ))
    .child(
        text(label)
            .text_size(move || {
                if is_desktop_wide() {
                    px(13.0)
                } else {
                    px(13.5)
                }
            })
            .font_weight(FontWeight(500))
            .text_color(INK),
    )
}

/// Unified centered empty-state view shared by Spines, Review, Topics, and Afterthoughts.
pub(crate) fn empty_state(
    icon: impl IntoElement,
    title: &'static str,
    subtitle: &'static str,
) -> impl IntoElement {
    view()
        .w_full()
        .py_12()
        .px_6()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon)
        .child(
            text(title)
                .font_family(editorial_serif())
                .text_size(px(16.0))
                .font_weight(FontWeight(600))
                .text_color(INK),
        )
        .child(
            text(subtitle)
                .text_size(px(13.0))
                .text_color(MUTED)
                .text_center(),
        )
}

/// Quiet disclosure toggle row (replaces heavy bordered pill buttons for expand/collapse controls).
pub(crate) fn disclosure_toggle(
    name: &'static str,
    label: impl IntoReactive<SharedString>,
    open: impl Fn() -> bool + Copy + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    press_button(
        button()
            .accessibility_label(name)
            .on_press(run)
            .self_start()
            .min_h(px(36.0))
            .px_2()
            .rounded(px(10.0))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .transition_colors()
            .duration(motion::instant)
            .hover(|s| s.bg(hover_wash()))
            .active(|s| s.bg(active_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.97,
    )
    .child(
        text(label)
            .text_size(px(13.0))
            .font_weight(FontWeight(500))
            .text_color(MUTED),
    )
    .child(when(open, || icons::chevron_up(MUTED)).otherwise(|| icons::chevron_right(MUTED)))
}

/// Flat dropdown menu row inside a `glass_panel` (never nests `glass_pill` inside glass).
pub(super) fn menu_item(
    name: &'static str,
    label: impl IntoReactive<SharedString>,
    icon: impl IntoElement,
    destructive: bool,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    let fg = if destructive { ERROR } else { INK };
    press_button(
        button()
            .accessibility_label(name)
            .disabled(disabled)
            .on_press(run)
            .w_full()
            .h(move || {
                if is_desktop_wide() {
                    px(32.0)
                } else {
                    px(44.0)
                }
            })
            .px(move || {
                if is_desktop_wide() {
                    px(10.0)
                } else {
                    px(12.0)
                }
            })
            .rounded(move || if is_desktop_wide() { px(8.0) } else { px(12.0) })
            .flex_row()
            .items_center()
            .gap_2()
            .hover(move |s| {
                s.bg(if destructive {
                    ERROR_SOFT
                } else {
                    hover_wash()
                })
            })
            .disabled_style(|s| s.opacity(0.45))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.97,
    )
    .child(icon)
    .child(
        text(label)
            .text_size(move || {
                if is_desktop_wide() {
                    px(13.0)
                } else {
                    px(14.0)
                }
            })
            .text_color(fg),
    )
}

/// A primary solid action (Obsidian in light, Silver in dark), 34pt desktop / 44pt mobile.
pub(crate) fn primary_action(
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    press_button(
        button()
            .accessibility_label(label)
            .on_press(run)
            .disabled(disabled)
            .h(control_height)
            .px(move || {
                if is_desktop_wide() {
                    px(16.0)
                } else {
                    px(20.0)
                }
            })
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(ACCENT)
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .disabled_style(|s| s.opacity(0.42)),
        0.96,
    )
    .child(
        text(label)
            .text_size(move || {
                if is_desktop_wide() {
                    px(13.0)
                } else {
                    px(14.0)
                }
            })
            .font_weight(FontWeight(600))
            .text_color(ON_ACCENT),
    )
}

// ============================================================================
// Date Helpers
// ============================================================================

pub(super) fn date(value: &str) -> String {
    moment(value, "%Y 年 %-m 月 %-d 日")
}

pub(super) fn moment(value: &str, format: &str) -> String {
    DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&Local).format(format).to_string())
        .unwrap_or_default()
}

pub(super) fn day(ms: i64) -> DateTime<Local> {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&Local)
}

pub(super) fn friendly_day_parts(at: DateTime<Local>) -> (String, String) {
    let today = Local::now().date_naive();
    let d = at.date_naive();
    if d == today {
        ("今天".to_owned(), at.format("%-m月%-d日").to_string())
    } else if today.signed_duration_since(d).num_days() == 1 {
        ("昨天".to_owned(), at.format("%-m月%-d日").to_string())
    } else {
        (
            at.format("%-m月%-d日").to_string(),
            at.format("%Y年").to_string(),
        )
    }
}

// ============================================================================
// Home Screen Top Bar (Left Menu Orb · Center Bare Title · Right Search Orb)
// ============================================================================

fn search_bar(state: Capture) -> impl IntoElement {
    let enter = motion().entering(search_enter());
    view()
        .relative()
        .z_index(20)
        .bind_motion(&enter)
        .w_full()
        .px(|| {
            if window().width < px(360.) {
                px(8.)
            } else {
                px(16.)
            }
        })
        .py_2()
        .gap_2()
        .items_center()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    glass_pill(
                        view()
                            .flex_1()
                            .min_w_0()
                            .h(px(44.0))
                            .pl(px(12.0))
                            .rounded_full()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0)),
                    )
                    .child(
                        input()
                            .auto_focus(true)
                            .label("搜索念头")
                            .placeholder("搜索念头或 #标签…")
                            .placeholder_color(|| color(MUTED))
                            .caret_color(|| color(ACCENT))
                            .text_color(INK)
                            .text_size(px(15.0))
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .value(move || state.nav.search_query.get())
                            .on_change(move |s: &str| state.nav.search_query.set(s.to_owned())),
                    )
                    .child(when(
                        move || state.nav.search_query.with(|s| !s.is_empty()),
                        move || {
                            press_button(
                                button()
                                    .accessibility_label("清空搜索")
                                    .on_press(move || state.clear_search_query())
                                    .w(px(44.0))
                                    .h(px(44.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center(),
                                0.92,
                            )
                            .child(icons::close(MUTED))
                        },
                    )),
                )
                .child(when(
                    move || !filters::shortcut_mode(state),
                    move || filters::open(state),
                ))
                .child(
                    glass_pill(press_button(
                        button()
                            .accessibility_label("取消搜索")
                            .min_w(px(44.))
                            .h(px(44.))
                            .px(|| {
                                if window().width < px(360.) {
                                    px(8.)
                                } else {
                                    px(14.)
                                }
                            })
                            .rounded_full()
                            .border_1()
                            .border_color(glass_hairline)
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(hover_wash()))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
                            .on_press(move || state.close_search()),
                        0.95,
                    ))
                    .child(
                        text("取消")
                            .text_size(px(14.))
                            .font_weight(FontWeight(500))
                            .text_color(MUTED),
                    ),
                ),
        )
        .child(when(
            move || filters::shortcut_mode(state),
            move || {
                view()
                    .absolute()
                    .top(px(62.0))
                    .left(|| {
                        if window().width < px(360.) {
                            px(8.)
                        } else {
                            px(16.)
                        }
                    })
                    .right(|| {
                        if window().width < px(360.) {
                            px(8.)
                        } else {
                            px(16.)
                        }
                    })
                    .z_index(30)
                    .child(filters::shortcuts(state, false))
            },
        ))
        .child(filters::summary(state))
}

fn top_bar(state: Capture) -> impl IntoElement {
    let has_proposal = move || {
        state
            .spines
            .view
            .get()
            .as_ref()
            .as_ref()
            .is_some_and(|v| !v.proposals.is_empty())
    };
    let is_timeline = move || state.nav.section.get() == Section::Timeline;
    let section_title = move || match state.nav.section.get() {
        Section::Timeline => "念念",
        Section::Spines => "脉络",
        Section::Review => "回顾",
        Section::Afterthoughts => "余念",
    };

    view().px_4().py_2().child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view().child(glass_orb(
                    "菜单",
                    || false,
                    move || state.toggle_drawer(),
                    view()
                        .items_center()
                        .justify_center()
                        .child(icons::menu(INK))
                        .child(when(has_proposal, || {
                            view()
                                .absolute()
                                .top(px(-4.0))
                                .right(px(-4.0))
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(ERROR)
                        })),
                )),
            )
            .child(
                // Unified Direction A editorial serif masthead across all 4 peer tabs
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(when(is_timeline, || icons::brand_mark(20.0)))
                    .child(
                        text(section_title)
                            .font_family(editorial_serif())
                            .text_size(px(18.0))
                            .font_weight(FontWeight(600))
                            .text_color(INK),
                    ),
            )
            .child(
                when(is_timeline, move || {
                    glass_orb(
                        "搜索",
                        || false,
                        move || state.open_search(),
                        icons::search(INK),
                    )
                })
                .otherwise(move || {
                    when(
                        move || state.nav.section.get() == Section::Spines && state.signed_in.get(),
                        move || {
                            let spines = state.spines;
                            view()
                                .relative()
                                .rounded_full()
                                .child(glass_orb(
                                    "梳理一下",
                                    move || spines.busy.get() || spines.loading.get(),
                                    move || spines.review(state),
                                    icons::sparkle_orb(INK),
                                ))
                                .child(shaders::border_beam_overlay(
                                    22.0,
                                    0.55,
                                    move || spines.busy.get(),
                                    false,
                                ))
                        },
                    )
                    .otherwise(move || view().w(px(44.0)).h(px(44.0)))
                }),
            ),
    )
}

// ============================================================================
// Bottom 52pt Floating Liquid Glass Capture Instrument
// ============================================================================

pub(super) fn capture_dock(state: Capture) -> impl IntoElement {
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| state.submit(),
    );
    on_key_with(
        "escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if state.nav.search_open.get_untracked() {
                state.close_search();
            } else if state.editor.compose_open.get_untracked() {
                state.close_composer();
            } else if state.nav.drawer_open.get_untracked() {
                state.close_drawer();
            }
        },
    );

    let hold_origin_y = signal(None::<f32>);
    let is_voice_non_hold =
        move || state.voice.phase.get() != crate::voice::Phase::Text && !state.voice.holding.get();
    let is_voice_holding =
        move || state.voice.phase.get() != crate::voice::Phase::Text && state.voice.holding.get();

    view()
        .w_full()
        .px_4()
        .pb_4()
        .pt_2()
        .items_center()
        .on_touch(move |e: &TouchEvent| match e.phase {
            TouchPhase::Start => {
                if let Some(p) = e.points.first() {
                    hold_origin_y.set(Some(p.page.y.0));
                }
            }
            TouchPhase::Move => {
                if !state.voice.holding.get_untracked() {
                    return;
                }
                if let (Some(origin_y), Some(p)) = (hold_origin_y.get_untracked(), e.points.first())
                {
                    let should_cancel = voice::slide_cancels(
                        origin_y - p.page.y.0,
                        state.voice.cancel.get_untracked(),
                    );
                    if should_cancel != state.voice.cancel.get_untracked() {
                        state.voice.cancel.set(should_cancel);
                        haptic(Haptic::Selection);
                    }
                }
            }
            TouchPhase::End => {
                hold_origin_y.set(None);
                state.voice.release_hold();
            }
            TouchPhase::Cancel => {
                hold_origin_y.set(None);
                state.voice.cancel_hold();
            }
        })
        .child(
            when(is_voice_non_hold, move || {
                let enter = motion().entering(surface_enter());
                view()
                    .w_full()
                    .max_w(px(440.0))
                    .bind_motion(&enter)
                    .child(voice::controls(state.voice))
            })
            .otherwise(move || {
                when(state.editor.compose_open, move || expanded_composer(state)).otherwise(
                    move || {
                        // Keep `idle_capture_capsule` mounted while holding so iOS UIKit
                        // continues delivering Move/End touches through the entire hold gesture.
                        view()
                            .w_full()
                            .items_center()
                            .relative()
                            .child(
                                view()
                                    .w_full()
                                    .items_center()
                                    .opacity(move || {
                                        if is_voice_holding() {
                                            0.001_f32
                                        } else {
                                            1.0_f32
                                        }
                                    })
                                    .child(idle_capture_capsule(state, hold_origin_y)),
                            )
                            .child(when(is_voice_holding, move || {
                                let enter = motion().entering(surface_enter());
                                view()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .items_center()
                                    .bind_motion(&enter)
                                    .child(
                                        view()
                                            .w_full()
                                            .max_w(px(440.0))
                                            .child(voice::hold_controls(state.voice)),
                                    )
                            }))
                    },
                )
            }),
        )
}

fn idle_capture_capsule(state: Capture, hold_origin_y: Signal<Option<f32>>) -> impl IntoElement {
    let has_draft = move || {
        state.editor.draft.with(|s| !s.trim().is_empty())
            || state.editor.draft_images.with(|v| !v.is_empty())
    };
    let prompt_text = move || {
        let img_count = state.editor.draft_images.with(Vec::len);
        state.editor.draft.with(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                if img_count > 0 {
                    format!("已选 {img_count} 张图")
                } else {
                    "记一句…".to_owned()
                }
            } else {
                // Normalize line breaks into spaces so the single-line capsule truncates
                // naturally across its full available width without a literal "草稿：" prefix.
                trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
            }
        })
    };
    let voice_disabled = move || {
        state.busy.get() || state.waiting.get() || !state.ready.get() || state.editor.saving.get()
    };
    let hint = signal(data_dir().is_some_and(|dir| !dir.join("hold-used").exists()));
    // A login or permission prompt is not a completed introduction to voice.
    effect(move || {
        if hint.get()
            && state.voice.holding.get()
            && matches!(state.voice.phase.get(), crate::voice::Phase::Recording(_))
        {
            hint.set(false);
            if let Some(dir) = data_dir() {
                let _ = std::fs::write(dir.join("hold-used"), b"1");
            }
        }
    });
    let start_hold_voice = move |e: &PressEvent| {
        if voice_disabled() {
            return;
        }
        if hold_origin_y.get_untracked().is_none() {
            hold_origin_y.set(Some(e.page_position.y.0));
        }
        state.voice.open_hold(state);
    };

    let settle = nsh_core::prelude::motion().entering(motion::capsule_settle());
    glass_pill(
        view()
            .w_full()
            .max_w(px(420.0))
            .h(px(52.0))
            .pl_4()
            .pr(px(5.0))
            .rounded(px(26.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(4.0)),
    )
    .bind_motion(&settle)
    .child(
        button()
            .accessibility_label("写一条记录")
            .on_press(move || state.open_composer())
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .hover(|s| s.opacity(0.88))
            .active(|s| s.opacity(0.75))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .child(
                view()
                    .w_full()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .overflow_hidden()
                    .long_press_delay(260.0)
                    .on_long_press(start_hold_voice)
                    .child(
                        view()
                            .flex_1()
                            .min_w_0()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .overflow_hidden()
                            .child(
                                view().flex_shrink_0().child(
                                    when(has_draft, || {
                                        // Editorial Vermilion wet-ink halo beacon indicating an active draft.
                                        view()
                                            .w(px(16.0))
                                            .h(px(16.0))
                                            .rounded_full()
                                            .bg(ERROR_SOFT)
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                view()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .bg(ERROR),
                                            )
                                    })
                                    .otherwise(|| icons::pen(MUTED)),
                                ),
                            )
                            .child(
                                text(prompt_text)
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(15.0))
                                    .text_color(move || if has_draft() { INK } else { MUTED })
                                    .truncate(),
                            ),
                    )
                    .child(when(
                        move || !is_desktop_wide() && !has_draft() && hint.get(),
                        || {
                            text("长按说话")
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(MUTED)
                        },
                    )),
            ),
    )
    .child(
        // Tactile circular glass photo orb paired with the Vermilion mic orb (44pt hit target)
        press_button(
            button()
                .accessibility_label("添加图片")
                .disabled(move || {
                    voice_disabled()
                        || state
                            .editor
                            .draft_images
                            .with(|v| v.len() >= murmur_core::CaptureDraft::MAX_IMAGES)
                })
                .on_press(move || state.pick_draft_images())
                .w(px(44.0))
                .h(px(44.0))
                .flex_shrink_0()
                .rounded_full()
                .items_center()
                .justify_center()
                .disabled_style(|s| s.opacity(0.35))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
            0.91,
        )
        .child(
            view()
                .relative()
                .w(px(38.0))
                .h(px(38.0))
                .rounded_full()
                .bg(hover_wash())
                .border_1()
                .border_color(glass_edge())
                .items_center()
                .justify_center()
                .child(icons::photo(INK))
                .child(when(
                    move || state.editor.draft_images.with(|v| !v.is_empty()),
                    move || {
                        view()
                            .absolute()
                            .top(px(-2.0))
                            .right(px(-2.0))
                            .px(px(4.5))
                            .h(px(15.0))
                            .rounded_full()
                            .bg(INK)
                            .items_center()
                            .justify_center()
                            .child(
                                text(move || state.editor.draft_images.with(Vec::len).to_string())
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight(600))
                                    .text_color(SURFACE),
                            )
                    },
                )),
        ),
    )
    .child(
        // Signature Editorial Vermilion shutter orb inside a 44pt target
        press_button(
            button()
                .accessibility_label("语音")
                .disabled(voice_disabled)
                .on_press(move || state.voice.open(state))
                .w(px(44.0))
                .h(px(44.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .disabled_style(|s| s.opacity(0.4))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
            0.91,
        )
        .child(
            view()
                .w(px(40.0))
                .h(px(40.0))
                .rounded_full()
                .bg(ERROR)
                .items_center()
                .justify_center()
                .long_press_delay(260.0)
                .on_long_press(start_hold_voice)
                .child(
                    // Subtle concentric optical inner ring catching light like a precision lens
                    view()
                        .w(px(34.0))
                        .h(px(34.0))
                        .rounded_full()
                        .border_1()
                        .border_color(AdaptiveColor::new(rgba(0xffffff38), rgba(0xffffff2c)))
                        .items_center()
                        .justify_center()
                        .child(icons::mic(17.5, ON_ERROR)),
                ),
        ),
    )
}

fn expanded_composer(state: Capture) -> impl IntoElement {
    let focused = signal(false);
    let enter = motion().entering(surface_enter());
    glass_panel(
        view()
            .w_full()
            .max_w(px(540.0))
            .p_3()
            .rounded(px(22.0))
            .gap_2()
            .border_color(move || {
                if focused.get() && is_desktop_wide() {
                    RING
                } else {
                    glass_edge()
                }
            })
            .transition_colors()
            .duration(duration),
    )
    .bind_motion(&enter)
    .child(
        input()
            .element_ref(&state.editor.field)
            .multiline(true)
            .auto_focus(true)
            .readonly(move || !state.ready.get() && !state.editor.failed.get() || state.busy.get())
            .max_length(5000)
            .label("记录内容")
            .placeholder("想到什么，丢给我就好…")
            .placeholder_color(|| color(MUTED))
            .caret_color(|| color(ACCENT))
            .text_color(INK)
            .text_size(px(15.0))
            .min_h(px(52.0))
            .max_h(move || {
                let available = window().height.0 - keyboard_height().0;
                px((available * 0.32).clamp(52.0, 184.0))
            })
            .px_1()
            .py_1()
            .value(move || state.editor.draft.get())
            .on_change(move |s: &str| state.editor.set_text(s.to_owned()))
            .on_focus(move || focused.set(true))
            .on_blur(move || focused.set(false))
            .on_composition_change(move |c: &Composition| state.editor.composing.set(c.composing)),
    )
    .child(media::draft_strip(state))
    .child(when(
        move || state.editor.failed.get() || state.editor.draft.with(|s| s.chars().count() >= 4500),
        move || {
            text(move || {
                if state.editor.failed.get() {
                    if state.ready.get() {
                        "未能保存，请重试"
                    } else {
                        "无法打开本机记录"
                    }
                    .to_owned()
                } else {
                    format!("{} / 5000", state.editor.draft.with(|s| s.chars().count()))
                }
            })
            .text_size(px(12.0))
            .text_color(move || {
                if state.editor.failed.get() {
                    ERROR
                } else {
                    MUTED
                }
            })
        },
    ))
    .child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                view().flex_row().flex_1().child(
                    press_button(
                        button()
                            .accessibility_label("收起输入")
                            .on_press(move || state.close_composer())
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(hover_wash()))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.92,
                    )
                    .child(icons::chevron_down(MUTED)),
                ),
            )
            .child(when(state.editor.continuous, move || continuous(state)))
            .child(
                // Keep secondary actions quiet and reserve the filled circle for Save.
                press_button(
                    button()
                        .accessibility_label("添加图片")
                        .disabled(move || {
                            state.busy.get()
                                || state.waiting.get()
                                || !state.ready.get()
                                || state.editor.saving.get()
                                || state
                                    .editor
                                    .draft_images
                                    .with(|v| v.len() >= murmur_core::CaptureDraft::MAX_IMAGES)
                        })
                        .on_press(move || state.pick_draft_images())
                        .h(px(44.0))
                        .min_w(px(44.0))
                        .items_center()
                        .justify_center()
                        .disabled_style(|s| s.opacity(0.35))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                    0.92,
                )
                .child(
                    glass_pill(
                        view()
                            .h(px(36.0))
                            .min_w(px(36.0))
                            .px(move || {
                                if state.editor.draft_images.with(|v| v.is_empty()) {
                                    px(0.0)
                                } else {
                                    px(10.0)
                                }
                            })
                            .rounded_full()
                            .border_1()
                            .border_color(glass_hairline)
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .hover(|s| s.bg(hover_wash())),
                    )
                    .child(icons::photo(INK))
                    .child(when(
                        move || state.editor.draft_images.with(|v| !v.is_empty()),
                        move || {
                            text(move || format!("{}/9", state.editor.draft_images.with(Vec::len)))
                                .text_size(px(12.0))
                                .font_weight(FontWeight(500))
                                .text_color(INK)
                        },
                    )),
                ),
            )
            .child(
                press_button(
                    button()
                        .accessibility_label("继续语音输入")
                        .disabled(move || {
                            state.busy.get()
                                || state.waiting.get()
                                || !state.ready.get()
                                || state.editor.saving.get()
                        })
                        .on_press(move || state.voice.open(state))
                        .w(px(44.0))
                        .h(px(44.0))
                        .items_center()
                        .justify_center()
                        .disabled_style(|s| s.opacity(0.35))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                    0.92,
                )
                .child(
                    glass_pill(
                        view()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded_full()
                            .border_1()
                            .border_color(glass_hairline)
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(hover_wash())),
                    )
                    .child(icons::mic(16.5, INK)),
                ),
            )
            .child(
                // 36pt Send circle inside 44pt target with unified liquid spring press
                press_button(
                    button()
                        .accessibility_label("保存记录")
                        .disabled(move || state.disabled())
                        .on_press(move || state.submit())
                        .w(px(44.0))
                        .h(px(44.0))
                        .items_center()
                        .justify_center()
                        .disabled_style(|s| s.opacity(0.35))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                    0.92,
                )
                .child(
                    view()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded_full()
                        .border_curve(BorderCurve::Circular)
                        .bg(SEND)
                        .items_center()
                        .justify_center()
                        .child(icons::send(ON_SEND)),
                ),
            ),
    )
}

// ============================================================================
// Empty State & Journey-Style Full-Width Card Feed
// ============================================================================

fn greeting_for_hour() -> &'static str {
    use chrono::Timelike;
    match chrono::Local::now().hour() {
        5..=10 => "早安",
        11..=13 => "午安",
        14..=17 => "下午好",
        18..=22 => "晚上好",
        _ => "夜深了",
    }
}

pub(super) fn empty(state: Capture) -> impl IntoElement {
    let prompt_chip = move |label: &'static str| {
        glass_pill(press_button(
            button()
                .accessibility_label(label)
                .on_press(move || {
                    if state.editor.draft.with_untracked(|s| s.trim().is_empty()) {
                        state.editor.draft.set(format!("{label}："));
                    }
                    desktop::focus_composer(state);
                })
                .h(px(34.0))
                .px_3()
                .rounded_full()
                .border_1()
                .border_color(glass_hairline)
                .items_center()
                .justify_center()
                .hover(|s| s.bg(hover_wash()))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
            0.96,
        ))
        .child(text(label).text_size(px(13.0)).text_color(MUTED))
    };

    let aura_enter = motion().entering(motion::stagger_enter(0.0));
    let copy_enter = motion().entering(motion::stagger_enter(55.0));
    let chips_enter = motion().entering(motion::stagger_enter(110.0));

    view()
        .on_press(move || {
            dismiss_keyboard();
            if state.editor.compose_open.get_untracked() {
                state.editor.compose_open.set(false);
            }
        })
        .items_center()
        .justify_center()
        .flex_1()
        .px_6()
        .gap_4()
        .child(
            view()
                .bind_motion(&aura_enter)
                .child(shaders::mono_voice_ring(116.0, || 0.35)),
        )
        .child(
            view()
                .bind_motion(&copy_enter)
                .items_center()
                .gap(px(6.0))
                .child(when(is_desktop_wide, || {
                    text(greeting_for_hour())
                        .text_size(px(13.0))
                        .text_color(MUTED)
                }))
                .child(
                    text(move || {
                        if !state.ready.get() && !state.notice.get().is_empty() {
                            "账号尚未恢复"
                        } else if state.ready.get() {
                            "写下第一个念头"
                        } else if state.editor.failed.get() {
                            "本机记录不可用"
                        } else {
                            "正在读取…"
                        }
                    })
                    .font_family(editorial_serif())
                    .text_size(px(19.0))
                    .text_color(INK)
                    .font_weight(FontWeight(600)),
                )
                .child(when(
                    move || !state.editor.has_draft(),
                    || {
                        text("文字、语音或图片，随手记下来。")
                            .text_size(px(13.0))
                            .text_color(MUTED)
                            .text_center()
                    },
                )),
        )
        .child(when(
            move || is_desktop_wide() && !state.editor.has_draft(),
            move || {
                view()
                    .bind_motion(&chips_enter)
                    .pt_2()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(prompt_chip("此刻在想什么"))
                    .child(prompt_chip("记一段灵感"))
                    .child(prompt_chip("留下一句话"))
            },
        ))
}

fn continuous(state: Capture) -> impl IntoElement {
    press_button(
        button()
            .accessibility_label("连续记录")
            .disabled(move || state.editor.saving.get())
            .on_press(move || state.editor.toggle_continuous())
            .h(move || if is_desktop_wide() { px(32.) } else { px(44.) })
            .min_w(move || if is_desktop_wide() { px(32.) } else { px(44.) })
            .px_2()
            .rounded_full()
            .justify_center()
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
        0.95,
    )
    .child(text("连续中").text_color(ACCENT).text_size(px(13.)))
}

fn search_scope(state: Capture) -> impl IntoElement {
    when(
        move || state.searching() && state.partial_history(),
        move || {
            view()
                .gap_1()
                .items_center()
                .py_2()
                .child(caption(move || {
                    state.snapshot.with(|s| {
                        if s.needs_login {
                            "仅搜索本机记录，请重新登录"
                        } else if s.loading.is_some() {
                            "正在同步，当前仅显示本机结果"
                        } else if s.page_error.is_some() {
                            "同步失败，仅显示本机结果"
                        } else {
                            "仅显示已加载记录中的结果"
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
                            "搜索全部历史记录",
                            || false,
                            move || state.sync(murmur_core::Loading::SyncAll),
                        )
                    },
                ))
        },
    )
}

fn timeline_results(
    state: Capture,
    render: impl Fn(Memo<Vec<usize>>) -> nsh_core::element::List + Copy + 'static,
) -> impl IntoElement {
    let indices = computed(move || {
        let q = state.nav.search_query.get().trim().to_lowercase();
        let filters = state.nav.filters.get();
        state.snapshot.with(|s| {
            s.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    filters.matches(entry) && crate::library::matches_search(entry, &q)
                })
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        })
    });
    let searching = move || state.searching();
    let failed = move || {
        state.signed_in.get()
            && state
                .snapshot
                .with(|s| s.page_error.is_some() && !s.needs_login)
    };
    when(
        move || indices.with(Vec::is_empty),
        move || {
            when(
                move || state.ready.get() && (searching() || failed()),
                move || {
                    view()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .px_6()
                        .gap_3()
                        .child(when(searching, move || icons::search(MUTED)))
                        .child(
                            text(move || {
                                if state.snapshot.with(|s| s.loading.is_some()) {
                                    "正在读取云端记录…"
                                } else if failed() {
                                    "未能读取云端记录"
                                } else if state.snapshot.with(|s| s.needs_login) {
                                    "本机没有匹配项，请重新登录"
                                } else if state.partial_history() {
                                    "已加载的记录中没有匹配项"
                                } else {
                                    "没有找到匹配的念头"
                                }
                            })
                            .text_size(px(17.0))
                            .font_weight(FontWeight(600))
                            .text_color(INK),
                        )
                        .child(
                            when(failed, move || {
                                action_centered(
                                    "重新加载",
                                    || false,
                                    move || state.sync(murmur_core::Loading::Refresh),
                                )
                            })
                            .otherwise(move || {
                                when(
                                    move || {
                                        state.signed_in.get()
                                            && state.partial_history()
                                            && !state.snapshot.with(|s| s.needs_login)
                                    },
                                    move || {
                                        action_centered(
                                            "搜索全部历史记录",
                                            move || state.snapshot.with(|s| s.loading.is_some()),
                                            move || state.sync(murmur_core::Loading::SyncAll),
                                        )
                                    },
                                )
                            }),
                        )
                        .child(when(searching, move || {
                            action_centered_with(
                                "查看全部记录",
                                move || {
                                    if state.snapshot.with(|s| s.entries.is_empty()) {
                                        "清空搜索"
                                    } else {
                                        "查看全部记录"
                                    }
                                },
                                || false,
                                move || state.close_search(),
                            )
                        }))
                },
            )
            .otherwise(move || empty(state))
        },
    )
    .otherwise(move || {
        // Keep the ordinary timeline's reading position separate from search results.
        when(searching, move || render(indices))
            .otherwise(move || reading_position(render(indices), state))
    })
}

// Restore by identity, never by a stale index after inserts or deletion.
// Filtered results must not overwrite the unfiltered timeline bookmark.
fn reading_position(list: nsh_core::element::List, state: Capture) -> nsh_core::element::List {
    let list = list.test_id("timeline-list");
    let anchor = state.nav.reading_anchor.get();
    let index = anchor.and_then(|id| {
        state
            .snapshot
            .with_untracked(|s| s.entries.iter().position(|entry| entry.local_id == id))
    });
    let list = match index {
        Some(index) if index > 0 => list.initial_scroll_index(index),
        _ => list,
    };
    list.on_viewable_items_change(move |event: &ViewableItems| {
        if let Some((first, _)) = event.viewable
            && !state.searching()
        {
            let id = state
                .snapshot
                .with_untracked(|s| s.entries.get(first).map(|entry| entry.local_id));
            state.nav.reading_anchor.replace(id);
        }
    })
}

pub(super) fn feed(
    indices: Memo<Vec<usize>>,
    state: Capture,
    card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>>,
) -> nsh_core::element::List {
    list(
        move || indices.with(|v| v.len()),
        move |at| {
            let row = computed(move || {
                let pos = at.index();
                let list_idx = indices.with(|v| v.get(pos).copied())?;
                let prev_idx = pos
                    .checked_sub(1)
                    .and_then(|p| indices.with(|v| v.get(p).copied()));
                state.snapshot.with(|s| {
                    let entry = s.entries.get(list_idx)?;
                    let date = day(entry.created_ms);
                    let start = match prev_idx.and_then(|pi| s.entries.get(pi)) {
                        None => true,
                        Some(prev) => day(prev.created_ms).date_naive() != date.date_naive(),
                    };
                    let metadata = crate::library::display_fragment(entry).cloned();
                    let enriching = !entry.sync.needs_attention()
                        && (matches!(entry.sync, murmur_core::SyncState::Pending(_))
                            || metadata.as_ref().is_some_and(|f| {
                                f.enrichment_status == murmur_core::Enrichment::Pending
                            }));
                    Some((
                        start,
                        date,
                        entry.text.clone(),
                        entry.input_type == "voice",
                        metadata,
                        enriching,
                        entry.local_id,
                        entry.media.clone(),
                        crate::library::sync_label(entry),
                    ))
                })
            });
            let card_ref = element_ref();
            let open = move |confirm| {
                if let Some(local_id) = row.with_untracked(|r| r.as_ref().map(|r| r.6)) {
                    state.open(Page::Record { local_id, confirm });
                }
            };
            let open_menu = move || {
                // A conflict card hides the cloud text. Show both versions before allowing deletion.
                if row.with_untracked(|r| r.as_ref().is_some_and(|r| r.8.is_some())) {
                    open(false);
                    return;
                }
                if let Some(local_id) = row.with_untracked(|r| r.as_ref().map(|r| r.6))
                    && let Some(target) = crate::library::DeleteTarget::capture(state, local_id)
                {
                    dismiss_keyboard();
                    card_menu.set(Some((target, card_ref)));
                }
            };
            let title = move || {
                row.with(|r| {
                    let row = r.as_ref()?;
                    let title = &row.4.as_ref()?.title;
                    (!title.is_empty() && title != &row.2).then(|| title.clone())
                })
            };
            let tag_list = move || {
                row.with(|r| {
                    r.as_ref()
                        .and_then(|r| r.4.as_ref())
                        .map(|f| f.tags.clone())
                        .unwrap_or_default()
                })
            };

            view()
                .px_4()
                .child(when(
                    move || row.with(|r| r.as_ref().is_some_and(|r| r.0)),
                    move || {
                        // Direction A Editorial date divider: serif date heading + quiet secondary date + trailing hairline
                        view()
                            .pt_5()
                            .pb_2()
                            .px_1()
                            .flex_row()
                            .items_baseline()
                            .gap_2()
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| friendly_day_parts(r.1).0)
                                            .unwrap_or_default()
                                    })
                                })
                                .font_family(editorial_serif())
                                .text_size(px(19.0))
                                .font_weight(FontWeight(600))
                                .text_color(INK),
                            )
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| friendly_day_parts(r.1).1)
                                            .unwrap_or_default()
                                    })
                                })
                                .text_size(px(11.5))
                                .text_color(MUTED),
                            )
                            .child(view().flex_1().h(px(1.0)).bg(RULE).opacity(0.65))
                    },
                ))
                .child(
                    // Journey-style rounded floating card with subtle shadow & border beam.
                    press_view(
                        view()
                            .element_ref(&card_ref)
                            .on_press(move || open(false))
                            .on_long_press(open_menu)
                            .relative()
                            .overflow_hidden()
                            .w_full()
                            .mb_3()
                            .p_4()
                            .gap_2()
                            .rounded(px(18.0))
                            .bg(SURFACE)
                            .border_1()
                            .border_color(move || {
                                if state.nav.located.get().is_some_and(|id| {
                                    row.with(|r| r.as_ref().is_some_and(|v| v.6 == id))
                                }) {
                                    RING
                                } else {
                                    RULE
                                }
                            })
                            .shadow_sm()
                            .hover(|s| s.bg(CARD_HOVER).border_color(RING)),
                        0.985,
                    )
                    .child(shaders::border_beam_overlay(
                        18.0,
                        0.38,
                        move || {
                            state.signed_in.get() && row.with(|r| r.as_ref().is_some_and(|r| r.5))
                        },
                        false,
                    ))
                    .child(
                        // Top row: tabular time + subtle voice pill
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                text(move || {
                                    row.with(|r| {
                                        r.as_ref()
                                            .map(|r| r.1.format("%H:%M").to_string())
                                            .unwrap_or_default()
                                    })
                                })
                                .text_size(px(11.5))
                                .text_color(MUTED),
                            )
                            .child(when(
                                move || row.with(|r| r.as_ref().is_some_and(|r| r.8.is_some())),
                                move || {
                                    text(move || {
                                        row.with(|r| {
                                            r.as_ref().and_then(|r| r.8).unwrap_or_default()
                                        })
                                    })
                                    .text_size(px(12.0))
                                    .text_color(ERROR)
                                },
                            ))
                            .child(when(
                                move || row.with(|r| r.as_ref().is_some_and(|r| r.3)),
                                || icons::voice_mini(ERROR),
                            )),
                    )
                    .child(when(
                        move || title().is_some(),
                        move || {
                            highlighted_serif_text(
                                move || title().unwrap_or_default(),
                                state.nav.search_query,
                                17.0,
                                Some(FontWeight(600)),
                                INK,
                                1.42,
                            )
                        },
                    ))
                    .child(when(
                        move || row.with(|r| r.as_ref().is_some_and(|r| !r.2.trim().is_empty())),
                        move || {
                            note_body(
                                move || {
                                    row.with(|r| {
                                        r.as_ref().map(|r| r.2.clone()).unwrap_or_default()
                                    })
                                },
                                state.nav.search_query,
                            )
                        },
                    ))
                    .child(when(
                        move || row.with(|r| r.as_ref().is_some_and(|r| !r.7.is_empty())),
                        move || {
                            let items = row
                                .with(|r| r.as_ref().map(|r| r.7.clone()))
                                .unwrap_or_default();
                            view().pt_1().child(media::card_media_grid(state, items))
                        },
                    ))
                    // Semantic iconized tag chips (or quiet sparkle shimmer while AI enriches)
                    .child(
                        when(
                            move || !tag_list().is_empty(),
                            move || tag_chips(tag_list, state.nav.search_query),
                        )
                        .otherwise(move || {
                            when(
                                move || {
                                    state.signed_in.get()
                                        && row.with(|r| r.as_ref().is_some_and(|r| r.5))
                                },
                                || {
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .pt(px(2.0))
                                        .opacity(0.55)
                                        .child(icons::sparkle(MUTED))
                                        .child(
                                            view()
                                                .w(px(40.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(ACCENT_SOFT),
                                        )
                                        .child(
                                            view()
                                                .w(px(28.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(ACCENT_SOFT),
                                        )
                                },
                            )
                        }),
                    ),
                )
        },
    )
    .key_at(move |i| {
        indices.with(|v| v.get(i).copied()).and_then(|idx| {
            state
                .snapshot
                .with(|s| s.entries.get(idx).map(|e| e.local_id))
        })
    })
    .header(
        view()
            .pt(move || {
                if state.nav.search_open.get() {
                    px(0.)
                } else {
                    px(62.)
                }
            })
            .child(search_scope(state)),
    )
    .footer(view().pb(px(92.0)).child(account::more(state)))
    .on_load_more(move || {
        if state
            .snapshot
            .with_untracked(|s| s.has_more && s.page_error.is_none())
        {
            state.sync(murmur_core::Loading::More)
        }
    })
    .refreshing(move || {
        state
            .snapshot
            .with(|s| s.loading == Some(murmur_core::Loading::Refresh))
    })
    .on_refresh(move || state.sync(murmur_core::Loading::Refresh))
    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
    .estimated_item_size(px(124.0))
    .element_ref(&state.nav.list)
    .flex_1()
}

// ============================================================================
// Root Home View: Galac-Style Slide-Push Sidebar + Single-Page 「念念」
// ============================================================================

pub fn timeline(state: Capture) -> impl IntoElement {
    let w = drawer::DRAWER_WIDTH;
    let card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>> = signal(None);
    // Native UI-thread animated value driving both 1:1 finger tracking and spring settle
    let drawer_x = animated_value(if state.nav.drawer_open.get_untracked() {
        w
    } else {
        0.0
    });
    let dragging = signal(false);
    let from_pan = std::rc::Rc::new(std::cell::Cell::new(false));
    let from_pan_effect = from_pan.clone();

    // Clamped + gentle rubber-band resistance beyond DRAWER_WIDTH
    let page_x = drawer_x.interpolate(&[-40.0, 0.0, w, w + 80.0], &[0.0, 0.0, w, w + 22.0]);
    let page_scale = drawer_x.interpolate(&[0.0, w], &[1.0, 0.96]);
    let sidebar_x = drawer_x.interpolate(&[0.0, w], &[-36.0, 0.0]);

    // Sync programmatic drawer_open toggles (☰ button, nav row tap, peeking tap) into spring physics
    effect(move || {
        let open = state.nav.drawer_open.get();
        if from_pan_effect.take() || dragging.get_untracked() {
            return;
        }
        let target = if open { w } else { 0.0 };
        if reduce_motion() {
            drawer_x.set(target);
        } else {
            let _ = drawer_x.spring(target, drawer_spring(None));
        }
    });

    // Hardware back on a non-Timeline peer section returns cleanly to Timeline.
    on_back_press(move || {
        if state.nav.routes.with_untracked(|r| r.is_empty())
            && state.nav.section.get_untracked() != Section::Timeline
        {
            state.nav.section.set(Section::Timeline);
            true
        } else {
            false
        }
    });

    let drawer_shown = move || state.nav.drawer_open.get() || dragging.get();

    view()
        .flex_1()
        .bg(DRAWER)
        .overflow_hidden()
        .pan_values(Some(&drawer_x), None)
        .pan_activation(
            nsh_core::PanActivation::default()
                .active_offset_x(px(12.0))
                .fail_offset_y(px(12.0)),
        )
        .pan_enabled(move || {
            !state.editor.compose_open.get()
                && !state.nav.search_open.get()
                && !state.nav.settings_open.get()
                && state.voice.phase.get() == crate::voice::Phase::Text
        })
        .on_pan_start(move |_: &nsh_core::element::PanEvent| {
            dragging.set(true);
            state.nav.user_menu_open.set(false);
        })
        .on_pan_end(move |e: &nsh_core::element::PanEvent| {
            let current = e.value_x.unwrap_or_else(|| {
                if state.nav.drawer_open.get_untracked() {
                    w
                } else {
                    0.0
                }
            });
            let projected = current + e.velocity_x * 0.14;
            let open = if e.cancelled {
                state.nav.drawer_open.get_untracked()
            } else {
                projected > w * 0.42 || e.velocity_x > 420.0
            };
            let target = if open { w } else { 0.0 };
            from_pan.set(true);
            dragging.set(false);
            state.nav.drawer_open.set(open);
            if reduce_motion() {
                drawer_x.set(target);
            } else {
                let _ = drawer_x.spring(target, drawer_spring(Some(e.velocity_x)));
            }
        })
        // Keep left slide-out drawer persistently mounted behind the main page (zero mount/decode
        // stall and no UIKit ancestor-opacity bug over GlassEffect/UIVisualEffectView on iOS).
        .child(
            view()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .bind_translate_x(&sidebar_x)
                .pointer_events(move || {
                    if state.nav.drawer_open.get() {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .child(drawer::sidebar(state)),
        )
        .child(
            // Main 「念念」 page: tracks finger 1:1 on UI thread & springs into 44pt Galac card
            view()
                .flex_1()
                .bg(PAPER)
                .rounded(move || if drawer_shown() { px(44.0) } else { px(0.0) })
                .border_1()
                .border_color(move || {
                    if drawer_shown() {
                        RULE
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .transition_all()
                .duration(drawer_duration)
                .ease_spring(drawer_spring(None))
                .bind_translate_x(&page_x)
                .bind_scale(&page_scale)
                .overflow_hidden()
                .p_safe_area()
                .pb_keyboard()
                .items_center()
                .child(
                    // Full-bleed peer section content scrolling underneath floating Liquid Glass chrome
                    view()
                        .relative()
                        .w_full()
                        .max_w(px(620.0))
                        .flex_1()
                        .child(when(state.nav.search_open, move || search_bar(state)))
                        .child(
                            view()
                                .flex_1()
                                .child(
                                    when(
                                        move || state.nav.section.get() == Section::Spines,
                                        move || {
                                            let enter = motion().entering(motion::section_enter());
                                            view()
                                                .flex_1()
                                                .bind_motion(&enter)
                                                .child(spines::overview::mobile_tab(state))
                                        },
                                    )
                                    .otherwise(move || {
                                        when(
                                            move || state.nav.section.get() == Section::Review,
                                            move || {
                                                let enter =
                                                    motion().entering(motion::section_enter());
                                                view()
                                                    .flex_1()
                                                    .bind_motion(&enter)
                                                    .child(library::review_tab(state))
                                            },
                                        )
                                        .otherwise(
                                            move || {
                                                let enter =
                                                    motion().entering(motion::section_enter());
                                                view().flex_1().bind_motion(&enter).child(
                                                    timeline_results(state, move |indices| {
                                                        feed(indices, state, card_menu)
                                                    }),
                                                )
                                            },
                                        )
                                    }),
                                )
                                .child(when(state.editor.compose_open, move || {
                                    // Tap any blank area above the composer to dismiss keyboard
                                    // and fold back into the 52pt mini capsule (preserving any draft).
                                    view()
                                        .on_press(move || {
                                            dismiss_keyboard();
                                            state.close_composer();
                                        })
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                })),
                        )
                        .child(when(
                            move || !state.nav.search_open.get(),
                            move || {
                                view()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .child(top_bar(state))
                            },
                        ))
                        .child(when(
                            move || {
                                state.nav.section.get() == Section::Timeline
                                    && !state.nav.search_open.get()
                            },
                            move || {
                                view()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .child(capture_dock(state))
                            },
                        )),
                )
                .child(when(state.nav.drawer_open, move || {
                    // Tap the peeking main page to close drawer (no dark scrim, Galac style)
                    button()
                        .accessibility_label("收起侧边栏")
                        .on_press(move || state.close_drawer())
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                })),
        )
        .child(crate::ui::afterthoughts::toast(state))
        .child(card_context_popover(state, card_menu))
        .child(login_prompt_dialog(state))
        .child(filters::overlay(state))
        .child(media::lightbox_overlay(state))
        .child(settings::sheet(state))
}

/// Single shared login dialog for cloud-only tabs (Spines / Topics / Review) when browsing as a guest.
pub(super) fn login_prompt_dialog(state: Capture) -> impl IntoElement {
    when(
        move || state.nav.login_prompt.with(Option::is_some),
        move || {
            let enter = motion().entering(surface_enter());
            nsh_base::dialog()
                .on_cancel(move || state.nav.login_prompt.set(None))
                .flex_1()
                .px_5()
                .items_center()
                .justify_center()
                .bg(AdaptiveColor::new(rgba(0x00000038), rgba(0x00000072)))
                .child(
                    view()
                        .on_press(move || state.nav.login_prompt.set(None))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0(),
                )
                .child(
                    glass_panel(
                        view()
                            .w_full()
                            .max_w(px(340.0))
                            .p_5()
                            .rounded(px(22.0))
                            .gap_4(),
                    )
                    .bind_motion(&enter)
                    .child(
                        view()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(icons::brand_mark(22.0))
                                    .child(
                                        text("请先登录")
                                            .text_size(px(16.0))
                                            .font_weight(FontWeight(600))
                                            .text_color(INK),
                                    ),
                            )
                            .child(
                                text(move || state.nav.login_prompt.get().unwrap_or_default())
                                    .text_size(px(13.5))
                                    .text_color(MUTED)
                                    .line_height(nsh_core::LineHeight::Multiple(1.5)),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(action(
                                "稍后再说",
                                || false,
                                move || state.nav.login_prompt.set(None),
                            ))
                            .child(primary_action(
                                "去登录",
                                || false,
                                move || {
                                    state.nav.login_prompt.set(None);
                                    state.nav.settings_open.set(true);
                                },
                            )),
                    ),
                )
        },
    )
}

pub(super) fn card_context_popover(
    state: Capture,
    card_menu: Signal<Option<(crate::library::DeleteTarget, ElementRef)>>,
) -> impl IntoElement {
    let card_confirm_delete = signal(false);
    let card_deleting = signal(false);
    let close_card_menu = move || {
        card_menu.set(None);
        card_confirm_delete.set(false);
        card_deleting.set(false);
    };

    let delete = move || {
        let Some((target, _)) = card_menu.get_untracked() else {
            return;
        };
        let Some(session) = state.session.get() else {
            return;
        };
        if target.blocked_by_draft(state) {
            close_card_menu();
            return;
        }
        card_deleting.set(true);
        spawn(async move {
            let result = target.apply(&session).await;
            card_deleting.set(false);
            if let Ok(token) = result {
                if let Some(id) = token {
                    state.notify(Some(id), "已移入余念");
                }
                state.cache.thread_revision.update(|n| *n += 1);
                close_card_menu();
            } else {
                state.notice.set("暂时无法删除，请稍后重试。");
            }
        });
    };
    popover()
        .open(move || Some(card_menu.with(Option::is_some)))
        .anchor(move || {
            card_menu.with(|m| {
                m.as_ref()
                    .and_then(|(_, r)| Option::<ElementTarget>::from(*r))
            })
        })
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(8.0))
        .margin(px(16.0))
        .on_open_change(move |e: &PopoverEvent| {
            if let PopoverEvent::OpenChange(false, _) = e
                && !card_deleting.get_untracked()
            {
                close_card_menu();
            }
        })
        .child(
            when(card_confirm_delete, move || {
                // Compact concentric Liquid Glass confirmation bubble: [ 取消 | 确定删除 ]
                let enter = nsh_core::prelude::motion().entering(motion::menu_swell());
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
                            .disabled(move || card_deleting.get())
                            .on_press(move || card_confirm_delete.set(false))
                            .h(px(40.0))
                            .px_4()
                            .rounded_full()
                            .bg(hover_wash())
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(active_wash()))
                            .disabled_style(|s| s.opacity(0.45))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.95,
                    )
                    .child(
                        text("取消")
                            .text_size(px(14.5))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                    ),
                )
                .child(
                    press_button(
                        button()
                            .accessibility_label("确定删除")
                            .disabled(move || card_deleting.get())
                            .on_press(delete)
                            .h(px(40.0))
                            .px_4()
                            .rounded_full()
                            .bg(ERROR)
                            .items_center()
                            .justify_center()
                            .disabled_style(|s| s.opacity(0.45))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.95,
                    )
                    .child(
                        text("确定删除")
                            .text_size(px(14.5))
                            .font_weight(FontWeight(600))
                            .text_color(ON_ERROR),
                    ),
                )
            })
            .otherwise(move || {
                // Liquid Glass Menu geometry aligned with liquidglass.onemorethink.dev/docs/menu:
                // 24pt outer radius, 6pt padding, concentric 18pt rows (40pt high, 14pt horizontal inset).
                let enter = nsh_core::prelude::motion().entering(motion::menu_swell());
                glass_panel(
                    view()
                        .w(px(180.0))
                        .p(px(6.0))
                        .rounded(px(24.0))
                        .overflow_hidden(),
                )
                .bind_motion(&enter)
                .child(
                    press_button(
                        button()
                            .accessibility_label("编辑")
                            .on_press(move || {
                                if let Some((target, _)) = card_menu.get_untracked() {
                                    let local_id = target.local_id;
                                    close_card_menu();
                                    if is_desktop_wide() {
                                        state.nav.selected_record.set(Some(local_id));
                                    } else {
                                        state.open(Page::Record {
                                            local_id,
                                            confirm: false,
                                        });
                                    }
                                }
                            })
                            .w_full()
                            .h(px(40.0))
                            .px(px(14.0))
                            .rounded(px(18.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .hover(|s| s.bg(hover_wash()))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.97,
                    )
                    .child(icons::pen(INK))
                    .child(
                        text("编辑")
                            .text_size(px(15.0))
                            .font_weight(FontWeight(500))
                            .text_color(INK),
                    ),
                )
                .child(when(
                    move || {
                        card_menu.with(|m| {
                            m.is_some_and(|(target, _)| {
                                state.snapshot.with(|s| {
                                    s.entries.iter().any(|e| {
                                        e.local_id == target.local_id && !e.text.is_empty()
                                    })
                                })
                            })
                        })
                    },
                    move || {
                        button()
                            .accessibility_label("复制正文")
                            .w_full()
                            .h(px(40.0))
                            .px(px(14.0))
                            .rounded(px(18.0))
                            .justify_center()
                            .hover(|s| s.bg(hover_wash()))
                            .on_press(move || {
                                let Some((target, _)) = card_menu.get_untracked() else {
                                    return;
                                };
                                let Some(content) = state.snapshot.with_untracked(|s| {
                                    s.entries
                                        .iter()
                                        .find(|e| e.local_id == target.local_id)
                                        .map(|e| e.text.clone())
                                }) else {
                                    return;
                                };
                                let write = nsh_core::element::set_clipboard_text(content);
                                close_card_menu();
                                state.owner.run(|| {
                                    spawn(async move {
                                        state.notify(
                                            None,
                                            if matches!(
                                                write.await,
                                                nsh_core::element::ClipboardWrite::Failed
                                            ) {
                                                "未能复制正文"
                                            } else {
                                                "已复制正文"
                                            },
                                        );
                                    })
                                });
                            })
                            .child(text("复制正文").text_size(px(15.0)).text_color(INK))
                    },
                ))
                .child(view().mx(px(14.0)).my(px(4.0)).h(px(1.0)).bg(RULE))
                .child(
                    press_button(
                        button()
                            .accessibility_label("删除记录")
                            .disabled(move || card_deleting.get())
                            .on_press(move || {
                                if let Some((target, _)) = card_menu.get_untracked() {
                                    if target.requires_confirmation(state) {
                                        card_confirm_delete.set(true)
                                    } else {
                                        delete()
                                    }
                                }
                            })
                            .w_full()
                            .h(px(40.0))
                            .px(px(14.0))
                            .rounded(px(18.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .hover(|s| s.bg(ERROR_SOFT))
                            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                        0.97,
                    )
                    .child(icons::trash(ERROR))
                    .child(
                        text("删除记录")
                            .text_size(px(15.0))
                            .font_weight(FontWeight(500))
                            .text_color(ERROR),
                    ),
                )
            }),
        )
}
