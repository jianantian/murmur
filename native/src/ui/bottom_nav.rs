//! B2 Frameless Liquid Glass bottom navigation bar & top-left account popover for Murmur mobile.
//!
//! Design & physics (modeled after iOS 26 Liquid Glass Tab Bar / `GlassTabBar`):
//! - **Static (at rest — zero visual interference)**:
//!   - Keeps the frameless B2 pure-icon rail (no outer capsule, no text labels) on clean `PAPER`
//!     above `safe_area().bottom` (clear of Home Indicator & App Switcher).
//!   - Active tab shows only a whisper-quiet flat resting bead (`nav_rest_bead()`, zero border,
//!     zero refraction distortion), keeping the reading canvas and capture capsule as heroes.
//! - **Press / Hold on a tab (magnification)**:
//!   - On `TouchPhase::Start`, the flat resting bead fades out while a plump clear Liquid Glass
//!     magnifying water-drop lens (`GlassEffect::Clear` on iOS 26+) lifts around the finger, and
//!     the hovered tab icon springs up to `1.24×` scale.
//! - **Horizontal drag (dragged water-drop deformation)**:
//!   - 120fps `next_frame()` physics (`TabBarPhysics`) tracks horizontal velocity & acceleration
//!     to dynamically stretch `ScaleX` (up to `1.30×`), slim `ScaleY` (down to `0.86×`), and trail
//!     the droplet center slightly behind motion via surface-tension drift, with soft `tanh`
//!     rubber-band resistance at both ends and live per-slot magnification + selection haptics.
//!   - On release, the droplet springs to the target tab with release momentum, gathers elastically
//!     back into a bead after a brief hang, and lowers cleanly to the quiet resting state (0% CPU).
use super::{account, icons, motion, theme::*};
use crate::{
    account::Command,
    store::{Capture, Page, Section},
};
use murmur_core::Loading;
use nsh_base::button;
use nsh_core::prelude::*;
use nsh_core::{TouchEvent, TouchPhase, TransformKind};
use std::f32::consts::TAU;
use std::time::Instant;

const RAIL_WIDTH: f32 = 300.0;
const SLOT_WIDTH: f32 = RAIL_WIDTH / 3.0;
const RAIL_HEIGHT: f32 = 44.0;

const REST_BEAD_WIDTH: f32 = 64.0;
const REST_BEAD_HEIGHT: f32 = 34.0;
const LENS_WIDTH: f32 = 78.0;
const LENS_HEIGHT: f32 = 42.0;

const SLOT_CENTERS: [f32; 3] = [SLOT_WIDTH * 0.5, SLOT_WIDTH * 1.5, SLOT_WIDTH * 2.5];

const HANG_MIN_SEC: f32 = 0.22;
const ARRIVE_NEAR_PX: f32 = 8.0;
const LENS_COVERS_THRESHOLD: f32 = 0.25;
const DRAG_THRESHOLD_PX: f32 = 10.0;
const MAGNIFY_RADIUS_PX: f32 = 64.0;
const ICON_MAGNIFIED_SCALE: f32 = 1.32;

#[derive(Clone, Copy)]
struct Period {
    response: f32,
    damping: f32,
}

const SETTLE_SPRING: Period = Period {
    response: 0.36,
    damping: 0.84,
};
const FOLLOW_SPRING: Period = Period {
    response: 0.16,
    damping: 0.86,
};
const RISE_SPRING: Period = Period {
    response: 0.22,
    damping: 0.92,
};
const FADE_SPRING: Period = Period {
    response: 0.32,
    damping: 1.0,
};
const FLEX_SPRING: Period = Period {
    response: 0.34,
    damping: 0.58,
};

#[derive(Clone, Copy)]
struct SpringState {
    x: f32,
    v: f32,
}

impl SpringState {
    const fn new(x: f32) -> Self {
        Self { x, v: 0.0 }
    }

    /// Steps a damped harmonic spring with sub-stepping for unconditional stability at 60–120Hz.
    fn step(&mut self, target: f32, period: Period, dt: f32, unit: f32) -> bool {
        let omega = TAU / period.response.max(0.05);
        let zeta = period.damping.max(0.1);
        let sub_steps = ((dt / 0.004).ceil() as u32).clamp(1, 8);
        let h = dt / sub_steps as f32;
        for _ in 0..sub_steps {
            let a = -2.0 * zeta * omega * self.v - omega * omega * (self.x - target);
            self.v += a * h;
            self.x += self.v * h;
        }
        if (self.x - target).abs() * unit < 0.04 && self.v.abs() * unit < 0.5 {
            self.x = target;
            self.v = 0.0;
            false
        } else {
            true
        }
    }
}

fn section_index(section: Section) -> usize {
    match section {
        Section::Spines => 1,
        Section::Review => 2,
        Section::Timeline | Section::Afterthoughts => 0,
    }
}

fn index_section(idx: usize) -> Section {
    match idx {
        1 => Section::Spines,
        2 => Section::Review,
        _ => Section::Timeline,
    }
}

fn slot_at_x(local_x: f32) -> usize {
    if local_x < SLOT_WIDTH {
        0
    } else if local_x < SLOT_WIDTH * 2.0 {
        1
    } else {
        2
    }
}

/// Smooth hyperbolic rubber-band clamp past `[low, high]`.
fn soft_clamp(x: f32, low: f32, high: f32, tail: f32) -> f32 {
    let edge = x.clamp(low, high);
    if (x - edge).abs() < 1e-4 || tail <= 0.0 {
        edge
    } else {
        edge + tail * ((x - edge) / tail).tanh()
    }
}

/// Velocity- and acceleration-reactive liquid droplet deformation (inspired by `createFlex`).
struct DropletFlex {
    sx: SpringState,
    sy: SpringState,
    drift: SpringState,
    prev_x: Option<f32>,
    smooth_speed: f32,
    smooth_accel: f32,
    target_sx: f32,
    target_sy: f32,
    target_drift: f32,
}

impl DropletFlex {
    fn new() -> Self {
        Self {
            sx: SpringState::new(1.0),
            sy: SpringState::new(1.0),
            drift: SpringState::new(0.0),
            prev_x: None,
            smooth_speed: 0.0,
            smooth_accel: 0.0,
            target_sx: 1.0,
            target_sy: 1.0,
            target_drift: 0.0,
        }
    }

    fn reset(&mut self) {
        self.sx = SpringState::new(1.0);
        self.sy = SpringState::new(1.0);
        self.drift = SpringState::new(0.0);
        self.prev_x = None;
        self.smooth_speed = 0.0;
        self.smooth_accel = 0.0;
        self.target_sx = 1.0;
        self.target_sy = 1.0;
        self.target_drift = 0.0;
    }

    fn step(&mut self, dt: f32, center_x: f32) -> bool {
        if dt > 0.0005 {
            if let Some(prev) = self.prev_x {
                let inst_speed = (center_x - prev) / dt;
                let prev_abs = self.smooth_speed.abs();
                self.smooth_speed += 0.32 * (inst_speed - self.smooth_speed);
                let inst_accel = (self.smooth_speed.abs() - prev_abs) / dt;
                self.smooth_accel += 0.28 * (inst_accel - self.smooth_accel);
            }
            self.prev_x = Some(center_x);
        }

        // Combine sustained horizontal velocity (water drop pulled by finger) and acceleration
        // burst (snappy launch & elastic gather-back on deceleration).
        let speed_ratio = (self.smooth_speed.abs() / 680.0).min(1.0);
        let accel_push = (self.smooth_accel / 4200.0).clamp(-0.35, 0.45);
        let stretch = (speed_ratio * 0.24 + accel_push * 0.16).clamp(-0.08, 0.30);

        self.target_sx = (1.0 + stretch).clamp(0.92, 1.30);
        self.target_sy = (1.0 - stretch * 0.52).clamp(0.85, 1.08);
        let dir = if self.smooth_speed < -8.0 {
            -1.0
        } else if self.smooth_speed > 8.0 {
            1.0
        } else {
            0.0
        };
        // Subtle trailing offset opposite travel direction for liquid surface-tension drag.
        self.target_drift = -dir * (speed_ratio * 5.5 + (self.target_sx - 1.0).max(0.0) * 14.0);

        let a = self.sx.step(self.target_sx, FLEX_SPRING, dt, LENS_WIDTH);
        let b = self.sy.step(self.target_sy, FLEX_SPRING, dt, LENS_HEIGHT);
        let c = self.drift.step(self.target_drift, FLEX_SPRING, dt, 1.0);
        a || b
            || c
            || (self.sx.x - 1.0).abs() > 0.002
            || (self.sy.x - 1.0).abs() > 0.002
            || self.drift.x.abs() > 0.08
    }
}

#[derive(Clone, Copy, Debug)]
struct NavFrame {
    rest_x: f32,
    rest_opacity: f32,
    lens_x: f32,
    lens_sx: f32,
    lens_sy: f32,
    lens_opacity: f32,
    icon_scales: [f32; 3],
    moving: bool,
}

struct HoldState {
    start_x: f32,
    over: usize,
    dragged: bool,
}

struct TabBarPhysics {
    selected: usize,
    x: SpringState,
    goal_x: f32,
    travel_spring: Period,
    lift: SpringState,
    clear: SpringState,
    raised: bool,
    raised_for: f32,
    lowering: bool,
    arriving: bool,
    flex: DropletFlex,
    bending: bool,
    hold: Option<HoldState>,
}

impl TabBarPhysics {
    fn new(selected: usize) -> Self {
        let cx = SLOT_CENTERS[selected.min(2)];
        Self {
            selected: selected.min(2),
            x: SpringState::new(cx),
            goal_x: cx,
            travel_spring: SETTLE_SPRING,
            lift: SpringState::new(0.0),
            clear: SpringState::new(0.0),
            raised: false,
            raised_for: 0.0,
            lowering: false,
            arriving: false,
            flex: DropletFlex::new(),
            bending: false,
            hold: None,
        }
    }

    fn snap_rest(&mut self, idx: usize) {
        let idx = idx.min(2);
        self.selected = idx;
        let cx = SLOT_CENTERS[idx];
        self.x = SpringState::new(cx);
        self.goal_x = cx;
        self.lift = SpringState::new(0.0);
        self.clear = SpringState::new(0.0);
        self.raised = false;
        self.lowering = false;
        self.arriving = false;
        self.bending = false;
        self.hold = None;
        self.flex.reset();
    }

    /// Finger touches down on the rail: lifts the water-drop lens immediately & targets touched tab.
    fn press(&mut self, local_x: f32) -> usize {
        let idx = slot_at_x(local_x);
        self.arriving = false;
        self.lowering = false;
        self.raised = true;
        self.raised_for = 0.0;
        self.goal_x = SLOT_CENTERS[idx];
        self.travel_spring = FOLLOW_SPRING;
        self.hold = Some(HoldState {
            start_x: local_x,
            over: idx,
            dragged: false,
        });
        idx
    }

    /// Finger moves horizontally: switches to live 1:1 follow + edge rubber-band and returns
    /// `(over_slot, slot_changed, is_dragging)`.
    fn move_to(&mut self, local_x: f32) -> Option<(usize, bool, bool)> {
        let hold = self.hold.as_mut()?;
        let dx = local_x - hold.start_x;
        if !hold.dragged && dx.abs() >= DRAG_THRESHOLD_PX {
            hold.dragged = true;
        }
        let next_over = slot_at_x(local_x);
        let changed = next_over != hold.over;
        hold.over = next_over;
        if hold.dragged {
            let clamped = soft_clamp(local_x, SLOT_CENTERS[0], SLOT_CENTERS[2], 18.0);
            self.goal_x = clamped;
            self.travel_spring = FOLLOW_SPRING;
        } else {
            self.goal_x = SLOT_CENTERS[next_over];
        }
        Some((next_over, changed, hold.dragged))
    }

    /// Finger lifts (or cancelled): projects velocity slightly, lands on the chosen tab,
    /// keeps the lens lifted until near target + minimum hang time, then lowers calmly.
    fn release(&mut self, choose: bool) -> (usize, bool) {
        let Some(hold) = self.hold.take() else {
            return (self.selected, false);
        };
        let target_idx = if choose {
            if hold.dragged {
                let projected = self.x.x + self.x.v * 0.055;
                slot_at_x(projected)
            } else {
                hold.over
            }
        } else {
            self.selected
        };
        self.selected = target_idx;
        self.goal_x = SLOT_CENTERS[target_idx];
        self.travel_spring = SETTLE_SPRING;
        self.arriving = (self.x.x - self.goal_x).abs() >= ARRIVE_NEAR_PX;
        self.lowering = !self.arriving;
        (target_idx, hold.dragged)
    }

    /// External section change (e.g. button tap or keyboard shortcut): briefly lifts lens and
    /// glides with liquid stretch to the new tab, then lowers back to quiet rest.
    fn select_external(&mut self, idx: usize) {
        let idx = idx.min(2);
        if self.hold.is_some() || idx == self.selected {
            return;
        }
        self.selected = idx;
        self.goal_x = SLOT_CENTERS[idx];
        self.travel_spring = SETTLE_SPRING;
        self.raised = true;
        self.raised_for = 0.0;
        self.arriving = (self.x.x - self.goal_x).abs() >= ARRIVE_NEAR_PX;
        self.lowering = !self.arriving;
    }

    fn step(&mut self, dt: f32) -> NavFrame {
        let dt = dt.clamp(0.001, 0.033);
        let moving_x = self.x.step(self.goal_x, self.travel_spring, dt, 1.0);

        if self.arriving && (self.x.x - self.goal_x).abs() < ARRIVE_NEAR_PX {
            self.arriving = false;
            self.lowering = true;
        }
        if self.raised {
            self.raised_for += dt;
            if self.lowering && self.raised_for >= HANG_MIN_SEC {
                self.raised = false;
                self.lowering = false;
            }
        }

        let target_lift = if self.raised { 1.0 } else { 0.0 };
        let moving_lift = self.lift.step(target_lift, RISE_SPRING, dt, 24.0);
        let clear_period = if self.raised {
            RISE_SPRING
        } else {
            FADE_SPRING
        };
        let moving_clear = self.clear.step(target_lift, clear_period, dt, 4.0);

        if self.raised || moving_lift || moving_clear || self.bending {
            self.bending = self.flex.step(dt, self.x.x);
        } else {
            self.flex.reset();
        }

        let up = self.clear.x.clamp(0.0, 1.0);
        let lift = self.lift.x.clamp(0.0, 1.15);

        // Morph continuously from resting bead footprint (64×34pt ≈ 0.82×0.81 of 78×42pt lens)
        // up to plump magnified water drop (1.10×1.08 at hold), multiplied by velocity flex!
        let base_sx = 0.82 + 0.28 * lift;
        let base_sy = 0.81 + 0.27 * lift;
        let lens_sx = (base_sx * self.flex.sx.x).clamp(0.76, 1.40);
        let lens_sy = (base_sy * self.flex.sy.x).clamp(0.74, 1.18);
        let center_with_drift = self.x.x + self.flex.drift.x * lift.min(1.0);

        // Continuous optical magnifying-lens bell curve: whichever icon lies under the lifted
        // water drop magnifies razor-sharp up to `ICON_MAGNIFIED_SCALE` (1.32×), relaxing smoothly
        // as the water drop glides away (zero blur, 120fps position-locked).
        let lift_amt = lift.min(1.0);
        let mut icon_scales = [0.94_f32; 3];
        for (i, &slot_cx) in SLOT_CENTERS.iter().enumerate() {
            let rest_scale = if i == self.selected { 1.04 } else { 0.94 };
            let dist = (center_with_drift - slot_cx).abs();
            let coverage = (1.0 - dist / MAGNIFY_RADIUS_PX).clamp(0.0, 1.0);
            let bell = coverage * coverage * (3.0 - 2.0 * coverage);
            icon_scales[i] = rest_scale + (ICON_MAGNIFIED_SCALE - rest_scale) * bell * lift_amt;
        }

        let moving = moving_x
            || moving_lift
            || moving_clear
            || self.bending
            || self.arriving
            || self.lowering
            || self.hold.is_some();

        NavFrame {
            rest_x: self.x.x - REST_BEAD_WIDTH * 0.5,
            rest_opacity: (1.0 - up).clamp(0.0, 1.0),
            lens_x: center_with_drift - LENS_WIDTH * 0.5,
            lens_sx,
            lens_sy,
            lens_opacity: (up / LENS_COVERS_THRESHOLD).clamp(0.0, 1.0),
            icon_scales,
            moving,
        }
    }
}

fn tab_button(
    id: &'static str,
    name_key: &'static str,
    icon_scale: &AnimatedValue,
    badge: impl Fn() -> bool + Copy + 'static,
    icon: impl IntoElement,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(id)
        .accessibility_label(crate::i18n::a11y(name_key))
        .on_press(on_press)
        .w(px(SLOT_WIDTH))
        .h(px(RAIL_HEIGHT))
        .rounded_full()
        .items_center()
        .justify_center()
        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
        .child(
            view()
                .relative()
                .items_center()
                .justify_center()
                .bind_scale(icon_scale)
                .child(icon)
                .child(when(badge, || {
                    view()
                        .absolute()
                        .top(px(-2.0))
                        .right(px(-5.0))
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(ERROR)
                })),
        )
}

/// Always-visible B2 frameless pure-icon bar with iOS 26 Liquid Glass hold magnification
/// and velocity-reactive water-drop drag physics.
pub(super) fn bar(state: Capture) -> impl IntoElement {
    let initial_idx = section_index(state.nav.section.get_untracked());
    let initial_cx = SLOT_CENTERS[initial_idx];

    let rest_x = animated_value(initial_cx - REST_BEAD_WIDTH * 0.5);
    let rest_opacity = animated_value(1.0_f32);
    let lens_x = animated_value(initial_cx - LENS_WIDTH * 0.5);
    let lens_sx = animated_value(0.82_f32);
    let lens_sy = animated_value(0.81_f32);
    let lens_opacity = animated_value(0.0_f32);
    let icon_scale_0 = animated_value(if initial_idx == 0 { 1.04_f32 } else { 0.94_f32 });
    let icon_scale_1 = animated_value(if initial_idx == 1 { 1.04_f32 } else { 0.94_f32 });
    let icon_scale_2 = animated_value(if initial_idx == 2 { 1.04_f32 } else { 0.94_f32 });

    let physics = stored(TabBarPhysics::new(initial_idx));
    let running = stored(false);
    let hovered = signal::<Option<Section>>(None);
    let suppress_tap = stored(false);
    let host_owner = nsh_core::element::Owner::current();

    struct RunGuard(Stored<bool>);
    impl Drop for RunGuard {
        fn drop(&mut self) {
            self.0.replace(false);
        }
    }

    let apply_frame = move |f: NavFrame| {
        rest_x.set(f.rest_x);
        rest_opacity.set(f.rest_opacity);
        lens_x.set(f.lens_x);
        lens_sx.set(f.lens_sx);
        lens_sy.set(f.lens_sy);
        lens_opacity.set(f.lens_opacity);
        if reduce_motion() {
            icon_scale_0.set(1.0);
            icon_scale_1.set(1.0);
            icon_scale_2.set(1.0);
        } else {
            icon_scale_0.set(f.icon_scales[0]);
            icon_scale_1.set(f.icon_scales[1]);
            icon_scale_2.set(f.icon_scales[2]);
        }
    };

    let wake_loop = move || {
        if running.get() {
            return;
        }
        running.replace(true);
        host_owner.run(move || {
            spawn(async move {
                let _guard = RunGuard(running);
                let mut last = Instant::now();
                loop {
                    let _ = nsh_core::element::next_frame().await;
                    let now = Instant::now();
                    let dt = now.saturating_duration_since(last).as_secs_f32();
                    last = now;
                    let frame = physics.with(|p| p.step(dt));
                    apply_frame(frame);
                    if !frame.moving {
                        break;
                    }
                }
            });
        });
    };

    // Sync external section changes (tap, keyboard, or route navigation) into the physics engine.
    effect(move || {
        let idx = section_index(state.nav.section.get());
        if reduce_motion() {
            let frame = physics.with(|p| {
                p.snap_rest(idx);
                p.step(0.016)
            });
            apply_frame(frame);
            return;
        }
        let started = physics.with(|p| {
            let before = p.selected;
            p.select_external(idx);
            p.selected != before
        });
        if started {
            wake_loop();
        }
    });

    let has_proposal = move || {
        state
            .spines
            .view
            .get()
            .as_ref()
            .as_ref()
            .is_some_and(|v| !v.proposals.is_empty())
    };

    let rail_local_x = |page_x: f32| -> f32 {
        let rail_left = (window().width.0 - RAIL_WIDTH) * 0.5;
        page_x - rail_left
    };

    view()
        .w_full()
        .bg(PAPER)
        .pt(px(2.0))
        .items_center()
        .pb(move || {
            if safe_area().bottom.0 > 0.0 {
                px(4.0)
            } else {
                px(8.0)
            }
        })
        .child(
            view()
                .relative()
                .w(px(RAIL_WIDTH))
                .h(px(RAIL_HEIGHT))
                .flex_row()
                .items_center()
                .pan_activation(
                    nsh_core::PanActivation::default()
                        .active_offset_x(px(DRAG_THRESHOLD_PX))
                        .fail_offset_y(px(12.0)),
                )
                .on_touch(move |e: &TouchEvent| match e.phase {
                    TouchPhase::Start => {
                        suppress_tap.replace(false);
                        if let Some(p) = e.points.first() {
                            let lx = rail_local_x(p.page.x.0);
                            if reduce_motion() {
                                hovered.set(Some(index_section(slot_at_x(lx))));
                            } else {
                                let over = physics.with(|ph| ph.press(lx));
                                hovered.set(Some(index_section(over)));
                                wake_loop();
                            }
                        }
                    }
                    TouchPhase::Move => {
                        if let Some(p) = e.points.first() {
                            let lx = rail_local_x(p.page.x.0);
                            if reduce_motion() {
                                hovered.set(Some(index_section(slot_at_x(lx))));
                            } else if let Some((over, changed, dragged)) =
                                physics.with(|ph| ph.move_to(lx))
                            {
                                if dragged {
                                    suppress_tap.replace(true);
                                }
                                if changed {
                                    hovered.set(Some(index_section(over)));
                                    haptic(Haptic::Selection);
                                }
                                wake_loop();
                            }
                        }
                    }
                    TouchPhase::End => {
                        hovered.set(None);
                        if reduce_motion() {
                            return;
                        }
                        let (chosen_idx, dragged) = physics.with(|ph| ph.release(true));
                        wake_loop();
                        if dragged {
                            let chosen = index_section(chosen_idx);
                            let prev = state.nav.section.get_untracked();
                            if chosen != prev {
                                state.select_section(chosen);
                                if state.nav.section.get_untracked() != prev {
                                    haptic(Haptic::Selection);
                                }
                            }
                        }
                    }
                    TouchPhase::Cancel => {
                        hovered.set(None);
                        suppress_tap.replace(false);
                        if !reduce_motion() {
                            physics.with(|ph| ph.release(false));
                            wake_loop();
                        }
                    }
                })
                // Layer 1: Whisper-quiet flat resting bead (visible ONLY at rest — zero glass distortion).
                .child(
                    view()
                        .pointer_events(PointerEvents::None)
                        .absolute()
                        .top(px((RAIL_HEIGHT - REST_BEAD_HEIGHT) * 0.5))
                        .left_0()
                        .w(px(REST_BEAD_WIDTH))
                        .h(px(REST_BEAD_HEIGHT))
                        .rounded_full()
                        .bg(nav_rest_bead())
                        .bind_translate_x(&rest_x)
                        .bind_opacity(&rest_opacity),
                )
                // Layer 2: Lifted crystal Liquid Glass water-drop body BEHIND the icons
                // (zero blur over icons — icons render razor-sharp on top while magnifying 1.32×!).
                .child(
                    glass_nav_lens(
                        view()
                            .pointer_events(PointerEvents::None)
                            .absolute()
                            .top(px((RAIL_HEIGHT - LENS_HEIGHT) * 0.5))
                            .left_0()
                            .w(px(LENS_WIDTH))
                            .h(px(LENS_HEIGHT))
                            .rounded_full(),
                    )
                    .bind_translate_x(&lens_x)
                    .bind_transform(TransformKind::ScaleX, &lens_sx)
                    .bind_transform(TransformKind::ScaleY, &lens_sy)
                    .bind_opacity(&lens_opacity),
                )
                // Layer 3: Razor-sharp bespoke 3D icons with 120fps continuous optical lens zoom.
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Timeline
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    let icon_active = move || active() || hovered.get() == Some(Section::Timeline);
                    tab_button(
                        crate::test_ids::NAV_TIMELINE,
                        "nav.timeline",
                        &icon_scale_0,
                        || false,
                        icons::nav_murmur_sized(22.0, icon_active),
                        move || {
                            if suppress_tap.replace(false) {
                                return;
                            }
                            if state.nav.section.get_untracked() != Section::Timeline {
                                haptic(Haptic::Selection);
                            }
                            state.select_section(Section::Timeline);
                        },
                    )
                })
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Spines
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    let icon_active = move || active() || hovered.get() == Some(Section::Spines);
                    tab_button(
                        crate::test_ids::NAV_SPINES,
                        "nav.spines",
                        &icon_scale_1,
                        has_proposal,
                        icons::nav_spines_sized(22.0, icon_active),
                        move || {
                            if suppress_tap.replace(false) {
                                return;
                            }
                            let prev = state.nav.section.get_untracked();
                            state.select_section(Section::Spines);
                            if state.nav.section.get_untracked() != prev {
                                haptic(Haptic::Selection);
                            }
                        },
                    )
                })
                .child({
                    let active = move || {
                        state.nav.section.get() == Section::Review
                            && state.nav.routes.with(|r| r.is_empty())
                    };
                    let icon_active = move || active() || hovered.get() == Some(Section::Review);
                    tab_button(
                        crate::test_ids::NAV_REVIEW,
                        "nav.review",
                        &icon_scale_2,
                        || false,
                        icons::nav_review_sized(22.0, icon_active),
                        move || {
                            if suppress_tap.replace(false) {
                                return;
                            }
                            let prev = state.nav.section.get_untracked();
                            state.select_section(Section::Review);
                            if state.nav.section.get_untracked() != prev {
                                haptic(Haptic::Selection);
                            }
                        },
                    )
                }),
        )
}

/// Top-left Liquid Glass account & secondary menu popover (hosts 余念, 设置, sync, and sign-in/out).
pub(super) fn account_popover(state: Capture) -> impl IntoElement {
    when(state.nav.user_menu_open, move || {
        let enter = nsh_core::prelude::motion().entering(motion::menu_swell());
        view()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .z_index(40)
            .child(
                view()
                    .on_press(move || state.nav.user_menu_open.set(false))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0(),
            )
            .child(
                view().absolute().top(px(60.0)).left(px(16.0)).child(
                    glass_panel(
                        view()
                            .w(px(228.0))
                            .p(px(6.0))
                            .rounded(px(22.0))
                            .gap(px(2.0)),
                    )
                    .bind_motion(&enter)
                    .child(
                        // Profile & quick orbital sync row
                        view()
                            .px(px(10.0))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(account::avatar(state, 32.0, 12.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(1.0))
                                            .child(
                                                text(move || {
                                                    account::name(state, "account.not_signed_in")
                                                })
                                                .text_size(px(14.0))
                                                .font_weight(FontWeight(500))
                                                .text_color(INK)
                                                .truncate(),
                                            )
                                            .child(
                                                text(move || account::status(state))
                                                    .text_size(px(11.5))
                                                    .text_color(MUTED)
                                                    .truncate(),
                                            ),
                                    ),
                            )
                            .child(when(state.signed_in, move || {
                                press_button(
                                    button()
                                        .test_id(crate::test_ids::USER_MENU_SYNC)
                                        .accessibility_label(crate::i18n::a11y("nav.sync_now"))
                                        .disabled(move || {
                                            state.busy.get()
                                                || state.snapshot.with(|s| s.loading.is_some())
                                        })
                                        .on_press(move || {
                                            state.nav.user_menu_open.set(false);
                                            state.sync(Loading::Refresh);
                                        })
                                        .w(px(36.0))
                                        .h(px(36.0))
                                        .rounded_full()
                                        .bg(hover_wash())
                                        .items_center()
                                        .justify_center()
                                        .disabled_style(|s| s.opacity(0.4))
                                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                                    0.92,
                                )
                                .child(icons::sync_orbital(INK))
                            })),
                    )
                    .child(view().mx(px(10.0)).my(px(2.0)).h(px(1.0)).bg(RULE))
                    .child(
                        super::menu_item(
                            "nav.afterthoughts",
                            crate::i18n::s("nav.afterthoughts"),
                            icons::afterthoughts(INK),
                            false,
                            || false,
                            move || {
                                state.nav.user_menu_open.set(false);
                                state.toast.set(None);
                                state.open(Page::Afterthoughts);
                            },
                        )
                        .test_id(crate::test_ids::NAV_AFTERTHOUGHTS),
                    )
                    .child(
                        super::menu_item(
                            "nav.settings",
                            crate::i18n::s("nav.settings"),
                            icons::settings_sized(16.0, INK),
                            false,
                            || false,
                            move || {
                                state.nav.user_menu_open.set(false);
                                state.nav.settings_open.set(true);
                            },
                        )
                        .test_id(crate::test_ids::USER_MENU_SETTINGS),
                    )
                    .child(view().mx(px(10.0)).my(px(2.0)).h(px(1.0)).bg(RULE))
                    .child(
                        when(state.signed_in, move || {
                            super::menu_item(
                                "nav.sign_out",
                                crate::i18n::s("nav.sign_out"),
                                icons::log_out_sized(16.0, ERROR),
                                true,
                                move || {
                                    state.busy.get()
                                        || state.editor.saving.get()
                                        || state.editor.has_draft()
                                },
                                move || {
                                    state.nav.user_menu_open.set(false);
                                    state.command(Command::Logout);
                                },
                            )
                            .test_id(crate::test_ids::USER_MENU_LOGOUT)
                        })
                        .otherwise(move || {
                            super::menu_item(
                                "nav.sign_in",
                                crate::i18n::s("nav.sign_in"),
                                icons::log_in_sized(16.0, INK),
                                false,
                                || false,
                                move || {
                                    state.nav.user_menu_open.set(false);
                                    state.nav.settings_open.set(true);
                                },
                            )
                            .test_id(crate::test_ids::USER_MENU_LOGIN)
                        }),
                    ),
                ),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resting_bar_has_zero_lens_interference() {
        let mut p = TabBarPhysics::new(0);
        let f = p.step(0.016);
        assert_eq!(f.lens_opacity, 0.0);
        assert_eq!(f.rest_opacity, 1.0);
        assert!(!f.moving);
    }

    #[test]
    fn holding_lifts_magnifying_lens_and_fast_drag_stretches_droplet() {
        let mut p = TabBarPhysics::new(0);
        assert_eq!(p.press(SLOT_CENTERS[0]), 0);
        let mut lifted = p.step(0.016);
        for _ in 0..10 {
            lifted = p.step(0.016);
        }
        assert!(lifted.lens_opacity > 0.9);
        assert!(lifted.rest_opacity < 0.2);
        // Pressed tab icon magnifies crisply (> 1.25×) while neighboring tabs stay calm
        assert!(lifted.icon_scales[0] > 1.25);
        assert!(lifted.icon_scales[1] < 1.0);

        // Drag briskly from slot 0 toward slot 2
        let mut max_sx = 1.0_f32;
        let mut min_sy = 1.0_f32;
        for step in 1..=8 {
            let x = SLOT_CENTERS[0] + (step as f32) * 24.0;
            p.move_to(x);
            let f = p.step(0.016);
            max_sx = max_sx.max(f.lens_sx);
            min_sy = min_sy.min(f.lens_sy);
        }
        assert!(
            max_sx > 1.12,
            "expected horizontal droplet stretch, got {max_sx}"
        );
        assert!(
            min_sy < 0.98,
            "expected vertical droplet slimming, got {min_sy}"
        );

        // Release and verify it settles on slot 2 and lowers back to quiet rest
        let (chosen, dragged) = p.release(true);
        assert!(dragged);
        assert_eq!(chosen, 2);
        let mut final_frame = p.step(0.016);
        for _ in 0..140 {
            final_frame = p.step(0.016);
        }
        assert!(!final_frame.moving);
        assert!(final_frame.lens_opacity < 0.02);
        assert!(final_frame.rest_opacity > 0.98);
    }

    #[test]
    fn soft_clamp_rubber_bands_past_edges() {
        let past_right = soft_clamp(
            SLOT_CENTERS[2] + 80.0,
            SLOT_CENTERS[0],
            SLOT_CENTERS[2],
            18.0,
        );
        assert!(past_right > SLOT_CENTERS[2]);
        assert!(past_right < SLOT_CENTERS[2] + 18.0);
    }
}
