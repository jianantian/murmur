//! Uniform 1.65–1.85px SVG icon set for Murmur, colored via theme tokens.
use super::theme::*;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

fn icon(
    markup: &'static str,
    size: f32,
    tint: impl IntoReactive<AdaptiveColor> + 'static,
) -> impl IntoElement {
    svg(ImageSrc::svg_markup(markup))
        .w(px(size))
        .h(px(size))
        .text_color(tint)
}

/// macOS-style sidebar toggle glyph (rounded frame + left pane divider).
pub fn sidebar_toggle(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="3"/><line x1="9" y1="4" x2="9" y2="20"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn search(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn pen(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn copy(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>"#,
        15.0,
        tint,
    )
}

pub fn mic(size: f32, tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/></svg>"#,
        size,
        tint,
    )
}

/// Voice-reactive microphone glyph: crisp outline with an Editorial Vermilion liquid level
/// rising inside the mic capsule in real time with microphone loudness (`0.0..=1.0`).
pub fn mic_level(size: f32, level: impl Fn() -> f32 + Copy + 'static) -> impl IntoElement {
    // Capsule interior spans roughly y = 14%..60% of the 24x24 viewBox (width ~24%).
    let cap_w = size * 0.24;
    let cap_h = size * 0.44;
    let cap_top = size * 0.13;
    let cap_left = (size - cap_w) * 0.5;
    view()
        .relative()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .child(
            // Bottom-up Vermilion liquid fill masked to the inner mic capsule pill
            view()
                .absolute()
                .top(px(cap_top))
                .left(px(cap_left))
                .w(px(cap_w))
                .h(px(cap_h))
                .rounded_full()
                .overflow_hidden()
                .justify_end()
                .child(
                    view()
                        .w_full()
                        .h(move || {
                            let l = level().clamp(0.0, 1.0);
                            px(cap_h * (0.22 + l * 0.78))
                        })
                        .bg(ERROR)
                        .opacity(move || 0.72 + level().clamp(0.0, 1.0) * 0.28),
                ),
        )
        .child(mic(size, INK))
}

pub fn send(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn close(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn check(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="20 6 9 17 4 12"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn more_horizontal(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="5.5" cy="12" r="1.65"/><circle cx="12" cy="12" r="1.65"/><circle cx="18.5" cy="12" r="1.65"/></svg>"#,
        18.0,
        tint,
    )
}

pub fn trash(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6"/><path d="M14 11v6"/><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/></svg>"#,
        15.0,
        tint,
    )
}

pub fn back(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="15 18 9 12 15 6"/></svg>"#,
        18.0,
        tint,
    )
}

pub fn chevron_right(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polyline points="9 18 15 12 9 6"/></svg>"#,
        14.0,
        tint,
    )
}

pub fn chevron_down(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg>"#,
        17.0,
        tint,
    )
}

fn png_data_uri(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(22 + bytes.len().div_ceil(3) * 4);
    out.push_str("data:image/png;base64,");
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn nav_glass_icon(
    cache: &'static std::sync::OnceLock<String>,
    bytes: &'static [u8],
    size: f32,
    active: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let uri = cache.get_or_init(|| png_data_uri(bytes)).clone();
    image(uri)
        .w(px(size))
        .h(px(size))
        .object_fit(ResizeMode::Contain)
        .opacity(move || if active() { 1.0_f32 } else { 0.72_f32 })
}

/// Bespoke frosted borosilicate glass & Hetian celadon jade icon for 念念.
pub fn nav_murmur(active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    nav_murmur_sized(20.0, active)
}

pub fn nav_murmur_sized(size: f32, active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    static URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    nav_glass_icon(
        &URI,
        include_bytes!("../../assets/icons/nav-murmur.png"),
        size,
        active,
    )
}

/// Bespoke frosted smoked-silver & cinnabar-vermilion glass ribbon icon for 脉络.
pub fn nav_spines(active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    nav_spines_sized(20.0, active)
}

pub fn nav_spines_sized(size: f32, active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    static URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    nav_glass_icon(
        &URI,
        include_bytes!("../../assets/icons/nav-spines.png"),
        size,
        active,
    )
}

/// Bespoke frosted champagne-quartz concentric orbital ring icon for 回顾.
pub fn nav_review(active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    nav_review_sized(20.0, active)
}

pub fn nav_review_sized(size: f32, active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    static URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    nav_glass_icon(
        &URI,
        include_bytes!("../../assets/icons/nav-review.png"),
        size,
        active,
    )
}

/// Bespoke layered smoked amethyst-silver frosted glass petal icon for 余念.
pub fn nav_afterthoughts(active: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    static URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    nav_glass_icon(
        &URI,
        include_bytes!("../../assets/icons/nav-afterthoughts.png"),
        20.0,
        active,
    )
}

pub fn branch(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M6 21V9a9 9 0 0 0 9 9"/></svg>"#,
        17.0,
        tint,
    )
}

pub fn hash(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"><line x1="4" y1="9" x2="20" y2="9"/><line x1="4" y1="15" x2="20" y2="15"/><line x1="10" y1="3" x2="8" y2="21"/><line x1="16" y1="3" x2="14" y2="21"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn calendar(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="18" rx="2"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/></svg>"#,
        17.0,
        tint,
    )
}

/// Bespoke orbital dual-arc sync glyph with center core dot.
pub fn sync_orbital(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M5.2 10.2A7 7 0 0 1 17.6 7.4"/><polyline points="14.5 7.4 17.8 7.4 17.8 4.1"/><path d="M18.8 13.8A7 7 0 0 1 6.4 16.6"/><polyline points="9.5 16.6 6.2 16.6 6.2 19.9"/><circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none"/></svg>"#,
        17.0,
        tint,
    )
}

/// Crisp monochrome archive box glyph for Afterthoughts (余念) in action menus.
pub fn afterthoughts(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="4" rx="1.5"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"/><line x1="10" y1="13" x2="14" y2="13"/></svg>"#,
        16.0,
        tint,
    )
}

pub fn settings(tint: AdaptiveColor) -> impl IntoElement {
    settings_sized(15.0, tint)
}

pub fn settings_sized(size: f32, tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#,
        size,
        tint,
    )
}

pub fn log_out(tint: AdaptiveColor) -> impl IntoElement {
    log_out_sized(15.0, tint)
}

pub fn log_out_sized(size: f32, tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg>"#,
        size,
        tint,
    )
}

pub fn log_in_sized(size: f32, tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4"/><polyline points="10 17 15 12 10 7"/><line x1="15" y1="12" x2="3" y2="12"/></svg>"#,
        size,
        tint,
    )
}

pub fn user(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M4.5 20.5a7.5 7.5 0 0 1 15 0"/></svg>"#,
        17.0,
        tint,
    )
}

/// Murmur's official "接住" (cradle) brand logo: matte ink/silver open cradle + celadon jade pebble.
pub fn brand_mark(size: f32) -> impl IntoElement {
    svg(ImageSrc::svg_markup(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="none"><path d="M43 19C50 19 53 25 50 32C46 40 44 46 49 52C54 58 64 57 70 49C74 44 79 42 82 46C86 52 84 65 76 74C67 83 54 85 40 83C25 81 16 70 16 54C16 36 28 19 43 19Z" fill="currentColor"/><path d="M55 37C61 32 70 31 73 36C76 41 72 49 65 53C58 56 51 54 49 49C47 44 50 40 55 37Z" fill="#658970"/></svg>"##,
    ))
    .w(px(size))
    .h(px(size))
    .text_color(INK)
}

/// Compact 3-bar acoustic micro-mark for voice thought cards in the timeline.
pub fn voice_mini(tint: AdaptiveColor) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(1.5))
        .h(px(11.0))
        .children(
            [(5.0_f32, 0.65_f32), (10.0, 1.0), (6.5, 0.75)]
                .into_iter()
                .map(|(h, op)| {
                    view()
                        .w(px(1.8))
                        .h(px(h))
                        .rounded_full()
                        .bg(tint)
                        .opacity(op)
                }),
        )
}

/// Minimal 4-point sparkle glyph for AI enrichment shimmer states.
pub fn sparkle(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2l2.1 7.2L21 12l-6.9 2.8L12 22l-2.1-7.2L3 12l6.9-2.8z"/></svg>"#,
        11.0,
        tint,
    )
}

pub fn sparkle_orb(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M11 3l1.7 5.3L18 10l-5.3 1.7L11 17l-1.7-5.3L4 10l5.3-1.7L11 3z"/><path d="M19 15l.7 2.3L22 18l-2.3.7L19 21l-.7-2.3L16 18l2.3-.7L19 15z"/></svg>"#,
        18.0,
        tint,
    )
}

pub fn photo(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="3.2"/><circle cx="8.75" cy="9.75" r="1.35" fill="currentColor" stroke="none"/><path d="M21 15.2l-4.2-4.2a1.6 1.6 0 0 0-2.26 0L7.2 18.3"/><path d="M11.6 14.2l-1.9-1.9a1.5 1.5 0 0 0-2.12 0L3.5 16.4"/></svg>"#,
        17.5,
        tint,
    )
}

pub fn plus_minimal(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>"#,
        18.0,
        tint,
    )
}

pub fn lock(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2.5"/><path d="M8 11V7.5a4 4 0 0 1 8 0V11"/></svg>"#,
        15.0,
        tint,
    )
}

pub fn appearance(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><path d="M12 3.5a8.5 8.5 0 0 1 0 17z" fill="currentColor" stroke="none"/></svg>"#,
        15.0,
        tint,
    )
}

pub fn chevron_up(tint: AdaptiveColor) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M6 15l6-6 6 6"/></svg>"#,
        14.0,
        tint,
    )
}

pub fn info(tint: impl IntoReactive<AdaptiveColor> + 'static) -> impl IntoElement {
    icon(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><line x1="12" y1="11" x2="12" y2="16"/><circle cx="12" cy="8" r="0.8" fill="currentColor" stroke="none"/></svg>"#,
        15.0,
        tint,
    )
}

/// Maps a semantic tag name to a bespoke 11.5pt monochrome SVG icon, falling back to a
/// crisp minimal `#` glyph for uncategorized tags.
pub fn tag_icon(tag: &str, tint: AdaptiveColor) -> AnyElement {
    let t = tag.trim().to_ascii_lowercase();
    let svg = if contains_any(
        &t,
        &[
            "灵感", "想法", "创意", "思考", "哲学", "洞察", "反思", "idea", "thought", "insight",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l1.8 5.4L19.2 10.2l-5.4 1.8L12 17.4l-1.8-5.4L4.8 10.2l5.4-1.8L12 3z"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "产品", "设计", "交互", "视觉", "审美", "界面", "ui", "ux", "design", "product",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2 19 9 12 22 5 9 12 2"/><line x1="5" y1="9" x2="19" y2="9"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "工作", "项目", "代码", "技术", "开发", "架构", "工程", "ai", "work", "dev", "code",
            "tech",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "阅读", "书", "读书", "学习", "知识", "写作", "文章", "笔记", "book", "read", "write",
            "study",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M2 4h6a4 4 0 0 1 4 4v12a3 3 0 0 0-3-3H2z"/><path d="M22 4h-6a4 4 0 0 0-4 4v12a3 3 0 0 1 3-3h7z"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "生活",
            "日常",
            "散步",
            "随手记",
            "心情",
            "情绪",
            "日记",
            "自然",
            "观察",
            "life",
            "daily",
            "mood",
            "nature",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M11 20A7 7 0 0 1 9.8 6.1C15.5 5 17 4.5 19 2c1 2 2 4.2 2 8 0 5.5-4.8 10-10 10z"/><path d="M2 21c0-3 1.85-5.36 5.08-6C9.5 14.52 12 13 13 12"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "运动", "跑步", "健身", "健康", "睡眠", "sport", "run", "health", "fitness",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="22 12 18 12 15 21 9 3 6 12 2 12"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "旅行", "旅游", "城市", "风景", "摄影", "咖啡", "美食", "travel", "coffee", "food",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M21 10c0 7-9 13-9 13s-9-6-9-13a9 9 0 0 1 18 0z"/><circle cx="12" cy="10" r="3"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "音乐",
            "电影",
            "播客",
            "艺术",
            "书影音",
            "music",
            "film",
            "podcast",
            "art",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "计划", "待办", "目标", "复盘", "回顾", "清单", "todo", "plan", "goal",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="4"/></svg>"#
    } else if contains_any(
        &t,
        &[
            "人际", "沟通", "朋友", "家人", "团队", "聊天", "people", "chat", "family",
        ],
    ) {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>"#
    } else {
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="9" x2="20" y2="9"/><line x1="4" y1="15" x2="20" y2="15"/><line x1="10" y1="3" x2="8" y2="21"/><line x1="16" y1="3" x2="14" y2="21"/></svg>"#
    };
    icon(svg, 11.5, tint).into_element()
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}
