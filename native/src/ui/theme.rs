//! Obsidian & Silver (黑曜冷银) semantic color tokens, Liquid Glass material helpers,
//! and spring/cubic-bezier motion helpers for Murmur.
use super::motion;
use nsh_core::platform::Os;
use nsh_core::{GlassEffect, prelude::*};

/// Breakpoint (in points) above which desktop platforms render the persistent split-view shell.
pub const DESKTOP_SPLIT_MIN_WIDTH: f32 = 760.0;

/// Custom hidden title bar height on macOS/desktop (aligned with native 48pt toolbar rhythm).
pub const DESKTOP_TITLEBAR_HEIGHT: f32 = 48.0;

pub fn is_desktop_wide() -> bool {
    os().is_desktop() && window().width >= px(DESKTOP_SPLIT_MIN_WIDTH)
}

/// Unified primary/secondary button height: 34pt compact macOS desktop, 44pt touch mobile.
pub fn control_height() -> Points {
    if is_desktop_wide() {
        px(34.0)
    } else {
        px(44.0)
    }
}

/// Unified content card corner radius (paired with `BorderCurve::Continuous`).
pub fn card_radius() -> Points {
    if is_desktop_wide() {
        px(16.0)
    } else {
        px(18.0)
    }
}

/// Unified floating menu / popover corner radius.
pub fn menu_radius() -> Points {
    if is_desktop_wide() {
        px(14.0)
    } else {
        px(18.0)
    }
}

pub fn is_macos_liquid_glass() -> bool {
    os() == Os::MacOs && os_version().0 >= 26
}

pub fn is_ios_liquid_glass() -> bool {
    os() == Os::Ios && os_version().0 >= 26
}

/// Editorial serif font family for date headers & AI-generated titles (Direction A).
pub fn editorial_serif() -> &'static str {
    if matches!(os(), Os::Ios | Os::MacOs) {
        "Songti SC"
    } else {
        "serif"
    }
}

// ============================================================================
// Surfaces & Ground (Plain Architectural Panels — Obsidian Dark & Gallery Light)
// ============================================================================
pub const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf5f5f8, 0x09090b);
pub const DRAWER: AdaptiveColor = AdaptiveColor::rgb(0xf6f6f8, 0x0e0e11);
pub const SURFACE: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x131316);

// ============================================================================
// Typography & Structure (Ultra-fine 1px architectural hairlines)
// ============================================================================
pub const INK: AdaptiveColor = AdaptiveColor::rgb(0x111113, 0xf5f5f7);
pub const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x626268, 0xa0a0a7);
pub const RULE: AdaptiveColor = AdaptiveColor::rgb(0xe4e4e8, 0x242429);

// ============================================================================
// Actions & Emphasis
// ============================================================================
pub const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x141416, 0xf5f5f7);
pub const ON_ACCENT: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x09090b);
pub const ACCENT_SOFT: AdaptiveColor = AdaptiveColor::rgb(0xf1f1f4, 0x1a1a1f);
pub const HOVER: AdaptiveColor = AdaptiveColor::rgb(0x27272b, 0xe0e0e5);
pub const RING: AdaptiveColor = AdaptiveColor::rgb(0x71717a, 0xa1a1aa);
/// Low-alpha hover wash for interactive rows and buttons.
pub fn hover_wash() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0000000c), rgba(0xffffff0f))
}
/// Slightly firmer press wash for pointer/keyboard active states.
pub fn active_wash() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x00000014), rgba(0xffffff18))
}
/// Subtle card hover surface tint on desktop.
pub const CARD_HOVER: AdaptiveColor = AdaptiveColor::rgb(0xfafafc, 0x18181c);

// ============================================================================
// Status, Editorial Vermilion & Specialized Surfaces
// ============================================================================
pub const ERROR: AdaptiveColor = AdaptiveColor::rgb(0xb82e20, 0xff8070);
pub const ON_ERROR: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x191111);
pub const ERROR_SOFT: AdaptiveColor = AdaptiveColor::rgb(0xfbeceb, 0x2c1b19);
/// Calibrated emerald green for the Send action orb (paired opposite the Vermilion mic orb).
pub const SEND: AdaptiveColor = AdaptiveColor::rgb(0x137642, 0x2ec26b);
pub const ON_SEND: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x07160d);
pub const SWITCH_THUMB: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0xf4f4f6);
/// Behind a quoted range of a source, and nothing else.
pub const QUOTE: AdaptiveColor = AdaptiveColor::rgb(0xe4e4e9, 0x2c2c32);
/// Behind matched search keywords in timeline cards (subtle editorial vermilion wash).
pub const SEARCH_HIT: AdaptiveColor = AdaptiveColor::rgb(0xf9dcd6, 0x45221e);
pub const SEARCH_HIT_INK: AdaptiveColor = AdaptiveColor::rgb(0xb82e1e, 0xff8a7a);
/// Calibrated 3-tier grayscale ink ladder for streaming voice capture (zero background fill,
/// clean pure typography without underline clutter):
/// 1. `VOICE_STREAM_INK` (`draft`): softest gray while actively revising.
/// 2. `VOICE_COMMITTED_INK` (`committed`): calmer mid-gray once a clause locks mid-speech.
/// 3. `INK` (`final`): full crisp editorial ink swept left-to-right when finalization completes.
pub const VOICE_STREAM_INK: AdaptiveColor = AdaptiveColor::rgb(0x969ba6, 0x6f7480);
pub const VOICE_COMMITTED_INK: AdaptiveColor = AdaptiveColor::rgb(0x6a6f7a, 0x9499a6);
/// Murmur Celadon Jade accent for streaming finalization & settled lock-in badges.
pub const VOICE_JADE: AdaptiveColor = AdaptiveColor::rgb(0x386951, 0x6ec494);
pub const VOICE_JADE_SOFT: AdaptiveColor = AdaptiveColor::rgb(0xe6f2eb, 0x162920);
/// Under the user's own words in a spine's conversation.
pub const OWN: AdaptiveColor = AdaptiveColor::rgb(0xececf0, 0x1d1d22);

fn ease_out_cubic(t: f32) -> f32 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

fn pack_rgba(r: f32, g: f32, b: f32, a: f32) -> Hsla {
    let hex = (((r.clamp(0.0, 1.0) * 255.0).round() as u32) << 24)
        | (((g.clamp(0.0, 1.0) * 255.0).round() as u32) << 16)
        | (((b.clamp(0.0, 1.0) * 255.0).round() as u32) << 8)
        | ((a.clamp(0.0, 1.0) * 255.0).round() as u32);
    rgba(hex).into()
}

fn blend_hsla(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let a = from.to_rgb();
    let b = to.to_rgb();
    pack_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

/// Smooth grayscale deepening from live `VOICE_STREAM_INK` into mid-gray `VOICE_COMMITTED_INK`
/// when a mid-speech VAD clause commits (`t`: 0.0 → 1.0).
pub fn voice_commit_ink(t: f32) -> AdaptiveColor {
    let c = t.clamp(0.0, 1.0);
    let eased = c * c * (3.0 - 2.0 * c);
    AdaptiveColor::new(
        blend_hsla(VOICE_STREAM_INK.light, VOICE_COMMITTED_INK.light, eased),
        blend_hsla(VOICE_STREAM_INK.dark, VOICE_COMMITTED_INK.dark, eased),
    )
}

/// Smooth grayscale lock-in sweep from `VOICE_COMMITTED_INK` into full crisp `INK` as the
/// left-to-right `final` replacement wave crosses each character (`t`: 0.0 → 1.0).
pub fn voice_final_ink(t: f32) -> AdaptiveColor {
    let c = t.clamp(0.0, 1.0);
    let eased = c * c * (3.0 - 2.0 * c);
    AdaptiveColor::new(
        blend_hsla(VOICE_COMMITTED_INK.light, INK.light, eased),
        blend_hsla(VOICE_COMMITTED_INK.dark, INK.dark, eased),
    )
}

/// Galac-style ink-bloom opacity curve for freshly revealed streaming characters (`t`: 0.0 → 1.0),
/// purely grayscale with zero background highlight.
pub fn voice_draft_bloom(t: f32) -> AdaptiveColor {
    let alpha = 0.08 + 0.92 * ease_out_cubic(t);
    let with_alpha = |c: Hsla| {
        let rgb = c.to_rgb();
        pack_rgba(rgb.r, rgb.g, rgb.b, alpha)
    };
    AdaptiveColor::new(
        with_alpha(VOICE_STREAM_INK.light),
        with_alpha(VOICE_STREAM_INK.dark),
    )
}

// ============================================================================
// Liquid Glass Translucent Tints
// ============================================================================
pub fn glass_tint() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffffba), rgba(0x222228a8))
}

/// Faint tint for macOS 26+ interactive Liquid Glass pills so specular rim & lensing stay crisp.
pub fn glass_pill_tint() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffff38), rgba(0xffffff10))
}

/// Calibrated translucent tint for macOS 26+ floating Liquid Glass panels (preserves real refraction).
pub fn glass_panel_tint() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffff66), rgba(0x1c1c2278))
}

/// Calibrated translucent tint for expanded Liquid Glass capture cards (iOS 26+ & macOS 26+):
/// keeps crystal edge refraction & specular rims alive while ensuring multi-line typing stays crisp.
pub fn glass_capture_tint() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffff4c), rgba(0x1a1a2066))
}

/// Soft translucent focus scrim behind the decoupled hold-to-speak reading stage.
pub fn voice_hold_scrim() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xf5f5f8b8), rgba(0x09090bc4))
}

/// Subtle optical specular inner ring on Vermilion voice shutter orbs.
pub fn shutter_inner_ring() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffff38), rgba(0xffffff2c))
}

/// Whisper-quiet flat resting bead under the active B2 bottom-nav icon (zero border, zero
/// refraction distortion at rest so the bottom bar stays visually recessive).
pub fn nav_rest_bead() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0000000e), rgba(0xffffff17))
}

/// Translucent fallback tint for the lifted B2 water-drop lens on pre-iOS 26 / non-Apple platforms.
pub fn droplet_lens_tint() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffffc8), rgba(0x2a2a32b8))
}

/// Border color for Liquid Glass pills: transparent on native macOS 26+ / iOS 26+ so the system
/// specular rim & lensing are never smothered by an opaque hairline.
pub fn glass_hairline() -> AdaptiveColor {
    if is_macos_liquid_glass() || is_ios_liquid_glass() {
        AdaptiveColor::TRANSPARENT
    } else {
        RULE
    }
}

/// Calibrated translucent tint for Android floating Liquid Glass panels (preserves RenderEffect blur).
pub fn glass_panel_android() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffffd8), rgba(0x1c1c22cc))
}

pub fn glass_strong() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xfffffff0), rgba(0x202024eb))
}

pub fn glass_edge() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x18181b17), rgba(0xffffff1c))
}

/// Plain architectural sidebar surface ("Glass on Controls, Plain Panels").
/// Keeps large structural panes calm, crisp, and zero-smudge in both Light and Dark modes.
pub fn sidebar_chrome(el: View) -> View {
    el.bg(DRAWER)
}

/// Apply calibrated Liquid Glass to a floating pill / circular control.
pub fn glass_pill<E: Styled>(el: E) -> E {
    let el = el.border_curve(BorderCurve::Circular);
    if os() == Os::Ios {
        el.glass_effect(GlassEffect::Regular.interactive())
            .backdrop_blur(px(24.0))
            .backdrop_saturate(1.75)
    } else if is_macos_liquid_glass() {
        // Keep interactive macOS 26+ pills free of heavy fills/borders that smother lensing.
        el.glass_effect(GlassEffect::Regular.interactive())
            .glass_tint_color(Some(glass_pill_tint()))
            .backdrop_blur(px(24.0))
            .backdrop_saturate(1.65)
    } else if os() == Os::MacOs {
        el.bg(glass_tint())
            .backdrop_blur(px(24.0))
            .backdrop_saturate(1.75)
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else if os() == Os::Android {
        el.glass_effect(GlassEffect::Regular.interactive())
            .bg(glass_tint())
            .backdrop_blur(px(24.0))
            .backdrop_saturate(1.75)
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else {
        el.bg(glass_strong())
            .border_1()
            .border_color(RULE)
            .shadow_sm()
    }
}

/// Apply Murmur's unified optical Liquid Glass material across the capture instrument family:
/// - `pill = true`: iOS idle capture capsule & B2 traveling droplet (`GlassEffect::Regular.interactive()`
///   on iOS 26+ so dark scrolling prose behind the light canvas melts softly with real edge refraction).
/// - `pill = false`: iOS expanded composer, voice stage & macOS desktop live composer.
pub fn glass_capture<E: Styled>(el: E, pill: bool) -> E {
    let el = el.border_curve(if pill {
        BorderCurve::Circular
    } else {
        BorderCurve::Continuous
    });
    if is_ios_liquid_glass() {
        if pill {
            el.glass_effect(GlassEffect::Regular.interactive())
                .backdrop_blur(px(26.0))
                .backdrop_saturate(1.8)
        } else {
            el.glass_effect(GlassEffect::Regular)
                .backdrop_blur(px(28.0))
                .backdrop_saturate(1.75)
        }
    } else if os() == Os::Ios {
        el.bg(glass_tint())
            .backdrop_blur(px(26.0))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(glass_edge())
            .shadow_md()
    } else if is_macos_liquid_glass() {
        if pill {
            el.glass_effect(GlassEffect::Regular.interactive())
                .glass_tint_color(Some(glass_pill_tint()))
                .backdrop_blur(px(24.0))
                .backdrop_saturate(1.65)
        } else {
            el.glass_effect(GlassEffect::Regular)
                .glass_tint_color(Some(glass_capture_tint()))
                .backdrop_blur(px(28.0))
                .backdrop_saturate(1.65)
                .shadow_sm()
        }
    } else if os() == Os::MacOs {
        el.bg(glass_tint())
            .backdrop_blur(px(26.0))
            .backdrop_saturate(1.75)
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else if os() == Os::Android {
        let el = if pill {
            el.glass_effect(GlassEffect::Regular.interactive())
        } else {
            el.glass_effect(GlassEffect::Regular)
        };
        el.bg(if pill {
            glass_tint()
        } else {
            glass_panel_android()
        })
        .backdrop_blur(px(26.0))
        .backdrop_saturate(1.75)
        .border_1()
        .border_color(glass_edge())
        .shadow_sm()
    } else {
        el.bg(glass_strong())
            .border_1()
            .border_color(RULE)
            .shadow_sm()
    }
}

/// Apply lifted crystal Liquid Glass water-drop body BEHIND the B2 bottom-nav icons:
/// visible ONLY while the user presses/holds or drags/glides between tabs (zero static noise!).
/// Deliberately omits `backdrop_blur` and renders behind the icons so the magnified icons stay
/// 100% razor-sharp (matching `onemorethink.dev/docs/tab-bar`'s `blurCenter: 0, frost: 0` lens).
pub fn glass_nav_lens<E: Styled>(el: E) -> E {
    let el = el.border_curve(BorderCurve::Circular);
    if is_ios_liquid_glass() {
        el.glass_effect(GlassEffect::Clear).shadow_md()
    } else if os() == Os::Ios {
        el.bg(droplet_lens_tint())
            .border_1()
            .border_color(glass_edge())
            .shadow_md()
    } else if is_macos_liquid_glass() {
        el.glass_effect(GlassEffect::Clear).shadow_sm()
    } else if os() == Os::Android {
        el.glass_effect(GlassEffect::Clear)
            .bg(droplet_lens_tint())
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else {
        el.bg(droplet_lens_tint())
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    }
}

/// Apply calibrated Liquid Glass to a floating panel, popover, or expanded composer.
pub fn glass_panel<E: Styled>(el: E) -> E {
    let el = el.border_curve(BorderCurve::Continuous);
    if is_ios_liquid_glass() {
        // Keep iOS 26+ floating glass bare so native refraction & specular rim stay crisp.
        el.glass_effect(GlassEffect::Regular)
            .backdrop_blur(px(28.0))
            .backdrop_saturate(1.75)
    } else if is_macos_liquid_glass() {
        el.glass_effect(GlassEffect::Regular)
            .glass_tint_color(Some(glass_panel_tint()))
            .backdrop_blur(px(28.0))
            .backdrop_saturate(1.5)
            .shadow_lg()
    } else if os() == Os::MacOs {
        el.bg(glass_strong())
            .backdrop_blur(px(28.0))
            .backdrop_saturate(1.5)
            .border_1()
            .border_color(glass_edge())
            .shadow_lg()
    } else if os() == Os::Android {
        el.glass_effect(GlassEffect::Regular)
            .bg(glass_panel_android())
            .backdrop_blur(px(28.0))
            .backdrop_saturate(1.5)
            .border_1()
            .border_color(glass_edge())
            .shadow_lg()
    } else {
        el.glass_effect(GlassEffect::Regular)
            .bg(glass_strong())
            .backdrop_blur(px(28.0))
            .backdrop_saturate(1.5)
            .border_1()
            .border_color(glass_edge())
            .shadow_lg()
    }
}

// ============================================================================
// Motion Re-exports (single source of truth in `ui::motion`)
// ============================================================================
pub fn duration() -> f32 {
    motion::fast()
}

pub fn settle() -> f32 {
    if reduce_motion() { 0.0 } else { 300.0 }
}

pub fn surface_enter() -> nsh_core::animation::MotionSpec {
    motion::surface_enter()
}

pub fn search_enter() -> nsh_core::animation::MotionSpec {
    motion::search_enter()
}

/// Layered tactile press feedback for `nsh_base::button()`: snappy spring scale-down
/// on transform only (never `transition_all`, so label/width changes never jank).
pub fn press_button(el: nsh_base::ButtonElement, press_scale: f32) -> nsh_base::ButtonElement {
    el.transition_transform()
        .duration(duration)
        .ease_spring(motion::snappy())
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.92).scale(press_scale)
            }
        })
}

/// Layered tactile press feedback for pressable `view()` cards.
pub fn press_view(el: View, press_scale: f32) -> View {
    el.transition_transform()
        .duration(duration)
        .ease_spring(motion::snappy())
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.92).scale(press_scale)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Hsla) -> f32 {
        fn linear(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        let rgb = color.to_rgb();
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    }

    #[test]
    fn opaque_text_pairs_meet_normal_text_contrast_in_both_themes() {
        let check = |fg: AdaptiveColor, bg: AdaptiveColor| {
            for (ink, paper) in [(fg.light, bg.light), (fg.dark, bg.dark)] {
                let (a, b) = (luminance(ink), luminance(paper));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 4.5, "{ink:?} on {paper:?}: {ratio}");
            }
        };
        for surface in [PAPER, DRAWER, SURFACE, ACCENT_SOFT, OWN] {
            check(INK, surface);
            check(MUTED, surface);
            check(ERROR, surface);
        }
        check(ERROR, ERROR_SOFT);
        check(ON_ERROR, ERROR);
        check(ON_SEND, SEND);
        check(ON_ACCENT, ACCENT);
        check(INK, QUOTE);
        check(SEARCH_HIT_INK, SEARCH_HIT);
        check(VOICE_JADE, VOICE_JADE_SOFT);
        check(VOICE_COMMITTED_INK, PAPER);
        check(VOICE_COMMITTED_INK, SURFACE);
        // Ephemeral streaming draft text intentionally uses softer cool-gray ink + wavy underline
        // so mid-gray committed clauses and 18:1 final `INK` read with clear 3-tier hierarchy.
        for surface in [PAPER, SURFACE] {
            for (ink, paper) in [
                (VOICE_STREAM_INK.light, surface.light),
                (VOICE_STREAM_INK.dark, surface.dark),
            ] {
                let (a, b) = (luminance(ink), luminance(paper));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 2.5, "{ink:?} on {paper:?}: {ratio}");
            }
        }
    }
}
