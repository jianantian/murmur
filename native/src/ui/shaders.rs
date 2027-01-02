//! Native WGSL GPU shaders for Murmur (Obsidian & Silver × Editorial Vermilion × Liquid Glass).
//! Compiled once via `nsh_core::shader::Shader::compile` and executed natively on Metal / Vulkan / GL.
use super::motion;
use nsh_core::prelude::*;
use nsh_core::shader::{Shader, UniformValue};
use std::sync::OnceLock;

/// Volumetric Liquid Glass voice glow anchored to the bottom inner edge of the unified voice stage.
///
/// Uniforms:
/// - `level`: smoothed microphone RMS amplitude in `0.0..=1.0`
/// - `mode`: `0.0` = listening/recording, `1.0` = processing horizontal sweep, `2.0` = slide-up cancel
/// - `dark`: `1.0` = dark appearance (Obsidian), `0.0` = light appearance (Gallery)
pub const VOICE_GLOW_WGSL: &str = r#"
struct Uniforms {
    level: f32,
    mode: f32,
    dark: f32,
}

fn shade(uv: vec2f) -> vec4f {
    let h = max(nsh.size.y, 1.0);
    let from_bottom_pt = (1.0 - uv.y) * h;
    let t = nsh.time;
    let lvl = clamp(uniforms.level, 0.0, 1.0);
    let is_dark = uniforms.dark > 0.5;

    // Palette calibrated separately for Obsidian Dark vs Gallery Light so animations stay vivid
    // on bright crystal glass without washing out to grey/white.
    let vermilion = select(vec3f(0.82, 0.22, 0.16), vec3f(0.98, 0.38, 0.29), is_dark);
    let amber = select(vec3f(0.90, 0.48, 0.18), vec3f(1.00, 0.64, 0.30), is_dark);
    let jade = select(vec3f(0.24, 0.56, 0.41), vec3f(0.42, 0.80, 0.58), is_dark);
    let jade_bright = select(vec3f(0.36, 0.70, 0.52), vec3f(0.66, 0.94, 0.76), is_dark);
    let pearl = select(vec3f(1.0, 0.92, 0.88), vec3f(1.0, 0.97, 0.95), is_dark);

    // Mode 1: Finalizing / Polishing — vivid Celadon Jade liquid comet sweeping along bottom rim.
    if (uniforms.mode > 0.5 && uniforms.mode < 1.5) {
        let sweep_x = 0.5 + 0.42 * sin(t * 3.1);
        let dx = (uv.x - sweep_x) * 2.5;
        let band = exp(-(dx * dx));
        let trail_x = 0.5 + 0.42 * sin(t * 3.1 - 0.55);
        let tdx = (uv.x - trail_x) * 2.2;
        let trail = exp(-(tdx * tdx)) * 0.55;
        let wave = clamp(band + trail, 0.0, 1.0);

        let reach = 24.0 + 34.0 * band;
        let v_fall = exp(-pow(from_bottom_pt / reach, 1.38));
        let filament = exp(-from_bottom_pt / 2.2) * (0.42 + 0.58 * wave);

        let col = mix(jade, jade_bright, clamp(band * 0.75 + filament * 0.35, 0.0, 1.0));
        let base_a = select(0.62, 0.78, is_dark);
        let alpha = clamp((v_fall * (0.34 + 0.66 * wave) + filament * 0.78) * base_a, 0.0, 0.90);
        return vec4f(col, alpha);
    }

    // Mode 2: Slide-up cancel state — high-contrast pulsing Vermilion alert rim.
    if (uniforms.mode >= 1.5) {
        let cx = (uv.x - 0.5) * 1.9;
        let center_mask = exp(-(cx * cx) * 0.50);
        let v_fall = exp(-pow(from_bottom_pt / 34.0, 1.42));
        let filament = exp(-from_bottom_pt / 2.2);
        let pulse = 0.84 + 0.16 * sin(t * 5.2);

        let col = mix(vermilion, amber, filament * 0.25);
        let base_a = select(0.62, 0.76, is_dark);
        let alpha = clamp((v_fall * center_mask + filament * 0.76) * base_a * pulse, 0.0, 0.88);
        return vec4f(col, alpha);
    }

    // Mode 0: Listening / Recording — vivid organic Vermilion <-> Amber <-> Celadon Jade aurora
    // with a crisp 2.2pt luminous bottom acoustic filament responding smoothly to voice loudness.
    let drift_a = sin(uv.x * 4.8 + t * 2.7) * 0.5 + 0.5;
    let drift_b = sin(uv.x * 8.6 - t * 2.05 + 1.4) * 0.5 + 0.5;
    let wave = drift_a * 0.60 + drift_b * 0.40;

    let center_shift = 0.5 + 0.14 * sin(t * 1.65);
    let dx = (uv.x - center_shift) * 1.65;
    let arch = exp(-(dx * dx));

    // Glow height stays anchored in points from the bottom so multi-line transcripts remain crisp.
    let reach = 28.0 + lvl * 54.0 + wave * (10.0 + lvl * 20.0);
    let v_fall = exp(-pow(from_bottom_pt / max(reach, 1.0), 1.42));
    let filament = exp(-from_bottom_pt / 2.2) * (0.48 + lvl * 0.52) * (0.50 + 0.50 * arch);

    // Editorial Vermilion core warming into amber on voice peaks, melting into Celadon Jade flanks.
    let flank = clamp(abs(uv.x - center_shift) * 1.55, 0.0, 1.0);
    let core_col = mix(vermilion, amber, clamp(lvl * 0.50 + wave * 0.22, 0.0, 0.65));
    let body_col = mix(core_col, jade, flank * 0.62);
    let col = mix(body_col, pearl, clamp(filament * select(0.28, 0.55, is_dark) + arch * lvl * 0.14, 0.0, 0.65));

    let energy = 0.56 + lvl * 0.44;
    let base_a = select(0.58, 0.74, is_dark);
    let alpha = clamp((v_fall * (0.40 + 0.60 * arch) * energy + filament * 0.78) * base_a, 0.0, 0.90);
    return vec4f(col, alpha);
}
"#;

static VOICE_GLOW: OnceLock<Option<Shader>> = OnceLock::new();

/// Returns the compiled `VoiceGlow` WGSL shader (cached once per process).
pub fn voice_glow() -> Option<Shader> {
    VOICE_GLOW
        .get_or_init(|| Shader::compile(VOICE_GLOW_WGSL).ok())
        .clone()
}

/// Calibrated `Mono Border Beam` WGSL shader: a razor-thin 1.4pt liquid-silver specular highlight
/// orbiting the exact rounded-rectangle perimeter with a soft 14pt inward frosted glass bleed.
///
/// Uniforms:
/// - `radius`: corner radius of the host container in points
/// - `speed`: revolutions per second (e.g. `0.38` for active AI processing, `0.16` for proposals)
/// - `dark`: `1.0` = Obsidian dark, `0.0` = Gallery light
/// - `warm`: `1.0` = subtle vermilion-silver warmth (proposals), `0.0` = pure mono silver
pub const MONO_BORDER_BEAM_WGSL: &str = r#"
struct Uniforms {
    radius: f32,
    speed: f32,
    dark: f32,
    warm: f32,
}

fn sd_round_rect(p: vec2f, half_size: vec2f, r: f32) -> f32 {
    let q = abs(p) - (half_size - vec2f(r));
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(2.0));
    let half_size = size * 0.5;
    let p = (uv - 0.5) * size;
    let r = clamp(uniforms.radius, 0.0, min(half_size.x, half_size.y));

    let d = sd_round_rect(p, half_size, r);
    // Clip cleanly to the inside of the rounded rectangle.
    if (d > 0.0) {
        return vec4f(0.0);
    }
    let inset = -d;

    // Perimeter angle normalized to 0..1, orbiting clockwise with `nsh.time`.
    let angle = atan2(p.y, p.x);
    let norm = fract(angle / 6.2831853 + 1.0);
    let head = fract(norm - nsh.time * uniforms.speed);

    // Primary comet-tail arc (~30% of perimeter) + faint opposing balance reflection.
    let primary = smoothstep(0.32, 0.0, head);
    let tail = pow(primary, 2.2) * smoothstep(0.0, 0.018, head);
    let opposite = pow(smoothstep(0.22, 0.0, fract(head + 0.5)), 2.5) * 0.22;
    let arc = clamp(tail + opposite, 0.0, 1.0);

    // Crisp 1.4pt rim stroke + soft 14pt inward glass reflection.
    let stroke = exp(-pow(inset / 1.45, 1.8));
    let bleed = exp(-pow(inset / 14.0, 1.4)) * 0.24;

    let is_dark = uniforms.dark > 0.5;
    let is_warm = uniforms.warm > 0.5;

    let mono_rim = select(vec3f(0.22, 0.24, 0.30), vec3f(0.94, 0.96, 1.0), is_dark);
    let mono_bleed = select(vec3f(0.45, 0.48, 0.56), vec3f(0.72, 0.76, 0.86), is_dark);
    let vermilion = select(vec3f(0.85, 0.27, 0.21), vec3f(0.94, 0.36, 0.29), is_dark);

    let rim_col = select(mono_rim, mix(mono_rim, vermilion, 0.58), is_warm);
    let bleed_col = select(mono_bleed, mix(mono_bleed, vermilion, 0.45), is_warm);
    let col = mix(bleed_col, rim_col, clamp(stroke * 1.15, 0.0, 1.0));

    let base_a = select(0.55, 0.78, is_dark);
    let alpha = clamp((stroke * (0.14 + 0.86 * arc) + bleed * arc) * base_a, 0.0, 0.88);
    return vec4f(col, alpha);
}
"#;

static MONO_BORDER_BEAM: OnceLock<Option<Shader>> = OnceLock::new();

/// Returns the compiled `MonoBorderBeam` WGSL shader (cached once per process).
pub fn mono_border_beam() -> Option<Shader> {
    MONO_BORDER_BEAM
        .get_or_init(|| Shader::compile(MONO_BORDER_BEAM_WGSL).ok())
        .clone()
}

/// Non-interactive overlay drawing a `Mono Border Beam` along the parent container's rounded edges
/// only while `active()` is true (zero GPU cost when idle).
pub fn border_beam_overlay(
    radius: f32,
    speed: f32,
    active: impl Fn() -> bool + Copy + 'static,
    warm: bool,
) -> impl IntoElement {
    when(active, move || {
        if let Some(program) = mono_border_beam() {
            shader()
                .source(program)
                .uniform("radius", UniformValue::Number(radius))
                .uniform("speed", UniformValue::Number(speed))
                .uniform("dark", move || {
                    UniformValue::Number(if dark() { 1.0 } else { 0.0 })
                })
                .uniform("warm", UniformValue::Number(if warm { 1.0 } else { 0.0 }))
                .paused(move || !motion::live_motion_allowed())
                .pointer_events(PointerEvents::None)
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .into_element()
        } else {
            view().into_element()
        }
    })
}

/// Sculptural `Murmur Jade Aura` WGSL shader: warm, waxy, subsurface-scattered celadon jade
/// (`#658970`) with creamy milky translucency, delicate mineral cloud veining, and orbiting
/// jade-silk filaments catching soft pearlescent rim glaze.
///
/// Uniforms:
/// - `energy`: `0.0..=1.0` controls breathing cadence & translucency depth (calm `0.35` in empty
///   state, driven by 21-day activity ratio in Review)
/// - `dark`: `1.0` = Obsidian dark, `0.0` = Gallery light
pub const MONO_VOICE_RING_WGSL: &str = r#"
struct Uniforms {
    energy: f32,
    dark: f32,
}

fn rot2(p: vec2f, a: f32) -> vec2f {
    let c = cos(a);
    let s = sin(a);
    return vec2f(p.x * c - p.y * s, p.x * s + p.y * c);
}

// Translucent celadon-jade silk ribbon with waxy body thickness + soft pearlescent rim glaze.
fn jade_ribbon(
    p: vec2f,
    t: f32,
    e: f32,
    base_r: f32,
    freq_a: f32,
    freq_b: f32,
    speed: f32,
    phase: f32,
    px_scale: f32,
) -> vec2f {
    let q = rot2(p, t * speed * 0.42 + phase);
    let r = length(q);
    let theta = atan2(q.y, q.x);

    // Gentle organic radial undulation like carved nephrite silk in calm slow motion.
    let amp = 0.042 + 0.032 * e;
    let wave = sin(theta * freq_a + t * speed * 0.95 + phase) * amp
             + cos(theta * freq_b - t * speed * 0.72 + phase * 1.7) * (amp * 0.60);
    let target_r = base_r + wave;
    let d_pt = abs(r - target_r) * px_scale;

    // Quiet, waxy translucent jade ribbon: soft core + gentle subsurface bleed.
    let core_d = d_pt / 2.2;
    let core = exp(-(core_d * core_d));
    let sss = exp(-pow(max(d_pt / 9.0, 0.0001), 1.45)) * 0.34;

    // Restrained moonlight glaze gliding along the curved rim.
    let glaze_base = clamp(0.5 + 0.5 * cos(theta - t * speed * 0.95 - phase), 0.0001, 1.0);
    let counter_base = clamp(0.5 + 0.5 * cos(theta * 2.0 + t * speed * 0.55 + phase), 0.0001, 1.0);
    let glaze = pow(glaze_base, 2.2);
    let counter = pow(counter_base, 1.8) * 0.25;
    let sheen = clamp(0.26 + 0.74 * glaze + counter, 0.0, 1.0);

    return vec2f(clamp(core * (0.46 + 0.54 * sheen) + sss * (0.35 + 0.65 * sheen), 0.0, 1.0), sheen);
}

fn shade(uv: vec2f) -> vec4f {
    let min_dim = max(min(nsh.size.x, nsh.size.y), 2.0);
    let px_scale = min_dim * 0.5;
    let p = (uv - 0.5) * (nsh.size / px_scale);

    let t = nsh.time;
    let e = clamp(uniforms.energy, 0.0, 1.0);
    let is_dark = uniforms.dark > 0.5;

    // Quiet, restrained Nephrite / Celadon Jade palette:
    // - Dark mode: deep moonlight celadon (kept as approved).
    // - Light mode: clean porcelain celadon on gallery white (crisp mineral jade + pure white glaze, zero muddy grey).
    let jade_shadow = select(vec3f(0.20, 0.39, 0.30), vec3f(0.11, 0.18, 0.14), is_dark);
    let jade_body = select(vec3f(0.36, 0.57, 0.45), vec3f(0.25, 0.38, 0.30), is_dark);
    let jade_milk = select(vec3f(0.72, 0.85, 0.77), vec3f(0.45, 0.58, 0.50), is_dark);
    let jade_glaze = select(vec3f(0.96, 0.99, 0.97), vec3f(0.68, 0.77, 0.71), is_dark);
    let mist_silver = select(vec3f(0.50, 0.64, 0.56), vec3f(0.54, 0.60, 0.57), is_dark);

    let r = length(p);
    let theta = atan2(p.y, p.x);

    // 1. Subsurface-scattered celadon jade heart (low-glare inner depth + quiet cloud veining).
    let breath = 1.0 + 0.045 * sin(t * 0.85);
    let warped = p + vec2f(
        sin(p.y * 3.4 + t * 0.55) * 0.075,
        cos(p.x * 3.2 - t * 0.48) * 0.075,
    );
    let cloud_a = sin(warped.x * 4.2 + t * 0.62) * cos(warped.y * 4.0 - t * 0.52);
    let cloud_b = sin((warped.x * 2.6 - warped.y * 3.0) - t * 0.68) * 0.5 + 0.5;
    let vein = clamp(0.50 + 0.26 * cloud_a + 0.22 * cloud_b, 0.0, 1.0);

    let stone_r = 0.42 * breath;
    let stone_mask = 1.0 - smoothstep(stone_r * 0.62, stone_r * 1.12, r);
    let sss_d = r / (0.48 * breath);
    let sss_glow = exp(-(sss_d * sss_d)) * 0.22;
    // Tighter, crisper cabochon specular in light mode so it reads as glossy jade rather than washing out.
    let top_d = length(p - vec2f(-0.14, -0.15)) / select(0.13, 0.22, is_dark);
    let top_glaze = exp(-(top_d * top_d)) * select(0.55, 0.36, is_dark);
    let bot_d = length(p - vec2f(0.14, 0.16)) / 0.26;
    let bottom_bounce = exp(-(bot_d * bot_d)) * 0.22;
    // Subtle deeper celadon edge depth around the stone perimeter in light mode (real jade thickness).
    let rim_depth = smoothstep(stone_r * 0.35, stone_r * 0.92, r) * stone_mask;

    let jade_grad = select(
        mix(mix(jade_milk, jade_body, 0.58 + 0.32 * vein), jade_shadow, rim_depth * 0.48),
        mix(jade_shadow, mix(jade_body, jade_milk, vein), clamp(stone_mask * 1.1, 0.0, 1.0)),
        is_dark,
    );
    let stone_col = mix(
        jade_grad,
        jade_glaze,
        clamp(top_glaze + bottom_bounce * select(0.28, 0.45, is_dark), 0.0, select(0.58, 0.62, is_dark)),
    );
    let stone_a = clamp(
        stone_mask * select(0.62, 0.42, is_dark) + sss_glow * select(0.22, 0.52, is_dark),
        0.0,
        select(0.72, 0.54, is_dark),
    );

    // 2. Three intertwined quiet celadon-jade silk ribbons orbiting the jade core.
    let r1 = jade_ribbon(p, t, e, 0.57, 2.0, 3.0, 0.58, 0.0, px_scale);
    let r2 = jade_ribbon(p, t, e, 0.54, 3.0, 2.0, -0.48, 2.09, px_scale);
    let r3 = jade_ribbon(p, t, e, 0.61, 2.0, 4.0, 0.36, 4.18, px_scale);

    let cradle_bias = 0.72 + 0.28 * (0.5 + 0.5 * cos(theta - 2.35));

    // In light mode, ribbons carry crisp celadon-jade depth at their peaks rather than fading into white.
    let col1 = select(
        mix(jade_body, jade_shadow, r1.y * 0.55),
        mix(jade_body, jade_glaze, r1.y * 0.80),
        is_dark,
    );
    let col2 = select(
        mix(jade_milk, jade_body, 0.55 + 0.45 * r2.y),
        mix(jade_milk, jade_glaze, r2.y * 0.65),
        is_dark,
    );
    let col3 = select(
        mix(jade_milk, mist_silver, r3.y * 0.70),
        mix(mist_silver, jade_milk, 0.60 * r3.y),
        is_dark,
    );

    let a1 = r1.x * cradle_bias * select(0.64, 0.58, is_dark);
    let a2 = r2.x * select(0.50, 0.48, is_dark);
    let a3 = r3.x * select(0.28, 0.28, is_dark);

    // 3. Whisper-thin expanding celadon ripple.
    let rip_phase = fract(t * (0.16 + 0.05 * e));
    let rip_r = 0.34 + rip_phase * 0.58;
    let rip_d = abs(r - rip_r) * px_scale;
    let rip_inv = 1.0 - rip_phase;
    let rip_fade = smoothstep(0.0, 0.22, rip_phase) * (rip_inv * rip_inv);
    let rip_n = rip_d / 2.2;
    let rip_a = exp(-(rip_n * rip_n)) * rip_fade * select(0.22, 0.16, is_dark);

    let total_w = stone_a + a1 + a2 + a3 + rip_a;
    if (total_w <= 0.001) {
        return vec4f(0.0);
    }
    let rip_col = select(jade_body, jade_glaze, is_dark);
    let lit = (stone_col * stone_a + col1 * a1 + col2 * a2 + col3 * a3 + rip_col * rip_a)
              / max(total_w, 1e-4);
    let edge_mask = 1.0 - smoothstep(0.84, 0.99, r);
    let final_a = clamp(
        (1.0 - (1.0 - stone_a) * (1.0 - a1) * (1.0 - a2) * (1.0 - a3 * 0.7) * (1.0 - rip_a)) * edge_mask,
        0.0,
        select(0.74, 0.68, is_dark),
    );

    return vec4f(lit, final_a);
}
"#;

static MONO_VOICE_RING: OnceLock<Option<Shader>> = OnceLock::new();

/// Returns the compiled `MonoVoiceRing` WGSL shader (cached once per process).
pub fn mono_voice_ring_shader() -> Option<Shader> {
    MONO_VOICE_RING
        .get_or_init(|| Shader::compile(MONO_VOICE_RING_WGSL).ok())
        .clone()
}

/// Sculptural `Murmur Aura` totem rendered via native WGSL shader, with a crafted celadon-jade
/// vector totem shown until the GPU shader reports its first frame (or if the GPU refuses it).
pub fn mono_voice_ring(size_pt: f32, energy: impl Fn() -> f32 + 'static) -> impl IntoElement {
    let ready = signal(false);
    let failed = signal(false);
    let fallback = move || {
        let dark_mode = dark();
        let markup = if dark_mode {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 120" fill="none"><defs><radialGradient id="jg" cx="44%" cy="40%" r="54%"><stop offset="0%" stop-color="#afc5b6" stop-opacity="0.72"/><stop offset="48%" stop-color="#4e785f" stop-opacity="0.62"/><stop offset="100%" stop-color="#1c2e24" stop-opacity="0"/></radialGradient><radialGradient id="jc" cx="38%" cy="34%" r="58%"><stop offset="0%" stop-color="#c6d9cc" stop-opacity="0.88"/><stop offset="45%" stop-color="#5d846c" stop-opacity="0.78"/><stop offset="100%" stop-color="#22372c" stop-opacity="0.58"/></radialGradient></defs><circle cx="60" cy="60" r="46" fill="url(#jg)"/><ellipse cx="60" cy="60" rx="44" ry="31" transform="rotate(-24 60 60)" stroke="#8cb09a" stroke-opacity="0.46" stroke-width="1.6"/><ellipse cx="60" cy="60" rx="41" ry="34" transform="rotate(32 60 60)" stroke="#b3cbbd" stroke-opacity="0.34" stroke-width="1.3"/><ellipse cx="60" cy="60" rx="47" ry="28" transform="rotate(8 60 60)" stroke="#658970" stroke-opacity="0.24" stroke-width="1.1"/><circle cx="60" cy="60" r="21" fill="url(#jc)"/><ellipse cx="53" cy="52" rx="6.5" ry="4.5" transform="rotate(-28 53 52)" fill="#e7f2ea" fill-opacity="0.48"/></svg>"##
        } else {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 120" fill="none"><defs><radialGradient id="jg" cx="44%" cy="40%" r="54%"><stop offset="0%" stop-color="#b8d9c4" stop-opacity="0.65"/><stop offset="52%" stop-color="#5c9173" stop-opacity="0.36"/><stop offset="100%" stop-color="#33634c" stop-opacity="0"/></radialGradient><radialGradient id="jc" cx="38%" cy="34%" r="58%"><stop offset="0%" stop-color="#f5fcf7" stop-opacity="0.92"/><stop offset="48%" stop-color="#6ca182" stop-opacity="0.82"/><stop offset="100%" stop-color="#33634c" stop-opacity="0.72"/></radialGradient></defs><circle cx="60" cy="60" r="46" fill="url(#jg)"/><ellipse cx="60" cy="60" rx="44" ry="31" transform="rotate(-24 60 60)" stroke="#4f8266" stroke-opacity="0.52" stroke-width="1.6"/><ellipse cx="60" cy="60" rx="41" ry="34" transform="rotate(32 60 60)" stroke="#72a386" stroke-opacity="0.40" stroke-width="1.3"/><ellipse cx="60" cy="60" rx="47" ry="28" transform="rotate(8 60 60)" stroke="#3c6e54" stroke-opacity="0.28" stroke-width="1.1"/><circle cx="60" cy="60" r="21" fill="url(#jc)"/><ellipse cx="53" cy="52" rx="6.5" ry="4.5" transform="rotate(-28 53 52)" fill="#ffffff" fill-opacity="0.68"/></svg>"##
        };
        svg(nsh_core::element::ImageSrc::svg_markup(markup))
            .size_full()
            .into_element()
    };
    let has_shader = mono_voice_ring_shader().is_some();
    let energy = std::rc::Rc::new(energy);
    view()
        .relative()
        .w(px(size_pt))
        .min_w(px(size_pt))
        .h(px(size_pt))
        .min_h(px(size_pt))
        .flex_shrink_0()
        .child(when(move || !ready.get() || failed.get(), fallback))
        .child(when(
            move || has_shader && !failed.get(),
            move || {
                let Some(program) = mono_voice_ring_shader() else {
                    return view().into_element();
                };
                let energy = energy.clone();
                shader()
                    .source(program)
                    .uniform("energy", move || UniformValue::Number(energy()))
                    .uniform("dark", move || {
                        UniformValue::Number(if dark() { 1.0 } else { 0.0 })
                    })
                    .paused(move || !motion::live_motion_allowed())
                    .on_ready(move || ready.set(true))
                    .on_error(move |_: &nsh_core::element::ShaderErrorEvent| failed.set(true))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .into_element()
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_glow_wgsl_compiles_cleanly() {
        let shader = Shader::compile(VOICE_GLOW_WGSL).expect("VOICE_GLOW_WGSL must validate");
        assert!(shader.animated());
        assert_eq!(shader.uniforms().len(), 3);
    }

    #[test]
    fn mono_border_beam_wgsl_compiles_cleanly() {
        let shader =
            Shader::compile(MONO_BORDER_BEAM_WGSL).expect("MONO_BORDER_BEAM_WGSL must validate");
        assert!(shader.animated());
        assert_eq!(shader.uniforms().len(), 4);
    }

    #[test]
    fn mono_voice_ring_wgsl_compiles_cleanly() {
        let shader =
            Shader::compile(MONO_VOICE_RING_WGSL).expect("MONO_VOICE_RING_WGSL must validate");
        assert!(shader.animated());
        assert_eq!(shader.uniforms().len(), 2);
    }
}
