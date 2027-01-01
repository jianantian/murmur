//! Adaptive photo grids, composer thumbnail strip, and full-screen lightbox.
use super::{glass_orb, icons, motion, press_button, theme::*};
use crate::store::Capture;
use murmur_core::MediaAttachment;
use nsh_base::{button, dialog};
use nsh_core::prelude::*;
use std::{cell::Cell, rc::Rc, time::Instant};

const SAMPLE_EVERY: u8 = 16;

fn sampled_source(draw: u8, src: impl FnOnce() -> String) -> Option<(Instant, &'static str)> {
    draw.is_multiple_of(SAMPLE_EVERY)
        .then(|| (Instant::now(), source_kind(&src())))
}

fn source_kind(src: &str) -> &'static str {
    if src.starts_with("https://") || src.starts_with("http://") {
        "remote"
    } else {
        "local"
    }
}

// Sample at start so successful and failed loads have the same denominator.
// The lightbox reuses its element as the user changes photos.
fn measured_image(
    state: Capture,
    surface: &'static str,
    src: impl Fn() -> String + Clone + 'static,
) -> nsh_core::element::Image {
    let started = Rc::new(Cell::new(None::<(Instant, &'static str)>));
    let finish = {
        let started = started.clone();
        move |ok: bool| {
            if let Some((start, source)) = started.take() {
                state.track_image_load(serde_json::json!({
                    "surface": surface, "source": source, "ok": ok,
                    "latency_ms": start.elapsed().as_millis() as u64,
                    "sample_every": SAMPLE_EVERY,
                }));
            }
        }
    };
    let failed = finish.clone();
    image(src.clone())
        .on_load_start(move || {
            started.set(sampled_source(
                murmur_core::Uuid::new_v4().as_bytes()[0],
                &src,
            ));
        })
        .on_load(move |_: &_| finish(true))
        .on_error(move |_: &str| failed(false))
}

/// Resolves the best display source for an attachment: local file path when available
/// on disk (instant offline render), falling back to the presigned remote URL.
pub(super) fn attachment_src(m: &MediaAttachment) -> String {
    if let Some(path) = &m.local_path
        && !path.is_empty()
        && std::path::Path::new(path).exists()
    {
        return path.clone();
    }
    m.url.clone()
}

// Keep the last row filled without promoting a lone trailing photo to a hero.
fn photo_rows(count: usize) -> Vec<usize> {
    let rows = if count == 4 { 2 } else { count.div_ceil(3) };
    (0..rows)
        .map(|row| count / rows + usize::from(row < count % rows))
        .collect()
}

pub(super) fn card_media_grid(state: Capture, items: Vec<MediaAttachment>) -> AnyElement {
    let mut dimensions = None;
    let mut sources = Vec::with_capacity(items.len());
    for item in &items {
        let src = attachment_src(item);
        if !src.is_empty() {
            dimensions = item.width.zip(item.height);
            sources.push(src);
        }
    }
    if sources.is_empty() {
        return view().into_element();
    }
    let count = sources.len();
    if count == 1 {
        let src = sources[0].clone();
        let ratio = dimensions
            .filter(|&(w, h)| w > 0 && h > 0)
            .map_or(1.6, |(w, h)| (w as f32 / h as f32).clamp(1.0, 2.2));
        let all = sources.clone();
        return button()
            .test_id(crate::test_ids::PHOTO_VIEW_SINGLE)
            .accessibility_label(crate::i18n::a11y("media.view_photo"))
            .on_press(move || state.nav.lightbox.set(Some((all.clone(), 0))))
            .w_full()
            .aspect_ratio(ratio)
            .max_h(px(280.))
            .rounded(px(14.0))
            .border_curve(BorderCurve::Continuous)
            .overflow_hidden()
            .border_1()
            .border_color(RULE)
            .bg(ACCENT_SOFT)
            .child(
                measured_image(state, "grid", move || src.clone())
                    .w_full()
                    .h_full()
                    .object_fit(ResizeMode::Cover),
            )
            .into_element();
    }

    let mut container = view().w_full().gap(px(4.0));
    let mut photos = sources.iter().enumerate();
    for cols in photo_rows(count) {
        let mut row = view()
            .w_full()
            .flex_row()
            .gap(px(4.0))
            .aspect_ratio(if cols == 2 { 2.4 } else { 3.0 })
            .max_h(px(if cols == 2 { 176. } else { 136. }));
        for (idx, src) in photos.by_ref().take(cols) {
            let src = src.clone();
            let all = sources.clone();
            row = row.child(
                button()
                    .test_id(&crate::test_ids::photo_view(idx + 1))
                    .accessibility_label(move || {
                        let index = idx + 1;
                        Some(SharedString::from(crate::i18n::tr_args(
                            "media.view_photo_n",
                            &[("index", &index)],
                        )))
                    })
                    .on_press(move || state.nav.lightbox.set(Some((all.clone(), idx))))
                    .flex_1()
                    .h_full()
                    .rounded(px(10.))
                    .border_curve(BorderCurve::Continuous)
                    .overflow_hidden()
                    .border_1()
                    .border_color(RULE)
                    .bg(ACCENT_SOFT)
                    .child(
                        measured_image(state, "grid", move || src.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Cover),
                    ),
            );
        }
        container = container.child(row);
    }
    container.into_element()
}

// Keep the image visible under the 44pt hit area.
fn draft_action(state: Capture, icon: impl IntoElement) -> nsh_base::ButtonElement {
    button()
        .disabled(move || state.editor.saving.get() || state.editor.picking_images.get())
        .absolute()
        .w(px(44.))
        .h(px(44.))
        .items_center()
        .justify_center()
        .focus_visible(|s| s.outline(px(2.)).outline_color(RING))
        .child(
            view()
                .w(px(26.))
                .h(px(26.))
                .rounded_full()
                .bg(AdaptiveColor::new(rgba(0x000000A8), rgba(0x000000C8)))
                .items_center()
                .justify_center()
                .child(icon),
        )
}

/// Horizontal thumbnail strip inside the expanded composer showing up to 9 picked images.
pub(super) fn draft_strip(state: Capture) -> impl IntoElement {
    when(
        move || state.editor.draft_images.with(|v| !v.is_empty()),
        move || {
            let items = computed(move || state.editor.draft_images.get());
            view().w_full().child(
                scroll().horizontal().w_full().child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .py_1()
                        .child(each(
                            items,
                            |img| img.local_path.clone(),
                            move |item, _| {
                                let path = item.with_untracked(|img| img.local_path.clone());
                                let remove_path = path.clone();
                                let key = path.clone();
                                let position = computed(move || {
                                    state
                                        .editor
                                        .draft_images
                                        .with(|imgs| imgs.iter().position(|v| v.local_path == key))
                                });
                                let move_key = path.clone();
                                view()
                                    .relative()
                                    .w(px(92.0))
                                    .h(px(62.0))
                                    .rounded(px(12.0))
                                    .border_curve(BorderCurve::Continuous)
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(RULE)
                                    .bg(ACCENT_SOFT)
                                    .child(
                                        measured_image(state, "draft", move || path.clone())
                                            .w_full()
                                            .h_full()
                                            .object_fit(ResizeMode::Cover),
                                    )
                                    .child(when(
                                        move || position.get().is_some_and(|i| i > 0),
                                        move || {
                                            let key = move_key.clone();
                                            draft_action(
                                                state,
                                                icons::back(AdaptiveColor::rgb(0xffffff, 0xffffff)),
                                            )
                                            .test_id(crate::test_ids::DRAFT_PHOTO_MOVE_PREV)
                                            .accessibility_label(move || {
                                                let index = position.get().unwrap_or_default() + 1;
                                                Some(SharedString::from(crate::i18n::tr_args(
                                                    "media.move_prev_n",
                                                    &[("index", &index)],
                                                )))
                                            })
                                            .on_press(move || {
                                                state.editor.draft_images.update(|items| {
                                                    if let Some(i) = items
                                                        .iter()
                                                        .position(|img| img.local_path == key)
                                                        && i > 0
                                                    {
                                                        items.swap(i - 1, i);
                                                    }
                                                })
                                            })
                                            .left(px(0.))
                                            .bottom(px(0.))
                                        },
                                    ))
                                    .child(
                                        draft_action(
                                            state,
                                            icons::close(AdaptiveColor::rgb(0xffffff, 0xffffff)),
                                        )
                                        .test_id(crate::test_ids::DRAFT_PHOTO_REMOVE)
                                        .accessibility_label(move || {
                                            Some(SharedString::from(
                                                if items.with(|imgs| imgs.len()) > 1 {
                                                    let index =
                                                        position.get().unwrap_or_default() + 1;
                                                    crate::i18n::tr_args(
                                                        "media.remove_n",
                                                        &[("index", &index)],
                                                    )
                                                } else {
                                                    crate::i18n::tr("media.remove")
                                                },
                                            ))
                                        })
                                        .on_press(move || state.remove_draft_image(&remove_path))
                                        .top(px(0.))
                                        .right(px(0.)),
                                    )
                            },
                        ))
                        .child(when(
                            move || {
                                state
                                    .editor
                                    .draft_images
                                    .with(|v| v.len() < murmur_core::CaptureDraft::MAX_IMAGES)
                            },
                            move || {
                                press_button(
                                    button()
                                        .test_id(crate::test_ids::DRAFT_PHOTO_ADD_MORE)
                                        .accessibility_label(crate::i18n::a11y("media.add_more"))
                                        .on_press(move || state.pick_draft_images())
                                        .w(px(62.0))
                                        .h(px(62.0))
                                        .rounded(px(12.0))
                                        .border_curve(BorderCurve::Continuous)
                                        .border_1()
                                        .border_color(RULE)
                                        .bg(ACCENT_SOFT)
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.border_color(RING))
                                        .child(icons::plus_minimal(MUTED)),
                                    0.94,
                                )
                            },
                        )),
                ),
            )
        },
    )
}

/// Full-screen dark Lightbox modal for inspecting attached images with prev/next navigation.
pub(super) fn lightbox_overlay(state: Capture) -> impl IntoElement {
    when(
        move || state.nav.lightbox.with(Option::is_some),
        move || {
            let enter = nsh_core::prelude::motion().entering(motion::surface_enter());
            let current_src = move || {
                state
                    .nav
                    .lightbox
                    .with(|lb| lb.as_ref().and_then(|(list, idx)| list.get(*idx).cloned()))
                    .unwrap_or_default()
            };
            let counter = move || {
                state
                    .nav
                    .lightbox
                    .with(|lb| {
                        lb.as_ref()
                            .map(|(list, idx)| format!("{} / {}", idx + 1, list.len()))
                    })
                    .unwrap_or_default()
            };
            let has_multiple = move || {
                state
                    .nav
                    .lightbox
                    .with(|lb| lb.as_ref().is_some_and(|(list, _)| list.len() > 1))
            };
            let step = move |delta: isize| {
                state.nav.lightbox.update(|lb| {
                    if let Some((list, idx)) = lb
                        && !list.is_empty()
                    {
                        let len = list.len() as isize;
                        *idx = ((*idx as isize + delta).rem_euclid(len)) as usize;
                    }
                });
            };

            dialog()
                .on_cancel(move || state.nav.lightbox.set(None))
                .flex_1()
                .bg(AdaptiveColor::rgb(0x09090B, 0x09090B))
                .child(
                    view()
                        .flex_1()
                        .p_safe_area()
                        .bind_motion(&enter)
                        .child(
                            // Top bar: counter + close orb
                            view()
                                .px_4()
                                .py_2()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(view().w(px(44.0)))
                                .child(
                                    text(counter)
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight(500))
                                        .text_color(AdaptiveColor::rgb(0xF4F4F6, 0xF4F4F6)),
                                )
                                .child(
                                    glass_orb(
                                        "media.close_preview",
                                        || false,
                                        move || state.nav.lightbox.set(None),
                                        icons::close(AdaptiveColor::rgb(0xF4F4F6, 0xF4F4F6)),
                                    )
                                    .test_id(crate::test_ids::LIGHTBOX_CLOSE),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .px_3()
                                .py_2()
                                .items_center()
                                .justify_center()
                                .test_id("lightbox-photo")
                                .pan_activation(
                                    nsh_core::PanActivation::default()
                                        .active_offset_x(px(14.))
                                        .fail_offset_y(px(18.)),
                                )
                                .pan_enabled(has_multiple)
                                .on_pan_end(move |event: &nsh_core::element::PanEvent| {
                                    let dx = event.translation.x.0;
                                    if !event.cancelled
                                        && dx.abs() >= 44.
                                        && dx.abs() > event.translation.y.0.abs()
                                    {
                                        step(if dx < 0. { 1 } else { -1 });
                                    }
                                })
                                .child(
                                    measured_image(state, "lightbox", current_src)
                                        .w_full()
                                        .h_full()
                                        .object_fit(ResizeMode::Contain),
                                ),
                        )
                        .child(when(has_multiple, move || {
                            view()
                                .px_6()
                                .pb_4()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    glass_orb(
                                        "media.prev_photo",
                                        || false,
                                        move || step(-1),
                                        icons::back(AdaptiveColor::rgb(0xF4F4F6, 0xF4F4F6)),
                                    )
                                    .test_id(crate::test_ids::LIGHTBOX_PREV),
                                )
                                .child(
                                    glass_orb(
                                        "media.next_photo",
                                        || false,
                                        move || step(1),
                                        icons::chevron_right(AdaptiveColor::rgb(
                                            0xF4F4F6, 0xF4F4F6,
                                        )),
                                    )
                                    .test_id(crate::test_ids::LIGHTBOX_NEXT),
                                )
                        })),
                )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_balance_partial_rows_in_source_order() {
        for (n, expected) in [
            (2, vec![2]),
            (3, vec![3]),
            (4, vec![2, 2]),
            (5, vec![3, 2]),
            (6, vec![3, 3]),
            (7, vec![3, 2, 2]),
            (8, vec![3, 3, 2]),
            (9, vec![3, 3, 3]),
        ] {
            assert_eq!(photo_rows(n), expected);
        }
    }

    #[test]
    fn sampling_keeps_only_source_category_and_skips_unsampled_resolution() {
        assert!(sampled_source(1, || panic!("unexpected resolution")).is_none());
        assert_eq!(
            (0..=u8::MAX)
                .filter(|&n| sampled_source(n, String::new).is_some())
                .count(),
            16
        );
        for (src, kind) in [
            ("https://example.org/private?token=secret", "remote"),
            ("/private/image.jpg", "local"),
        ] {
            assert_eq!(sampled_source(0, || src.to_owned()).unwrap().1, kind);
        }
    }
}
