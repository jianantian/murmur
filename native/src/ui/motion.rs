//! Unified Apple Liquid Glass motion system for Murmur.
//!
//! Single physical language across the entire app:
//! - One deceleration curve (`APPLE_EASE`: cubic-bezier(0.22, 1.0, 0.36, 1.0)) — never linear,
//!   never harsh snaps, never rubbery overshoot.
//! - One critically-damped spring family (`snappy` for controls/popups/morphs, `gentle` for
//!   structural drawer & layout glides).
//! - Three clean timing tiers: `instant` (140ms), `fast` (200ms), `standard` (260ms).
//! - Every duration collapses to 0ms and every continuous loop pauses when `reduce_motion()` is
//!   on or the app leaves the foreground (`Lifecycle::Active`).
use nsh_core::animation::{Easing, Keyframe, KeyframeTiming, MotionChannel, MotionSpec};
use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;

/// Unified Apple Liquid Glass deceleration curve.
pub const APPLE_EASE: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);

/// Fast micro feedback (color wash, opacity tint, focus ring): 140ms.
pub fn instant() -> f32 {
    if reduce_motion() { 0.0 } else { 140.0 }
}

/// Control state & tactile press feedback: 200ms.
pub fn fast() -> f32 {
    if reduce_motion() { 0.0 } else { 200.0 }
}

/// Standard surface reveal, menu swell, search morph, and layout glide: 260ms.
pub fn standard() -> f32 {
    if reduce_motion() { 0.0 } else { 260.0 }
}

/// Whether continuous ambient/live motion (shaders, live voice glow) may run.
pub fn live_motion_allowed() -> bool {
    !reduce_motion() && nsh_core::element::lifecycle() == Lifecycle::Active
}

/// Liquid Glass surface-tension spring for interactive controls, traveling GlassLens tabs,
/// switches, and tactile press rebound (lightly underdamped ζ ≈ 0.63 — crisp, alive, never stiff).
pub fn snappy() -> Spring {
    Spring {
        stiffness: 430.0,
        damping: 26.0,
        mass: 1.0,
        velocity: None,
        frame_rate: None,
    }
}

/// Buoyant Liquid Glass bloom spring for floating modals, menus, popovers, and calendar sheet
/// (ζ ≈ 0.64 — soft optical swell from anchor).
pub fn buoyant() -> Spring {
    Spring {
        stiffness: 350.0,
        damping: 24.0,
        mass: 1.0,
        velocity: None,
        frame_rate: None,
    }
}

/// Reduced-motion fallback: instant opacity-only settle with zero displacement or scale.
fn reduced_spec() -> MotionSpec {
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 0.0;
    MotionSpec::new(timing).track(
        MotionChannel::Opacity,
        vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 1.0)],
    )
}

/// Buoyant Liquid Glass bloom for floating modals, calendar sheet, composer, and voice stage.
pub fn surface_enter() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 280.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 14.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.92), Keyframe::at(1.0, 1.0)],
        )
        .spring(buoyant())
}

/// Liquid Glass menu swell (inspired by liquidglass.onemorethink.dev/docs/menu):
/// compact glass droplet expands organically from its anchor with buoyant spring tension.
pub fn menu_swell() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 260.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, -8.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.84), Keyframe::at(1.0, 1.0)],
        )
        .spring(buoyant())
}

/// Smooth settle back into the 52pt mini capture capsule when the expanded composer folds away.
pub fn capsule_settle() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 260.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.25), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, -6.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.96), Keyframe::at(1.0, 1.0)],
        )
        .spring(snappy())
}

/// Liquid Glass search bar smooth entrance: uniform subtle scale + gentle right slide
/// (avoids non-uniform ScaleX which distorts text and iOS 26 UIGlassEffect corners).
pub fn search_enter() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 240.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.95), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateX,
            vec![Keyframe::at(0.0, 14.0), Keyframe::at(1.0, 0.0)],
        )
        .spring(snappy())
}

/// Soft settle for arriving streaming transcription region.
pub fn streaming_settle() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 200.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 6.0), Keyframe::at(1.0, 0.0)],
        )
}

/// Decision card / new surface arrival.
pub fn card_enter() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 260.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 8.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.98), Keyframe::at(1.0, 1.0)],
        )
        .spring(snappy())
}

/// Crisp Liquid Glass tab/section glide (paired with traveling GlassLens indicator).
pub fn section_enter() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 240.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 10.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.985), Keyframe::at(1.0, 1.0)],
        )
        .spring(snappy())
}

/// Staggered liquid reveal for curated hero/empty-state choreography (honors `reduce_motion()`).
pub fn stagger_enter(delay_ms: f32) -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 280.0;
    timing.delay_ms = delay_ms;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 12.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.96), Keyframe::at(1.0, 1.0)],
        )
        .spring(buoyant())
}

/// Restrained horizontal error shake for validation / save failures.
pub fn error_shake() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 260.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing).track(
        MotionChannel::TranslateX,
        vec![
            Keyframe::at(0.0, 0.0),
            Keyframe::at(0.2, -5.0),
            Keyframe::at(0.45, 5.0),
            Keyframe::at(0.7, -3.0),
            Keyframe::at(1.0, 0.0),
        ],
    )
}

/// Privacy Lock brand mark entrance (360ms buoyant rise + gentle bloom).
pub fn lock_mark_enter() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 360.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 1.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 16.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 0.86), Keyframe::at(1.0, 1.0)],
        )
        .spring(buoyant())
}

/// Calm sine-like breathing cycle directly on the existing `brand_mark` while verifying.
pub fn lock_verifying_breath() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 1150.0;
    timing.easing = Easing::EaseInOut;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Scale,
            vec![
                Keyframe::at(0.0, 1.0),
                Keyframe::at(0.5, 1.09),
                Keyframe::at(1.0, 1.0),
            ],
        )
        .track(
            MotionChannel::Opacity,
            vec![
                Keyframe::at(0.0, 1.0),
                Keyframe::at(0.5, 0.45),
                Keyframe::at(1.0, 1.0),
            ],
        )
}

/// Smoothly return the verifying brand mark back to rest (scale 1.0, opacity 1.0).
pub fn lock_rest_settle() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 200.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(MotionChannel::Scale, vec![Keyframe::at(1.0, 1.0)])
        .track(MotionChannel::Opacity, vec![Keyframe::at(1.0, 1.0)])
        .spring(snappy())
}

/// Crisp iOS-style 4-beat damped horizontal micro-shake when biometric unlock is cancelled/incomplete.
pub fn auth_shake() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 340.0;
    timing.easing = Easing::Bezier(0.36, 0.07, 0.19, 0.97);
    MotionSpec::new(timing).track(
        MotionChannel::TranslateX,
        vec![
            Keyframe::at(0.0, 0.0),
            Keyframe::at(0.18, -10.0),
            Keyframe::at(0.38, 9.0),
            Keyframe::at(0.58, -6.0),
            Keyframe::at(0.78, 3.5),
            Keyframe::at(1.0, 0.0),
        ],
    )
}

/// Privacy Lock hero lift-away on successful unlock.
pub fn lock_hero_exit() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 280.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, -22.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 0.92)],
        )
}

/// Privacy Lock bottom capsule soft descent on successful unlock.
pub fn lock_action_exit() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 240.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing)
        .track(
            MotionChannel::Opacity,
            vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 0.0)],
        )
        .track(
            MotionChannel::TranslateY,
            vec![Keyframe::at(0.0, 0.0), Keyframe::at(1.0, 18.0)],
        )
        .track(
            MotionChannel::Scale,
            vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 0.94)],
        )
}

/// Privacy Lock full-screen curtain fade on successful unlock.
pub fn lock_gate_exit() -> MotionSpec {
    if reduce_motion() {
        return reduced_spec();
    }
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = 300.0;
    timing.delay_ms = 35.0;
    timing.easing = APPLE_EASE;
    MotionSpec::new(timing).track(
        MotionChannel::Opacity,
        vec![Keyframe::at(0.0, 1.0), Keyframe::at(1.0, 0.0)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    #[component]
    fn MotionFixture() -> impl IntoElement {
        text(move || {
            let specs = [
                surface_enter(),
                menu_swell(),
                capsule_settle(),
                search_enter(),
                streaming_settle(),
                card_enter(),
                error_shake(),
                lock_mark_enter(),
                lock_verifying_breath(),
                lock_rest_settle(),
                auth_shake(),
                lock_hero_exit(),
                lock_action_exit(),
                lock_gate_exit(),
            ];
            let durations = [instant(), fast(), standard(), super::super::theme::settle()];
            if reduce_motion() {
                assert!(!live_motion_allowed());
                assert!(durations.iter().all(|d| *d == 0.));
                assert!(
                    specs
                        .iter()
                        .all(|s| s.timing.duration_ms == 0. && s.spring.is_none())
                );
                "reduced"
            } else {
                assert!(durations.iter().all(|d| *d > 0.));
                assert!(specs.iter().all(|s| s.timing.duration_ms > 0.));
                "normal"
            }
        })
    }

    #[test]
    fn motion_follows_system_changes_without_restart() -> Result<(), String> {
        let mut app = Headless::start(EngineConfig::new(Root::of::<MotionFixture>())).unwrap();
        app.wait_for("normal")?;
        app.set_environment("reduce", |env| env.reduce_motion = true)?;
        app.wait_for("reduced")?;
        app.set_environment("restore", |env| env.reduce_motion = false)?;
        app.wait_for("normal")
    }
}
