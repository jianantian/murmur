//! Unified Liquid Glass Voice Stage (Obsidian & Silver × Editorial Vermilion × Metal WGSL Shader).
//!
//! Architecture:
//! - ONE single continuous `26pt` Liquid Glass container for both hands-free and hold-to-speak
//!   voice capture — no stacked duplicate bars when live streaming transcription is active.
//! - Native WGSL `VoiceGlow` GPU shader (`shaders::voice_glow()`) draws volumetric liquid light
//!   anchored to the bottom inner edge (in points, so multi-line transcripts above stay crisp).
//! - Adaptive client-side streaming buffer:
//!   - Instant first-phrase reveal (0ms holdback) so voice feels immediately responsive.
//!   - Bleeding-edge stability holdback (holds the last 2 volatile `draft` chars for up to 220ms)
//!     to eliminate ASR revision jitter mid-sentence.
//!   - Steady rhythmic pacing (~85ms/phrase, gently accelerating if backlog grows) with per-phrase
//!     Blur-In materialization (`blur(5pt) + translateY(3pt) + opacity(0)` → crisp over 280ms).
//!   - Two-tier typography: live `draft` phrases render softer/lighter (`MUTED`, weight 400, 0.78);
//!     settled `committed` & final phrases darken smoothly into crisp `INK` (weight 500, 1.0).
//!   - Final non-streaming replacement (`Phase::Uploading`) performs a silky 320ms micro-blur
//!     focus-snap so punctuation/homophone corrections feel effortless.
use super::{icons, motion, shaders, theme::*};
use crate::voice::{Phase, Voice};
use nsh_base::button;
use nsh_core::element::{Style, StyleRefinement};
use nsh_core::prelude::*;
use nsh_core::shader::UniformValue;
use nsh_core::{Bounds, LayoutAnimation, LayoutCurve, LayoutTransition, Points};
use std::time::{Duration, Instant};

// A small dead band keeps the release action and haptic feedback stable
// when a finger jitters around the slide-to-cancel boundary.
pub(super) fn slide_cancels(rise: f32, cancelling: bool) -> bool {
    rise > if cancelling { 40.0 } else { 56.0 }
}

#[cfg(test)]
#[derive(Clone, PartialEq, Eq)]
struct StreamToken {
    idx: usize,
    text: String,
    settled: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct BufferedTranscript {
    committed: String,
    draft: String,
}

impl BufferedTranscript {
    fn is_empty(&self) -> bool {
        self.committed.is_empty() && self.draft.is_empty()
    }
}

/// Splits `committed` (settled) and `draft` (live) into natural micro-phrases with a tail window
/// of `max_chars` total characters so long monologues never overflow the screen.
#[cfg(test)]
fn tokenize_tiered(committed: &str, draft: &str, max_chars: usize) -> Vec<StreamToken> {
    let committed_chars: Vec<char> = committed.chars().collect();
    let draft_chars: Vec<char> = draft.chars().collect();
    let total = committed_chars.len() + draft_chars.len();
    let skip = total.saturating_sub(max_chars);

    let (vis_committed, vis_draft) = if skip == 0 {
        (committed.to_owned(), draft.to_owned())
    } else if skip < committed_chars.len() {
        let tail: String = committed_chars[skip..].iter().collect();
        (format!("…{tail}"), draft.to_owned())
    } else {
        let draft_skip = skip - committed_chars.len();
        let tail: String = draft_chars[draft_skip..].iter().collect();
        (String::new(), format!("…{tail}"))
    };

    let mut out = Vec::new();
    push_tokens(&vis_committed, true, &mut out);
    push_tokens(&vis_draft, false, &mut out);
    out
}

#[cfg(test)]
fn push_tokens(text: &str, settled: bool, out: &mut Vec<StreamToken>) {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let mut chunk = String::new();
        let ch = chars[i];
        if ch.is_ascii_alphanumeric() {
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '\'' | '-' | '.'))
            {
                chunk.push(chars[i]);
                i += 1;
            }
            if i < chars.len() && chars[i] == ' ' {
                chunk.push(chars[i]);
                i += 1;
            }
        } else {
            let mut count = 0;
            while i < chars.len() && count < 2 && !chars[i].is_ascii_alphanumeric() {
                let c = chars[i];
                chunk.push(c);
                i += 1;
                count += 1;
                if is_closing_punct(c) {
                    break;
                }
            }
        }
        while i < chars.len() && is_closing_punct(chars[i]) {
            chunk.push(chars[i]);
            i += 1;
        }
        if !chunk.is_empty() {
            let idx = out.len();
            out.push(StreamToken {
                idx,
                text: chunk,
                settled,
            });
        }
    }
}

#[cfg(test)]
fn is_closing_punct(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '！'
            | '？'
            | '、'
            | '；'
            | '：'
            | '）'
            | '》'
            | '」'
            | '”'
            | '’'
            | ','
            | '.'
            | '!'
            | '?'
            | ';'
            | ':'
            | ')'
            | ']'
            | '…'
    )
}

/// Computes how many characters of `draft` are safe to reveal right now:
/// - First reveal is immediate (0 holdback) for instant voice responsiveness.
/// - Subsequent reveals hold back the volatile last 2 chars of `draft` until either more
///   characters arrive behind them or `draft` has been stable for `220ms`.
fn stable_draft_target(draft: &str, first_reveal: bool, draft_stable_ms: u128) -> String {
    let chars: Vec<char> = draft.chars().collect();
    if first_reveal || chars.len() <= 2 || draft_stable_ms >= 220 {
        return draft.to_owned();
    }
    chars[..chars.len().saturating_sub(2)].iter().collect()
}

/// Advances `current` toward `target` by 1 rhythmic phrase step, returning `(next, remaining)`.
fn step_string(current: &str, target: &str, max_step: usize) -> (String, usize) {
    if current == target {
        return (target.to_owned(), 0);
    }
    let cur: Vec<char> = current.chars().collect();
    let tgt: Vec<char> = target.chars().collect();
    let common = cur
        .iter()
        .zip(tgt.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let remaining = tgt.len().saturating_sub(common);
    if remaining == 0 {
        return (target.to_owned(), 0);
    }
    let next_len = (common + max_step).min(tgt.len());
    (
        tgt[..next_len].iter().collect(),
        tgt.len().saturating_sub(next_len),
    )
}

/// Smoothed microphone RMS loudness (`0.0..=1.0`) for velvety 60fps GPU shader modulation.
fn use_smooth_level(v: Voice) -> Signal<f32> {
    let smooth = signal(0.0_f32);
    effect(move || {
        let active = matches!(v.phase.get(), Phase::Recording(_)) && motion::live_motion_allowed();
        if !active {
            smooth.set(0.0);
            return;
        }
        spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(32));
            let mut cur = 0.0_f32;
            loop {
                ticker.tick().await;
                if !matches!(v.phase.get_untracked(), Phase::Recording(_))
                    || !motion::live_motion_allowed()
                {
                    break;
                }
                let raw = v.level.get_untracked().clamp(0.0, 1.0);
                cur = if raw > cur {
                    cur * 0.35 + raw * 0.65
                } else {
                    cur * 0.78 + raw * 0.22
                };
                smooth.set(cur);
            }
        });
    });
    smooth
}

/// Adaptive paced streaming buffer + final non-streaming micro-blur settle state.
fn use_streaming_transcript(v: Voice) -> (Signal<BufferedTranscript>, Signal<bool>) {
    let displayed = signal(BufferedTranscript::default());
    let final_blur = signal(false);
    let active_gen = signal(0_u64);
    let last_draft_change = stored(Instant::now());
    let last_seen_draft = stored(String::new());

    effect(move || {
        let phase = v.phase.get();
        let target_committed = v.committed.get();
        let target_draft = v.draft.get();

        // Track when `draft` last changed so volatile tail characters settle before reveal.
        last_seen_draft.with(|prev| {
            if *prev != target_draft {
                *prev = target_draft.clone();
                last_draft_change.with(|t| *t = Instant::now());
            }
        });

        if !matches!(phase, Phase::Recording(_) | Phase::Uploading) {
            active_gen.update(|g| *g = g.wrapping_add(1));
            final_blur.set(false);
            displayed.set(BufferedTranscript::default());
            return;
        }

        // Final non-streaming lock-in (`Phase::Uploading`): snap all text to settled `INK`
        // and trigger a silky 320ms micro-blur focus-snap if the text changed or transitioned.
        if matches!(phase, Phase::Uploading) {
            active_gen.update(|g| *g = g.wrapping_add(1));
            let mut final_full = target_committed;
            final_full.push_str(&target_draft);
            let next = BufferedTranscript {
                committed: final_full,
                draft: String::new(),
            };
            let changed = displayed.with_untracked(|cur| *cur != next);
            displayed.set(next);
            if changed && !reduce_motion() {
                final_blur.set(true);
                let my_gen = active_gen.get_untracked();
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(24)).await;
                    if active_gen.get_untracked() == my_gen {
                        final_blur.set(false);
                    }
                });
            } else {
                final_blur.set(false);
            }
            return;
        }

        if reduce_motion() {
            active_gen.update(|g| *g = g.wrapping_add(1));
            displayed.set(BufferedTranscript {
                committed: target_committed,
                draft: target_draft,
            });
            return;
        }

        if target_committed.is_empty() && target_draft.is_empty() {
            return;
        }

        let my_gen = active_gen.get_untracked().wrapping_add(1);
        active_gen.set(my_gen);
        spawn(async move {
            loop {
                if active_gen.get_untracked() != my_gen
                    || !matches!(v.phase.get_untracked(), Phase::Recording(_))
                {
                    break;
                }
                let latest_committed = v.committed.get_untracked();
                let latest_draft = v.draft.get_untracked();
                let stable_ms = last_draft_change.with(|t| t.elapsed().as_millis());
                let is_first = displayed.with_untracked(|d| d.is_empty());
                let safe_draft = stable_draft_target(&latest_draft, is_first, stable_ms);

                let (next_state, remaining, wait_ms) = displayed.with_untracked(|cur| {
                    let committed_backlog = latest_committed
                        .chars()
                        .count()
                        .saturating_sub(cur.committed.chars().count());
                    let draft_backlog = safe_draft
                        .chars()
                        .count()
                        .saturating_sub(cur.draft.chars().count());
                    let total_backlog = committed_backlog + draft_backlog;

                    // Fast first reveal; afterwards pace rhythmically by backlog depth.
                    let (step, delay_ms) = if is_first {
                        (4, 36)
                    } else if total_backlog > 18 {
                        (3, 52)
                    } else if total_backlog > 8 {
                        (2, 66)
                    } else {
                        (2, 86)
                    };

                    let (next_committed, rem_c) =
                        step_string(&cur.committed, &latest_committed, step);
                    // Only advance draft once committed has caught up so text flows in strict order.
                    let (next_draft, rem_d) = if rem_c == 0 {
                        step_string(&cur.draft, &safe_draft, step)
                    } else {
                        (cur.draft.clone(), safe_draft.chars().count())
                    };
                    (
                        BufferedTranscript {
                            committed: next_committed,
                            draft: next_draft,
                        },
                        rem_c + rem_d,
                        delay_ms,
                    )
                });

                displayed.set(next_state);

                // If `draft` still has held-back tail chars waiting for 220ms stability, keep ticking.
                let waiting_for_tail = latest_draft != safe_draft;
                if remaining == 0 && !waiting_for_tail {
                    break;
                }
                let sleep_ms = if remaining == 0 && waiting_for_tail {
                    90
                } else {
                    wait_ms
                };
                tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            }
        });
    });

    (displayed, final_blur)
}

/// Shared voice-reactive liquid-level mic glyph + tabular `MM:SS` timer.
fn timer_badge(v: Voice, smooth_level: Signal<f32>, compact: bool) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(icons::mic_level(
            if compact { 18.0 } else { 20.0 },
            move || {
                if reduce_motion() {
                    0.35
                } else {
                    smooth_level.get()
                }
            },
        ))
        .child(
            text(move || match v.phase.get() {
                Phase::Recording(t) => format!("{:02}:{:02}", t / 60, t % 60),
                _ => "00:00".to_owned(),
            })
            .text_size(px(if compact { 15.0 } else { 18.0 }))
            .font_weight(FontWeight(600))
            .text_color(INK),
        )
}

/// Unified single-container Liquid Glass voice stage with bottom-edge native WGSL `VoiceGlow`.
fn unified_stage<F: IntoElement + 'static>(
    v: Voice,
    hold_mode: bool,
    footer: impl FnOnce(Signal<f32>) -> F,
) -> impl IntoElement {
    let smooth_level = use_smooth_level(v);
    let (displayed, final_blur) = use_streaming_transcript(v);

    let show_transcript = move || {
        v.streaming.get()
            && matches!(v.phase.get(), Phase::Recording(_) | Phase::Uploading)
            && displayed.with(|s| !s.is_empty())
    };

    let glow_mode = move || {
        if hold_mode && v.cancel.get() {
            2.0_f32
        } else if matches!(
            v.phase.get(),
            Phase::Uploading | Phase::Permission | Phase::Starting
        ) {
            1.0_f32
        } else {
            0.0_f32
        }
    };
    let glow_active = move || {
        matches!(
            v.phase.get(),
            Phase::Recording(_) | Phase::Uploading | Phase::Permission | Phase::Starting
        )
    };

    // Monotonic height high-water mark per recording session:
    // - Starts at a calm 2-line floor (48pt) once text appears so 1 -> 2 lines never jumps.
    // - Only ever grows upward (capped at 168pt with smooth scrolling for long recordings);
    //   never shrinks/bounces back down when ASR revises a phrase shorter.
    let peak_text_h = signal(48.0_f32);
    effect(move || {
        if !matches!(v.phase.get(), Phase::Recording(_) | Phase::Uploading) {
            peak_text_h.set(48.0);
        }
    });

    let finish_tap = move || {
        if hold_mode {
            return;
        }
        match v.phase.get_untracked() {
            Phase::Recording(_) => v.finish(true),
            Phase::Ready => v.begin(),
            Phase::Retry => v.retry(),
            _ => {}
        }
    };

    let content = view()
        .w_full()
        // Upper streaming transcript region inside the SAME glass container:
        // Uses a single native inline rich-text block (committed INK 500 + live draft MUTED 400)
        // for crisp CoreText CJK wrapping, zero per-token blur stutter, and smooth scrolling.
        .child(when(show_transcript, move || {
            let settle = nsh_core::prelude::motion().entering(motion::streaming_settle());
            view()
                .w_full()
                .bind_motion(&settle)
                .on_press(finish_tap)
                .child(
                    scroll()
                        .w_full()
                        .min_h(move || px(peak_text_h.get()))
                        .max_h(px(168.0))
                        .child(
                            view()
                                .w_full()
                                .px_4()
                                .pt_4()
                                .pb_3()
                                .on_layout(move |bounds: &Bounds<Points>| {
                                    let needed = bounds.size.height.0.min(168.0);
                                    if needed > peak_text_h.get_untracked() + 1.0 {
                                        if !reduce_motion() {
                                            let ease = LayoutTransition::new(
                                                LayoutCurve::EaseInEaseOut,
                                                motion::fast(),
                                            );
                                            animate_layout(LayoutAnimation {
                                                create: None,
                                                update: Some(ease),
                                                delete: None,
                                            });
                                        }
                                        peak_text_h.set(needed);
                                    }
                                })
                                .inline_style(move || {
                                    if final_blur.get() {
                                        Style::from(
                                            StyleRefinement::default()
                                                .opacity(0.72_f32)
                                                .blur(px(2.5)),
                                        )
                                    } else {
                                        Style::from(
                                            StyleRefinement::default()
                                                .opacity(1.0_f32)
                                                .filter_none(),
                                        )
                                    }
                                })
                                .transition_all()
                                .duration(super::theme::settle)
                                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                                .child(
                                    text("")
                                        .w_full()
                                        .text_size(px(15.5))
                                        .line_height(nsh_core::LineHeight::Multiple(1.55))
                                        .text_color(INK)
                                        .child(
                                            text(move || displayed.with(|s| s.committed.clone()))
                                                .font_weight(FontWeight(500))
                                                .text_color(INK),
                                        )
                                        .child(
                                            text(move || displayed.with(|s| s.draft.clone()))
                                                .font_weight(FontWeight(400))
                                                .text_color(MUTED),
                                        ),
                                ),
                        ),
                )
                .child(view().mx_4().h(px(1.0)).bg(RULE).opacity(0.45))
        }))
        // Compact 56pt bottom control row anchored over the liquid bottom glow
        .child(footer(smooth_level));

    let inner = if let Some(program) = shaders::voice_glow() {
        shader()
            .source(program)
            .uniform("level", move || {
                UniformValue::Number(if glow_active() {
                    if reduce_motion() {
                        0.32
                    } else {
                        smooth_level.get()
                    }
                } else {
                    0.0
                })
            })
            .uniform("mode", move || UniformValue::Number(glow_mode()))
            .uniform("dark", move || {
                UniformValue::Number(if dark() { 1.0 } else { 0.0 })
            })
            .paused(move || !motion::live_motion_allowed() || !glow_active())
            .w_full()
            .child(content)
            .into_element()
    } else {
        content.into_element()
    };

    let stage = glass_panel(view().w_full().rounded(px(26.0)).overflow_hidden()).child(inner);
    if hold_mode {
        // Liquid damping lift & slight contraction when sliding up into cancel threshold
        stage
            .translate_y(move || {
                if !reduce_motion() && v.cancel.get() {
                    px(-6.0)
                } else {
                    px(0.0)
                }
            })
            .scale(move || {
                if !reduce_motion() && v.cancel.get() {
                    0.985_f32
                } else {
                    1.0_f32
                }
            })
            .transition_transform()
            .duration(motion::fast)
            .ease_spring(motion::snappy())
            .into_element()
    } else {
        stage.into_element()
    }
}

/// WeChat-style Hold-to-Speak unified Liquid Glass voice stage (long-press on input bar).
/// Wordless, visual-first: breathing dot + timer on left, subtle `✕` glyph on right that
/// expands into a solid Vermilion orb when sliding up to cancel, backed by `VoiceGlow` shader.
pub fn hold_controls(v: Voice) -> impl IntoElement {
    let is_recording = move || matches!(v.phase.get(), Phase::Recording(_));
    let cancelling = move || v.cancel.get();

    unified_stage(v, true, move |smooth_level| {
        view()
            .w_full()
            .h(px(56.0))
            .px_4()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            // Left: breathing dot + tabular timer (or brief actionable error only)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(when(
                        move || is_recording() && !cancelling(),
                        move || timer_badge(v, smooth_level, true),
                    ))
                    .child(when(
                        move || matches!(v.phase.get(), Phase::Error(_)),
                        move || {
                            text(move || match v.phase.get() {
                                Phase::Error(msg) => msg,
                                _ => "",
                            })
                            .text_size(px(13.0))
                            .text_color(ERROR)
                            .truncate()
                        },
                    )),
            )
            .child(
                text(move || {
                    if cancelling() {
                        crate::i18n::tr("voice.release_to_cancel")
                    } else if is_recording() {
                        crate::i18n::tr("voice.release_to_finish")
                    } else if matches!(v.phase.get(), Phase::Permission | Phase::Starting) {
                        crate::i18n::tr("voice.preparing")
                    } else {
                        String::new()
                    }
                })
                .text_size(px(13.0))
                .text_color(move || if cancelling() { ERROR } else { MUTED })
                .truncate(),
            )
            // Right: visual cancel indicator — quiet muted `✕` that blooms into solid Vermilion on slide-up
            .child(
                view()
                    .test_id(crate::test_ids::VOICE_HUD_CANCEL_BADGE)
                    .label(crate::i18n::s("voice.cancel_state_a11y"))
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        if cancelling() {
                            ERROR
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .scale(move || {
                        if reduce_motion() {
                            1.0_f32
                        } else if cancelling() {
                            1.14_f32
                        } else {
                            0.90_f32
                        }
                    })
                    .opacity(move || if cancelling() { 1.0_f32 } else { 0.55_f32 })
                    .transition_all()
                    .duration(motion::fast)
                    .ease_bezier(0.22, 1.0, 0.36, 1.0)
                    .child(
                        when(cancelling, || icons::close(ON_ERROR))
                            .otherwise(|| icons::close(MUTED)),
                    ),
            )
    })
}

/// Hands-free tap-to-speak unified Liquid Glass voice stage (tap on Vermilion mic orb).
/// Wordless, visual-first: `✕` | breathing dot + timer (or `VoiceGlow` sweep) | `✓`.
pub fn controls(v: Voice) -> impl IntoElement {
    let is_recording = move || matches!(v.phase.get(), Phase::Recording(_));
    let busy = move || matches!(v.phase.get(), Phase::Permission | Phase::Uploading);
    let can_finish = move || {
        matches!(
            v.phase.get(),
            Phase::Recording(_) | Phase::Ready | Phase::Retry | Phase::ConfirmUpload
        )
    };

    unified_stage(v, false, move |smooth_level| {
        view()
            .w_full()
            .h(px(56.0))
            .px_2()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            // Left: tactile 38pt frosted glass ✕ cancel orb (matching home photo orb)
            .child(
                press_button(
                    button()
                        .test_id(crate::test_ids::VOICE_CANCEL)
                        .accessibility_label(crate::i18n::a11y("voice.cancel_a11y"))
                        .disabled(busy)
                        .on_press(move || {
                            v.finish(false);
                            v.close();
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .disabled_style(|s| s.opacity(0.4))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                    0.90,
                )
                .child(
                    view()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded_full()
                        .bg(hover_wash())
                        .border_1()
                        .border_color(glass_edge())
                        .items_center()
                        .justify_center()
                        .child(icons::close(MUTED)),
                ),
            )
            // Center: voice-reactive mic + tabular timer while recording; pure VoiceGlow sweep while busy;
            // tapping anywhere here (outside the left ✕ button) finishes recognition.
            .child(
                view()
                    .flex_1()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .on_press(move || match v.phase.get_untracked() {
                        Phase::Recording(_) => v.finish(true),
                        Phase::Ready => v.begin(),
                        Phase::Retry => v.retry(),
                        _ => {}
                    })
                    .child(when(is_recording, move || {
                        timer_badge(v, smooth_level, false)
                    }))
                    .child(when(
                        move || {
                            matches!(
                                v.phase.get(),
                                Phase::Permission
                                    | Phase::Starting
                                    | Phase::Retry
                                    | Phase::Error(_)
                                    | Phase::Uploading
                                    | Phase::ConfirmUpload
                            )
                        },
                        move || {
                            text(move || match v.phase.get() {
                                Phase::Permission | Phase::Starting => {
                                    crate::i18n::tr("voice.preparing")
                                }
                                Phase::Uploading => crate::i18n::tr("voice.recognizing"),
                                Phase::ConfirmUpload => {
                                    crate::i18n::tr("voice.confirm_upload_prompt")
                                }
                                Phase::Retry => crate::i18n::tr("common.retry"),
                                Phase::Error(msg) => crate::i18n::tr(msg),
                                _ => String::new(),
                            })
                            .text_size(px(13.0))
                            .text_color(move || {
                                if matches!(v.phase.get(), Phase::Retry | Phase::Error(_)) {
                                    ERROR
                                } else {
                                    MUTED
                                }
                            })
                            .truncate()
                        },
                    )),
            )
            // Right: recessed Liquid Glass stop lens while recording (rounded Vermilion stop square
            // + top specular glint), switching to solid ACCENT check orb for confirmation/retry.
            .child(
                press_button(
                    button()
                        .test_id(crate::test_ids::VOICE_FINISH)
                        .accessibility_label(move || {
                            Some(SharedString::from(
                                if v.phase.get() == Phase::ConfirmUpload {
                                    crate::i18n::tr("voice.confirm_upload_a11y")
                                } else {
                                    crate::i18n::tr("voice.finish_a11y")
                                },
                            ))
                        })
                        .disabled(move || !can_finish())
                        .on_press(move || match v.phase.get_untracked() {
                            Phase::Recording(_) => v.finish(true),
                            Phase::Ready => v.begin(),
                            Phase::ConfirmUpload => v.confirm_upload(),
                            Phase::Retry => v.retry(),
                            _ => {}
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .items_center()
                        .justify_center()
                        .disabled_style(|s| s.opacity(0.35))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                    0.86,
                )
                .child(
                    when(is_recording, || {
                        view()
                            .relative()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded_full()
                            .bg(hover_wash())
                            .border_1()
                            .border_color(glass_edge())
                            .items_center()
                            .justify_center()
                            .child(
                                // Subtle top-rim optical specular glint inside the glass lens
                                view()
                                    .absolute()
                                    .top(px(5.0))
                                    .w(px(10.0))
                                    .h(px(2.0))
                                    .rounded_full()
                                    .bg(AdaptiveColor::new(rgba(0xffffffa8), rgba(0xffffff42))),
                            )
                            .child(
                                view()
                                    .w(px(13.0))
                                    .h(px(13.0))
                                    .rounded(px(3.5))
                                    .border_curve(BorderCurve::Continuous)
                                    .bg(ERROR),
                            )
                    })
                    .otherwise(|| {
                        view()
                            .w(px(38.0))
                            .h(px(38.0))
                            .rounded_full()
                            .bg(ACCENT)
                            .items_center()
                            .justify_center()
                            .child(icons::check(ON_ACCENT))
                    }),
                ),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_back_requires_a_deliberate_change_of_direction() {
        let mut cancel = false;
        for (rise, expected) in [
            (55., false),
            (57., true),
            (54., true),
            (41., true),
            (40., false),
            (49., false),
        ] {
            cancel = slide_cancels(rise, cancel);
            assert_eq!(cancel, expected);
        }
    }

    #[test]
    fn tiered_tokens_mark_committed_settled_and_draft_live() {
        let tokens = tokenize_tiered("今天天气不错，", "准备去散步", 140);
        assert!(tokens.iter().take(3).all(|t| t.settled));
        assert!(tokens.iter().skip(3).all(|t| !t.settled));
        let joined: String = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(joined, "今天天气不错，准备去散步");
    }

    #[test]
    fn stability_holdback_releases_first_word_immediately_and_buffers_volatile_tail() {
        assert_eq!(stable_draft_target("今天天气", true, 0), "今天天气");
        assert_eq!(stable_draft_target("今天天气", false, 50), "今天");
        assert_eq!(stable_draft_target("今天天气", false, 240), "今天天气");
    }
}
