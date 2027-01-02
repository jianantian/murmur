//! Unified Liquid Glass Voice Stage (Obsidian & Silver × Editorial Vermilion × Metal WGSL Shader).
//!
//! Architecture:
//! - Hands-free tap-to-speak: single continuous `26pt` Liquid Glass stage.
//! - Hold-to-speak: decoupled Eye-Zone floating reading card (112–180pt above thumb) + compact
//!   Thumb-Zone release/cancel anchor.
//! - Native WGSL `VoiceGlow` GPU shader (`shaders::voice_glow()`) draws volumetric liquid light
//!   anchored to the bottom inner edge.
//! - Galac-style 60fps adaptive streaming transcript (`StreamBuffer`):
//!   - Pure grayscale hierarchy with zero background fill: mutable live `draft` flows in lighter
//!     `VOICE_STREAM_INK` (400), while finalized `committed` segments dry smoothly in place into
//!     crisp `INK` (500) over 240ms.
//!   - Continuous display-synced adaptive pacing (34–165 chars/s based on backlog) snapped to
//!     natural CJK + closing-punctuation / Latin word boundaries (`stream_boundary`).
//!   - Freshly revealed streaming glyphs bloom smoothly along an ease-out opacity ramp (`260ms`).
//!   - Seamless per-segment `final` takeover: when a VAD sentence finalizes, already-displayed
//!     `draft` characters are promoted in place into `settling_committed` without re-typing or
//!     duplicating text, while the next sentence's `draft` continues streaming behind it.
use super::{icons, motion, shaders, theme::*};
use crate::voice::{Phase, Voice};
use nsh_base::button;
use nsh_core::prelude::*;
use nsh_core::shader::UniformValue;
use nsh_core::{Bounds, LayoutAnimation, LayoutCurve, LayoutTransition, Points};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const TRAIL_BANDS: usize = 5;
const FINAL_WAVE_BANDS: usize = 4;
const STREAM_BASE_CPS: f32 = 34.0;
const STREAM_MAX_CPS: f32 = 165.0;
const STREAM_TARGET_LAG_S: f32 = 0.26;
const BLOOM_DURATION_MS: f32 = 260.0;
const COMMIT_SETTLE_MS: f32 = 300.0;
const FINAL_SWEEP_MS: f32 = 380.0;
const DRAFT_HOLDBACK_MS: u128 = 140;

// A small dead band keeps the release action and haptic feedback stable
// when a finger jitters around the slide-to-cancel boundary.
pub(super) fn slide_cancels(rise: f32, cancelling: bool) -> bool {
    rise > if cancelling { 40.0 } else { 56.0 }
}

/// Snapshot of the 3-tier streaming transcript rendered in a single native CoreText paragraph:
/// - Tier 1 (`draft_body` + `trail`): softest gray + delicate wavy underline while revising.
/// - Tier 2 (`committed` + `settling_committed`): calmer mid-gray (`VOICE_COMMITTED_INK`), no wave.
/// - Tier 3 (`final_locked` + `final_wave` + `final_pending`): left-to-right ink-lock wave into
///   crisp full `INK` once `Preview::Final` replaces the live stream.
#[derive(Clone, PartialEq)]
struct TranscriptRender {
    /// Finalized text already swept into normal crisp `INK`.
    final_locked: String,
    /// Moving 4-band frontier transitioning from `INK` → `VOICE_COMMITTED_INK` during `final` sweep.
    final_wave: [(String, f32); FINAL_WAVE_BANDS],
    /// Remaining text ahead of the `final` sweep frontier (still in `VOICE_COMMITTED_INK`).
    final_pending: String,
    /// Mid-speech VAD-committed clauses in calm lighter gray (`VOICE_COMMITTED_INK`, no underline).
    committed: String,
    /// Newly VAD-committed clause deepening from `VOICE_STREAM_INK` → `VOICE_COMMITTED_INK`.
    settling_committed: String,
    commit_t: f32,
    /// Live mutable `draft` text in softest gray + delicate wavy underline.
    draft_body: String,
    /// Up to `TRAIL_BANDS` oldest-to-newest freshly revealed `draft` chunks blooming in with wave.
    trail: [(String, f32); TRAIL_BANDS],
}

impl Default for TranscriptRender {
    fn default() -> Self {
        Self {
            final_locked: String::new(),
            final_wave: std::array::from_fn(|_| (String::new(), 1.0)),
            final_pending: String::new(),
            committed: String::new(),
            settling_committed: String::new(),
            commit_t: 1.0,
            draft_body: String::new(),
            trail: std::array::from_fn(|_| (String::new(), 1.0)),
        }
    }
}

impl TranscriptRender {
    fn is_empty(&self) -> bool {
        self.final_locked.is_empty()
            && self.final_wave.iter().all(|(s, _)| s.is_empty())
            && self.final_pending.is_empty()
            && self.committed.is_empty()
            && self.settling_committed.is_empty()
            && self.draft_body.is_empty()
            && self.trail.iter().all(|(s, _)| s.is_empty())
    }
}

#[derive(Clone)]
struct TrailChunk {
    text: String,
    age_ms: f32,
}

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

/// Galac-style boundary snapper: advances from `from_chars` by at least `budget` characters,
/// snapping to whole ASCII words (up to 16 chars + trailing space) and gluing closing punctuation
/// onto the preceding CJK/Latin token so punctuation never orphans on its own frame.
fn stream_boundary(chars: &[char], from_chars: usize, budget: usize) -> usize {
    let len = chars.len();
    if from_chars >= len || budget == 0 {
        return from_chars.min(len);
    }
    let mut end = (from_chars + budget).min(len);
    if end < len && chars[end - 1].is_ascii_alphanumeric() && chars[end].is_ascii_alphanumeric() {
        let cap = (end + 16).min(len);
        while end < cap && (chars[end].is_ascii_alphanumeric() || matches!(chars[end], '\'' | '-'))
        {
            end += 1;
        }
        if end < len && chars[end] == ' ' {
            end += 1;
        }
    }
    while end < len && is_closing_punct(chars[end]) {
        end += 1;
    }
    end
}

/// Light stability holdback on the mutable tail of `draft`:
/// - First reveal is immediate (0ms holdback) for instant responsiveness.
/// - Subsequent updates hold back only the last volatile character for up to 140ms so
///   mid-syllable ASR revisions settle cleanly without perceptible lag.
fn stable_draft_target(draft: &str, first_reveal: bool, draft_stable_ms: u128) -> String {
    let chars: Vec<char> = draft.chars().collect();
    if first_reveal || chars.len() <= 1 || draft_stable_ms >= DRAFT_HOLDBACK_MS {
        return draft.to_owned();
    }
    chars[..chars.len() - 1].iter().collect()
}

/// Pure, testable 60fps 3-tier streaming state machine driving Galac-style adaptive reveal,
/// wavy-underlined `draft`, mid-gray `committed`, and left-to-right `final` replacement sweep.
#[derive(Default)]
struct StreamBuffer {
    settled_committed: String,
    settling_committed: String,
    commit_elapsed_ms: f32,
    draft_body: String,
    trail: VecDeque<TrailChunk>,
    credit: f32,
    /// Active when `Preview::Final` has landed: sweeps crisp `INK` left-to-right over `FINAL_SWEEP_MS`.
    final_chars: Option<Vec<char>>,
    final_sweep_ms: f32,
}

impl StreamBuffer {
    fn reset(&mut self) {
        self.settled_committed.clear();
        self.settling_committed.clear();
        self.commit_elapsed_ms = COMMIT_SETTLE_MS;
        self.draft_body.clear();
        self.trail.clear();
        self.credit = 0.0;
        self.final_chars = None;
        self.final_sweep_ms = FINAL_SWEEP_MS;
    }

    fn is_empty(&self) -> bool {
        self.final_chars.as_ref().is_none_or(Vec::is_empty)
            && self.settled_committed.is_empty()
            && self.settling_committed.is_empty()
            && self.draft_body.is_empty()
            && self.trail.is_empty()
    }

    fn visible_committed(&self) -> String {
        let mut s =
            String::with_capacity(self.settled_committed.len() + self.settling_committed.len());
        s.push_str(&self.settled_committed);
        s.push_str(&self.settling_committed);
        s
    }

    fn visible_draft(&self) -> String {
        let mut s = self.draft_body.clone();
        for chunk in &self.trail {
            s.push_str(&chunk.text);
        }
        s
    }

    fn push_draft_chunk(&mut self, chunk: String) {
        if chunk.is_empty() {
            return;
        }
        self.trail.push_back(TrailChunk {
            text: chunk,
            age_ms: 0.0,
        });
        while self.trail.len() > TRAIL_BANDS {
            if let Some(oldest) = self.trail.pop_front() {
                self.draft_body.push_str(&oldest.text);
            }
        }
    }

    /// Truncates the visible draft (`draft_body` + `trail`) to `keep_chars` characters cleanly.
    fn truncate_draft_to(&mut self, keep_chars: usize) {
        let body_chars: Vec<char> = self.draft_body.chars().collect();
        if keep_chars <= body_chars.len() {
            self.draft_body = body_chars[..keep_chars].iter().collect();
            self.trail.clear();
            return;
        }
        let mut remaining = keep_chars - body_chars.len();
        let mut new_trail = VecDeque::with_capacity(self.trail.len());
        for chunk in self.trail.drain(..) {
            if remaining == 0 {
                break;
            }
            let c: Vec<char> = chunk.text.chars().collect();
            if c.len() <= remaining {
                remaining -= c.len();
                new_trail.push_back(chunk);
            } else {
                new_trail.push_back(TrailChunk {
                    text: c[..remaining].iter().collect(),
                    age_ms: chunk.age_ms,
                });
                remaining = 0;
            }
        }
        self.trail = new_trail;
    }

    /// Promotes already-visible `draft` text in place when a new `committed` (`final`) segment
    /// lands, and reconciles any mid-sentence ASR revisions without duplicating characters.
    fn reconcile(&mut self, target_committed: &str, safe_draft: &str) {
        let vis_c = self.visible_committed();
        let vis_c_chars: Vec<char> = vis_c.chars().collect();
        let tgt_c_chars: Vec<char> = target_committed.chars().collect();
        let common_c = vis_c_chars
            .iter()
            .zip(tgt_c_chars.iter())
            .take_while(|(a, b)| a == b)
            .count();

        // If committed was revised earlier than our visible prefix, trim back to the shared prefix.
        if common_c < vis_c_chars.len() {
            let settled_chars: Vec<char> = self.settled_committed.chars().collect();
            if common_c <= settled_chars.len() {
                self.settled_committed = settled_chars[..common_c].iter().collect();
                self.settling_committed.clear();
                self.commit_elapsed_ms = COMMIT_SETTLE_MS;
            } else {
                let keep_settling = common_c - settled_chars.len();
                self.settling_committed = self
                    .settling_committed
                    .chars()
                    .take(keep_settling)
                    .collect();
            }
        }

        // Seamless per-segment `draft → committed` takeover:
        // When `target_committed` grows and there are already live `draft` characters on screen,
        // promote the matching span into `settling_committed` so the wavy underline lifts away and
        // text smoothly deepens from soft `VOICE_STREAM_INK` into calm `VOICE_COMMITTED_INK`.
        let new_c_count = tgt_c_chars.len().saturating_sub(common_c);
        if new_c_count > 0 {
            let vis_d_chars: Vec<char> = self.visible_draft().chars().collect();
            if !vis_d_chars.is_empty() {
                let takeover = vis_d_chars.len().min(new_c_count);
                if takeover > 0 {
                    if !self.settling_committed.is_empty() {
                        self.settled_committed.push_str(&self.settling_committed);
                        self.settling_committed.clear();
                    }
                    self.settling_committed =
                        tgt_c_chars[common_c..common_c + takeover].iter().collect();
                    self.commit_elapsed_ms = 0.0;
                    self.draft_body.clear();
                    self.trail.clear();
                }
            }
        }

        // Reconcile visible `draft` against `safe_draft` (keep unchanged common prefix intact).
        let vis_d = self.visible_draft();
        let vis_d_chars: Vec<char> = vis_d.chars().collect();
        let tgt_d_chars: Vec<char> = safe_draft.chars().collect();
        let common_d = vis_d_chars
            .iter()
            .zip(tgt_d_chars.iter())
            .take_while(|(a, b)| a == b)
            .count();
        if common_d < vis_d_chars.len() {
            self.truncate_draft_to(common_d);
        }
    }

    /// Triggers the left-to-right `final` ink-lock replacement wave when `Preview::Final` lands:
    /// drops the wavy underline, replaces with refined final text, and sweeps crisp `INK` across
    /// the entire paragraph over `FINAL_SWEEP_MS`.
    fn finalize_now(&mut self, final_text: &str) {
        self.settled_committed.clear();
        self.settling_committed.clear();
        self.commit_elapsed_ms = COMMIT_SETTLE_MS;
        self.draft_body.clear();
        self.trail.clear();
        self.credit = 0.0;
        let chars: Vec<char> = final_text.chars().collect();
        self.final_sweep_ms = if chars.is_empty() {
            FINAL_SWEEP_MS
        } else {
            0.0
        };
        self.final_chars = Some(chars);
    }

    /// Advances the 60fps animation by `dt_ms` milliseconds. Returns `true` while any backlog,
    /// ink-bloom trail, clause commit, or final lock-in sweep is still active.
    fn step(&mut self, dt_ms: f32, target_committed: &str, safe_draft: &str) -> bool {
        let dt = dt_ms.clamp(0.0, 50.0);

        // If `Preview::Final` has landed, drive the smooth left-to-right ink-lock wave.
        if self.final_chars.is_some() {
            self.final_sweep_ms = (self.final_sweep_ms + dt).min(FINAL_SWEEP_MS);
            return self.final_sweep_ms < FINAL_SWEEP_MS;
        }

        // 1. Advance `draft → committed` mid-gray settling.
        if !self.settling_committed.is_empty() {
            self.commit_elapsed_ms = (self.commit_elapsed_ms + dt).min(COMMIT_SETTLE_MS);
            if self.commit_elapsed_ms >= COMMIT_SETTLE_MS {
                self.settled_committed.push_str(&self.settling_committed);
                self.settling_committed.clear();
            }
        }

        // 2. Age ink-bloom trail chunks and graduate fully bloomed chunks into `draft_body`.
        for chunk in &mut self.trail {
            chunk.age_ms += dt;
        }
        while let Some(front) = self.trail.front() {
            if front.age_ms >= BLOOM_DURATION_MS {
                let oldest = self.trail.pop_front().unwrap();
                self.draft_body.push_str(&oldest.text);
            } else {
                break;
            }
        }

        // 3. Reconcile targets (handles per-segment commit takeover and mid-sentence revisions).
        self.reconcile(target_committed, safe_draft);

        // 4. Advance revealed characters via Galac adaptive credit accumulator.
        let tgt_c_chars: Vec<char> = target_committed.chars().collect();
        let cur_c_len =
            self.settled_committed.chars().count() + self.settling_committed.chars().count();
        let rem_c = tgt_c_chars.len().saturating_sub(cur_c_len);

        let tgt_d_chars: Vec<char> = safe_draft.chars().collect();
        let cur_d_len = self.visible_draft().chars().count();
        let rem_d = tgt_d_chars.len().saturating_sub(cur_d_len);

        let backlog = rem_c + rem_d;
        if backlog > 0 {
            let rate =
                (STREAM_BASE_CPS.max(backlog as f32 / STREAM_TARGET_LAG_S)).min(STREAM_MAX_CPS);
            self.credit = (self.credit + rate * (dt / 1000.0)).min(backlog as f32);
            // Reveal the very first character on frame 1 so live voice feels instantaneous.
            if self.is_empty() && self.credit < 1.0 {
                self.credit = 1.0;
            }
            let budget = self.credit.floor() as usize;
            if budget >= 1 {
                if rem_c > 0 {
                    let next_end = stream_boundary(&tgt_c_chars, cur_c_len, budget);
                    let added: String = tgt_c_chars[cur_c_len..next_end].iter().collect();
                    let advanced = next_end - cur_c_len;
                    if !self.settling_committed.is_empty() {
                        self.settling_committed.push_str(&added);
                    } else {
                        self.settling_committed = added;
                        self.commit_elapsed_ms = 0.0;
                    }
                    self.credit = (self.credit - advanced as f32).max(0.0);
                } else if rem_d > 0 {
                    let next_end = stream_boundary(&tgt_d_chars, cur_d_len, budget);
                    let added: String = tgt_d_chars[cur_d_len..next_end].iter().collect();
                    let advanced = next_end - cur_d_len;
                    self.push_draft_chunk(added);
                    self.credit = (self.credit - advanced as f32).max(0.0);
                }
            }
        } else {
            self.credit = 0.0;
        }

        let new_rem_c = tgt_c_chars.len().saturating_sub(
            self.settled_committed.chars().count() + self.settling_committed.chars().count(),
        );
        let new_rem_d = tgt_d_chars
            .len()
            .saturating_sub(self.visible_draft().chars().count());
        new_rem_c > 0
            || new_rem_d > 0
            || !self.trail.is_empty()
            || !self.settling_committed.is_empty()
    }

    fn snapshot(&self) -> TranscriptRender {
        if let Some(ref chars) = self.final_chars {
            let n = chars.len();
            if n == 0 {
                return TranscriptRender::default();
            }
            let raw = (self.final_sweep_ms / FINAL_SWEEP_MS).clamp(0.0, 1.0);
            if raw >= 1.0 {
                return TranscriptRender {
                    final_locked: chars.iter().collect(),
                    ..TranscriptRender::default()
                };
            }
            // Ease-out frontier sweeping left-to-right across all characters with a soft 4-band
            // gradient edge (`band_w` chars per band) transitioning `VOICE_COMMITTED_INK` → `INK`.
            let eased = 1.0 - (1.0 - raw).powi(2);
            let band_w = ((n as f32 * 0.06).round() as usize).clamp(1, 3);
            let wave_total = band_w * FINAL_WAVE_BANDS;
            let head = (eased * (n + wave_total) as f32).round() as usize;
            let locked_end = head.saturating_sub(wave_total).min(n);

            let mut final_wave: [(String, f32); FINAL_WAVE_BANDS] =
                std::array::from_fn(|_| (String::new(), 1.0));
            let mut cursor = locked_end;
            for (i, slot) in final_wave.iter_mut().enumerate() {
                let end = (cursor + band_w).min(n);
                let progress = (FINAL_WAVE_BANDS - i) as f32 / (FINAL_WAVE_BANDS as f32 + 1.0);
                if cursor < end {
                    *slot = (chars[cursor..end].iter().collect(), progress);
                    cursor = end;
                } else {
                    *slot = (String::new(), progress);
                }
            }
            return TranscriptRender {
                final_locked: chars[..locked_end].iter().collect(),
                final_wave,
                final_pending: chars[cursor..].iter().collect(),
                ..TranscriptRender::default()
            };
        }

        let mut trail: [(String, f32); TRAIL_BANDS] = std::array::from_fn(|_| (String::new(), 1.0));
        for (i, chunk) in self.trail.iter().enumerate().take(TRAIL_BANDS) {
            trail[i] = (
                chunk.text.clone(),
                (chunk.age_ms / BLOOM_DURATION_MS).clamp(0.0, 1.0),
            );
        }
        TranscriptRender {
            committed: self.settled_committed.clone(),
            settling_committed: self.settling_committed.clone(),
            commit_t: (self.commit_elapsed_ms / COMMIT_SETTLE_MS).clamp(0.0, 1.0),
            draft_body: self.draft_body.clone(),
            trail,
            ..TranscriptRender::default()
        }
    }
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

struct LoopGuard(Stored<bool>);

impl Drop for LoopGuard {
    fn drop(&mut self) {
        self.0.replace(false);
    }
}

/// Display-synced 60fps Galac streaming transcript driver with seamless per-segment final drying.
fn use_streaming_transcript(v: Voice) -> Signal<TranscriptRender> {
    let rendered = signal(TranscriptRender::default());
    let buffer = stored(StreamBuffer::default());
    let loop_running = stored(false);
    let session_gen = stored(0_u64);
    let last_draft_change = stored(Instant::now());
    let last_seen_draft = stored(String::new());
    let finalized_applied = stored(false);
    // Capture the component's outer Owner so the 60fps task survives effect re-runs when
    // `v.draft`, `v.committed`, or `Phase::Recording(t)` tick rapidly during speech!
    let host_owner = nsh_core::element::Owner::current();

    effect(move || {
        let phase = v.phase.get();
        let is_finalized = v.finalized.get();
        let target_committed = v.committed.get();
        let target_draft = v.draft.get();

        // Track when `draft` last changed so volatile tail char settles within 140ms.
        last_seen_draft.with(|prev| {
            if *prev != target_draft {
                *prev = target_draft.clone();
                last_draft_change.with(|t| *t = Instant::now());
            }
        });

        if !matches!(phase, Phase::Recording(_) | Phase::Uploading) {
            session_gen.replace(session_gen.get().wrapping_add(1));
            loop_running.replace(false);
            finalized_applied.replace(false);
            buffer.with(|b| b.reset());
            rendered.set(TranscriptRender::default());
            return;
        }

        if reduce_motion() {
            session_gen.replace(session_gen.get().wrapping_add(1));
            loop_running.replace(false);
            let snap = if matches!(phase, Phase::Uploading) && is_finalized {
                let mut final_full = target_committed;
                final_full.push_str(&target_draft);
                TranscriptRender {
                    final_locked: final_full,
                    ..TranscriptRender::default()
                }
            } else {
                TranscriptRender {
                    committed: target_committed,
                    draft_body: target_draft,
                    ..TranscriptRender::default()
                }
            };
            rendered.set(snap);
            return;
        }

        // On `Preview::Final` during `Phase::Uploading`, promote everything in place once so
        // the remaining draft dries smoothly from `VOICE_STREAM_INK` into crisp `INK`.
        if matches!(phase, Phase::Uploading) && is_finalized && !finalized_applied.get() {
            finalized_applied.replace(true);
            let mut final_full = target_committed.clone();
            final_full.push_str(&target_draft);
            let snap = buffer.with(|b| {
                b.finalize_now(&final_full);
                b.snapshot()
            });
            rendered.set(snap);
        }

        if target_committed.is_empty() && target_draft.is_empty() && buffer.with(|b| b.is_empty()) {
            return;
        }

        if loop_running.get() {
            return;
        }
        loop_running.replace(true);
        let my_gen = session_gen.get();
        host_owner.run(move || {
            spawn(async move {
                let _guard = LoopGuard(loop_running);
                let mut last_at = Instant::now();
                loop {
                    let _ = nsh_core::element::next_frame().await;
                    if session_gen.get() != my_gen {
                        break;
                    }
                    let phase = v.phase.get_untracked();
                    if !matches!(phase, Phase::Recording(_) | Phase::Uploading) {
                        break;
                    }
                    let now = Instant::now();
                    let dt_ms = (now.saturating_duration_since(last_at).as_secs_f32() * 1000.0)
                        .clamp(1.0, 50.0);
                    last_at = now;

                    let latest_committed = v.committed.get_untracked();
                    let latest_draft = v.draft.get_untracked();
                    let is_uploading = matches!(phase, Phase::Uploading);
                    let is_fin = v.finalized.get_untracked();

                    let (tgt_c, safe_d, waiting_for_tail) = if is_uploading && is_fin {
                        let mut final_full = latest_committed;
                        final_full.push_str(&latest_draft);
                        (final_full, String::new(), false)
                    } else if is_uploading {
                        (latest_committed, latest_draft, false)
                    } else {
                        let stable_ms = last_draft_change.with(|t| t.elapsed().as_millis());
                        let is_first = buffer.with(|b| b.is_empty());
                        let safe = stable_draft_target(&latest_draft, is_first, stable_ms);
                        let waiting = safe != latest_draft;
                        (latest_committed, safe, waiting)
                    };

                    let (still_active, snap) = buffer.with(|b| {
                        let active = b.step(dt_ms, &tgt_c, &safe_d);
                        (active, b.snapshot())
                    });
                    rendered.set(snap);

                    if !still_active && !waiting_for_tail {
                        break;
                    }
                }
            });
        });
    });

    rendered
}

/// Shared native CoreText streaming paragraph (`16pt`, line-height `1.62`, pure grayscale):
/// - `final`: left-to-right ink-lock wave sweeping into crisp normal `INK` (weight 500).
/// - `committed`: calmer mid-gray (`VOICE_COMMITTED_INK`, weight 400).
/// - `draft`: softest gray (`VOICE_STREAM_INK`, weight 400) blooming smoothly at 60fps.
fn streaming_transcript_text(rendered: Signal<TranscriptRender>) -> impl IntoElement {
    let final_wave_span = move |idx: usize| {
        text(move || rendered.with(|r| r.final_wave[idx].0.clone()))
            .font_weight(FontWeight(500))
            .text_color(move || voice_final_ink(rendered.with(|r| r.final_wave[idx].1)))
    };
    let trail_span = move |idx: usize| {
        text(move || rendered.with(|r| r.trail[idx].0.clone()))
            .font_weight(FontWeight(400))
            .text_color(move || voice_draft_bloom(rendered.with(|r| r.trail[idx].1)))
    };
    text("")
        .w_full()
        .text_size(px(16.0))
        .line_height(nsh_core::LineHeight::Multiple(1.62))
        .text_color(INK)
        // Finalized text + left-to-right ink-lock sweep
        .child(
            text(move || rendered.with(|r| r.final_locked.clone()))
                .font_weight(FontWeight(500))
                .text_color(INK),
        )
        .child(final_wave_span(0))
        .child(final_wave_span(1))
        .child(final_wave_span(2))
        .child(final_wave_span(3))
        .child(
            text(move || rendered.with(|r| r.final_pending.clone()))
                .font_weight(FontWeight(400))
                .text_color(VOICE_COMMITTED_INK),
        )
        // Mid-speech VAD-committed clauses (lighter gray)
        .child(
            text(move || rendered.with(|r| r.committed.clone()))
                .font_weight(FontWeight(400))
                .text_color(VOICE_COMMITTED_INK),
        )
        .child(
            text(move || rendered.with(|r| r.settling_committed.clone()))
                .font_weight(FontWeight(400))
                .text_color(move || voice_commit_ink(rendered.with(|r| r.commit_t))),
        )
        // Live mutable draft (softest gray, Galac 60fps ink-bloom)
        .child(
            text(move || rendered.with(|r| r.draft_body.clone()))
                .font_weight(FontWeight(400))
                .text_color(VOICE_STREAM_INK),
        )
        .child(trail_span(0))
        .child(trail_span(1))
        .child(trail_span(2))
        .child(trail_span(3))
        .child(trail_span(4))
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

/// Unified single-container Liquid Glass voice stage for hands-free capture.
fn unified_stage<F: IntoElement + 'static>(
    v: Voice,
    footer: impl FnOnce(Signal<f32>) -> F,
) -> impl IntoElement {
    let smooth_level = use_smooth_level(v);
    let rendered = use_streaming_transcript(v);

    let show_transcript = move || {
        v.streaming.get()
            && matches!(v.phase.get(), Phase::Recording(_) | Phase::Uploading)
            && rendered.with(|s| !s.is_empty())
    };

    let glow_mode = move || {
        if matches!(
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

    let finish_tap = move || match v.phase.get_untracked() {
        Phase::Recording(_) => v.finish(true),
        Phase::Ready => v.begin(),
        Phase::Retry => v.retry(),
        _ => {}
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
                                .child(streaming_transcript_text(rendered)),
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

    glass_capture(view().w_full().rounded(px(26.0)).overflow_hidden(), false)
        .child(inner)
        .into_element()
}

/// Decoupled Eye-Zone + Thumb-Zone Hold-to-Speak stage (long-press on capture capsule).
///
/// Ergonomic split:
/// - **Eye Zone (upper-center floating Liquid Glass reading card)**: lifts live streaming text
///   112–180pt above the bottom thumb zone (clear of thumb, palm, and slide-up travel), using
///   generous 19pt editorial typography, WGSL `VoiceGlow`, and synchronized cancel feedback.
/// - **Thumb Zone (compact bottom crystal anchor pill)**: stays where the thumb rests, showing
///   only the release/slide-up affordance and the blooming Vermilion `✕` cancel indicator.
pub fn hold_controls(v: Voice) -> impl IntoElement {
    let smooth_level = use_smooth_level(v);
    let rendered = use_streaming_transcript(v);
    let is_recording = move || matches!(v.phase.get(), Phase::Recording(_));
    let cancelling = move || v.cancel.get();
    let show_transcript = move || {
        v.streaming.get()
            && matches!(v.phase.get(), Phase::Recording(_) | Phase::Uploading)
            && rendered.with(|s| !s.is_empty())
    };
    let glow_mode = move || {
        if cancelling() {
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

    let peak_text_h = signal(56.0_f32);
    effect(move || {
        if !matches!(v.phase.get(), Phase::Recording(_) | Phase::Uploading) {
            peak_text_h.set(56.0);
        }
    });

    let reading_content = view()
        .w_full()
        // Eye-Zone header: timer + live badge when recording, switching to Vermilion cancel pill on slide-up
        .child(
            view()
                .w_full()
                .px_4()
                .pt_4()
                .pb_2()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    when(
                        move || is_recording() && !cancelling(),
                        move || timer_badge(v, smooth_level, true),
                    )
                    .otherwise(move || {
                        when(cancelling, move || {
                            view()
                                .px_3()
                                .py(px(4.0))
                                .rounded_full()
                                .bg(ERROR_SOFT)
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(icons::close(ERROR))
                                .child(
                                    text(crate::i18n::s("voice.release_to_cancel"))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight(600))
                                        .text_color(ERROR),
                                )
                        })
                        .otherwise(move || {
                            when(
                                move || {
                                    matches!(v.phase.get(), Phase::Uploading) && v.finalized.get()
                                },
                                || {
                                    view()
                                        .px(px(10.0))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(VOICE_JADE_SOFT)
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(icons::check(VOICE_JADE))
                                        .child(
                                            text(crate::i18n::s("voice.finalized"))
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight(600))
                                                .text_color(VOICE_JADE),
                                        )
                                },
                            )
                            .otherwise(move || {
                                when(
                                    move || matches!(v.phase.get(), Phase::Uploading),
                                    || {
                                        view()
                                            .px(px(10.0))
                                            .py(px(3.5))
                                            .rounded_full()
                                            .bg(VOICE_JADE_SOFT)
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                view()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(VOICE_JADE),
                                            )
                                            .child(
                                                text(crate::i18n::s("voice.finalizing"))
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight(500))
                                                    .text_color(VOICE_JADE),
                                            )
                                    },
                                )
                                .otherwise(move || {
                                    view().child(
                                        text(move || match v.phase.get() {
                                            Phase::Permission | Phase::Starting => {
                                                crate::i18n::tr("voice.preparing")
                                            }
                                            Phase::Error(msg) => crate::i18n::tr(msg),
                                            _ => String::new(),
                                        })
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight(500))
                                        .text_color(
                                            move || {
                                                if matches!(v.phase.get(), Phase::Error(_)) {
                                                    ERROR
                                                } else {
                                                    MUTED
                                                }
                                            },
                                        ),
                                    )
                                })
                            })
                        })
                    }),
                )
                .child(when(
                    move || is_recording() && !cancelling() && v.streaming.get(),
                    || {
                        view()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded_full()
                            .bg(VOICE_JADE_SOFT)
                            .child(
                                text(crate::i18n::s("voice.live_tag"))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight(500))
                                    .text_color(VOICE_JADE),
                            )
                    },
                )),
        )
        // Eye-Zone transcript body: harmonious 16pt editorial scale matching Murmur prose,
        // with clear wet-ink Celadon mist on live `draft` vs dried solid `INK` on `committed`/`final`.
        .child(
            when(show_transcript, move || {
                let settle = nsh_core::prelude::motion().entering(motion::streaming_settle());
                view()
                    .w_full()
                    .bind_motion(&settle)
                    .opacity(move || if cancelling() { 0.42_f32 } else { 1.0_f32 })
                    .transition_opacity()
                    .duration(motion::fast)
                    .child(
                        scroll()
                            .w_full()
                            .min_h(move || px(peak_text_h.get()))
                            .max_h(px(220.0))
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .pt_1()
                                    .pb_4()
                                    .on_layout(move |bounds: &Bounds<Points>| {
                                        let needed = bounds.size.height.0.min(220.0);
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
                                    .child(streaming_transcript_text(rendered)),
                            ),
                    )
            })
            .otherwise(move || {
                view().w_full().px_4().pt_1().pb_4().child(
                    text(move || {
                        if cancelling() {
                            String::new()
                        } else if is_recording() {
                            crate::i18n::tr("voice.listening")
                        } else {
                            String::new()
                        }
                    })
                    .text_size(px(15.0))
                    .text_color(MUTED),
                )
            }),
        );

    let reading_inner = if let Some(program) = shaders::voice_glow() {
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
            .child(reading_content)
            .into_element()
    } else {
        reading_content.into_element()
    };

    let eye_zone_card = glass_capture(view().w_full().rounded(px(26.0)).overflow_hidden(), false)
        .child(reading_inner)
        .translate_y(move || {
            if !reduce_motion() && cancelling() {
                px(-8.0)
            } else {
                px(0.0)
            }
        })
        .scale(move || {
            if !reduce_motion() && cancelling() {
                0.975_f32
            } else {
                1.0_f32
            }
        })
        .transition_transform()
        .duration(motion::fast)
        .ease_spring(motion::snappy());

    let thumb_anchor = move || {
        glass_capture(
            view()
                .w_full()
                .max_w(px(360.0))
                .h(px(56.0))
                .px_4()
                .rounded(px(28.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3(),
            true,
        )
        .translate_y(move || {
            if !reduce_motion() && cancelling() {
                px(-6.0)
            } else {
                px(0.0)
            }
        })
        .transition_transform()
        .duration(motion::fast)
        .ease_spring(motion::snappy())
        .child(view().w(px(36.0)).h(px(36.0)))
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
            .font_weight(FontWeight(500))
            .text_color(move || if cancelling() { ERROR } else { MUTED })
            .truncate(),
        )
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
                    when(cancelling, || icons::close(ON_ERROR)).otherwise(|| icons::close(MUTED)),
                ),
        )
    };

    view()
        .w_full()
        .items_center()
        .child(eye_zone_card)
        // Clear vertical thumb/slide buffer so the reading card always sits in upper-center eye-line
        .child(view().h(move || px((window().height.0 * 0.19).clamp(112.0, 180.0))))
        .child(
            view()
                .w_full()
                .h(px(56.0))
                .items_center()
                .child(when(move || v.holding.get(), thumb_anchor)),
        )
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

    unified_stage(v, move |smooth_level| {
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
    fn stream_boundary_glues_cjk_punctuation_and_whole_latin_words() {
        let cjk: Vec<char> = "你好，世界。".chars().collect();
        assert_eq!(stream_boundary(&cjk, 0, 1), 1); // 你
        assert_eq!(stream_boundary(&cjk, 1, 1), 3); // 好， (glues comma)

        let latin: Vec<char> = "hello world!".chars().collect();
        assert_eq!(stream_boundary(&latin, 0, 2), 6); // "hello "
        assert_eq!(stream_boundary(&latin, 6, 2), 12); // "world!"
    }

    #[test]
    fn segment_commit_and_final_sweep_transition_across_all_three_tiers() {
        let mut buf = StreamBuffer::default();
        // Tier 1: Stream first sentence as live draft over ~200ms
        for _ in 0..12 {
            buf.step(16.6, "", "今天天气不错");
        }
        assert_eq!(buf.visible_committed(), "");
        assert_eq!(buf.visible_draft(), "今天天气不错");

        // Tier 2: VAD commits sentence 1 + starts sentence 2 in draft
        buf.step(16.6, "今天天气不错，", "准备去散步");
        let snap = buf.snapshot();
        assert_eq!(snap.committed, "");
        assert!(snap.settling_committed.starts_with("今天天气不错"));
        assert!(snap.commit_t < 0.2);
        assert!(!buf.visible_draft().contains("今天"));

        // After 330ms, sentence 1 sits in calm mid-gray `committed` and sentence 2 is live `draft`.
        for _ in 0..22 {
            buf.step(16.6, "今天天气不错，", "准备去散步");
        }
        let snap2 = buf.snapshot();
        assert_eq!(snap2.committed, "今天天气不错，");
        assert_eq!(snap2.settling_committed, "");
        assert_eq!(buf.visible_draft(), "准备去散步");

        // Tier 3: `Preview::Final` triggers left-to-right ink-lock wave into full `INK`.
        buf.finalize_now("今天天气不错，准备去散步。");
        let mut mid_active = true;
        for _ in 0..11 {
            mid_active = buf.step(16.6, "", "");
        }
        assert!(mid_active);
        let mid = buf.snapshot();
        assert!(!mid.final_locked.is_empty());
        assert!(mid.final_locked.chars().count() < "今天天气不错，准备去散步。".chars().count());

        let mut done_active = true;
        for _ in 0..16 {
            done_active = buf.step(16.6, "", "");
        }
        assert!(!done_active);
        let done = buf.snapshot();
        assert_eq!(done.final_locked, "今天天气不错，准备去散步。");
        assert_eq!(done.final_pending, "");
        assert!(done.final_wave.iter().all(|(s, _)| s.is_empty()));
    }

    #[test]
    fn stability_holdback_releases_first_word_immediately_and_buffers_volatile_tail() {
        assert_eq!(stable_draft_target("今天天气", true, 0), "今天天气");
        assert_eq!(stable_draft_target("今天天气", false, 50), "今天天");
        assert_eq!(stable_draft_target("今天天气", false, 150), "今天天气");
    }
}
