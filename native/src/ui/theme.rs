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
/// Under the user's own words in a spine's conversation.
pub const OWN: AdaptiveColor = AdaptiveColor::rgb(0xececf0, 0x1d1d22);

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

/// Apply calibrated Liquid Glass to the traveling B2 bottom tab droplet lens.
pub fn glass_droplet<E: Styled>(el: E) -> E {
    let el = el.border_curve(BorderCurve::Circular);
    if os() == Os::Ios {
        el.glass_effect(GlassEffect::Regular.interactive())
            .backdrop_blur(px(22.0))
            .backdrop_saturate(1.85)
    } else if is_macos_liquid_glass() {
        el.glass_effect(GlassEffect::Regular.interactive())
            .glass_tint_color(Some(glass_pill_tint()))
            .backdrop_blur(px(22.0))
            .backdrop_saturate(1.75)
    } else if os() == Os::MacOs {
        el.bg(glass_tint())
            .backdrop_blur(px(22.0))
            .backdrop_saturate(1.75)
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else if os() == Os::Android {
        el.glass_effect(GlassEffect::Regular.interactive())
            .bg(glass_tint())
            .backdrop_blur(px(22.0))
            .backdrop_saturate(1.75)
            .border_1()
            .border_color(glass_edge())
            .shadow_sm()
    } else {
        el.bg(ACCENT_SOFT).border_1().border_color(RULE)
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
    }
}
