use crate::store::Capture;
use murmur_core::{
    Error, Session, UploadError,
    voice::{
        AsrError, CaptureError, Preview, PrewarmedStream, RecognitionMode, Status, VoiceClip,
        VoiceError,
    },
};
use nsh_core::prelude::*;
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Text,
    Permission,
    Ready,
    Starting,
    Recording(u64),
    Uploading,
    ConfirmUpload,
    Retry,
    Error(&'static str),
}

#[derive(Clone, Copy)]
pub struct Voice {
    pub phase: Signal<Phase>,
    pub cancel: Signal<bool>,
    /// True while the user is holding down the input bar (WeChat-style hold-to-speak).
    pub holding: Signal<bool>,
    /// True while the upper-center Eye-Zone hold stage remains active (persists through
    /// `Phase::Uploading` finalization after finger release so the reading card never jumps).
    pub hold_stage: Signal<bool>,
    /// True once `Preview::Final` has arrived from the server for the current turn.
    pub finalized: Signal<bool>,
    released_at: Stored<Option<std::time::Instant>>,
    pub streaming: Signal<bool>,
    /// Finalized clauses from live streaming (rendered in solid INK).
    pub committed: Signal<String>,
    /// Active revisable tail from live streaming (rendered in softer MUTED).
    pub draft: Signal<String>,
    pub switching: Signal<bool>,
    /// Live normalized microphone level in `0.0..=1.0`.
    pub level: Signal<f32>,
    /// Optional editor draft signal: when set, dictation appends here instead of creating a new note.
    dictate_target: Stored<Option<Signal<String>>>,
    open_tx: Stored<Option<mpsc::UnboundedSender<Session>>>,
    tx: Stored<Option<mpsc::UnboundedSender<Action>>>,
}

enum Action {
    Start,
    Stop(bool),
    ConfirmUpload,
    Retry,
}

enum RunOutcome {
    Cancelled,
    Drafted(Option<String>),
    Dictated(Option<String>),
    Committed(Option<String>),
}

fn voice_error_code(err: &VoiceError) -> (&'static str, &'static str) {
    match err {
        VoiceError::Capture(CaptureError::Permission) => ("mic_perm", "mic_permission_denied"),
        VoiceError::Capture(CaptureError::Device) => ("audio_init", "mic_unavailable"),
        VoiceError::Capture(CaptureError::Format) => ("audio_init", "unsupported_format"),
        VoiceError::Capture(CaptureError::Interrupted) => ("stream", "recording_interrupted"),
        VoiceError::Capture(CaptureError::Overflow) => ("stream", "mic_overflow"),
        VoiceError::Capture(CaptureError::DeviceLost) => ("stream", "mic_device_lost"),
        VoiceError::Capture(CaptureError::Stalled) => ("stream", "mic_stalled"),
        VoiceError::Capture(CaptureError::Empty) => ("stream", "empty_audio"),
        VoiceError::Capture(CaptureError::TooLong) => ("stream", "too_long"),
        VoiceError::Capture(CaptureError::Encoding) => ("finalize", "encoding_failed"),
        VoiceError::Recognition(AsrError::EmptyAudio) => ("finalize", "empty_audio"),
        VoiceError::Recognition(AsrError::InvalidAudio) => ("finalize", "invalid_audio"),
        VoiceError::Recognition(AsrError::NoSpeech) => ("finalize", "no_speech"),
        VoiceError::Recognition(AsrError::Provider) => ("stream", "asr_provider_error"),
        VoiceError::Recognition(AsrError::Authentication) => ("ws_connect", "asr_auth_error"),
        VoiceError::Recognition(AsrError::RateLimited) => ("stream", "asr_rate_limited"),
        VoiceError::Recognition(AsrError::Timeout) => ("stream", "asr_timeout"),
        VoiceError::Recognition(AsrError::Unavailable) => ("stream", "asr_unavailable"),
        VoiceError::Recognition(AsrError::SessionClosed) => ("ws_connect", "session_closed"),
        VoiceError::Recognition(AsrError::Policy) => ("ws_connect", "policy_error"),
        VoiceError::Recognition(AsrError::Unsupported) => ("ws_connect", "unsupported"),
        VoiceError::Recognition(AsrError::ModelUnavailable) => ("ws_connect", "model_unavailable"),
        VoiceError::Recognition(AsrError::Configuration) => ("ws_connect", "config_error"),
        VoiceError::Recognition(AsrError::InvalidResponse) | VoiceError::InvalidResponse => {
            ("finalize", "invalid_response")
        }
        VoiceError::Upload(UploadError::Unauthorized) => ("ws_connect", "unauthorized"),
        VoiceError::Upload(UploadError::Transient) => ("upload", "network_transient"),
        VoiceError::Upload(UploadError::Rejected) => ("upload", "rejected"),
        VoiceError::Upload(UploadError::NotFound) => ("upload", "not_found"),
        VoiceError::Upload(UploadError::Conflict) => ("upload", "conflict"),
        VoiceError::Core(Error::Guest | Error::SessionChanged) => ("ws_connect", "session_changed"),
        VoiceError::Core(Error::Storage | Error::Busy) => ("finalize", "local_storage_busy"),
        VoiceError::Core(_) => ("finalize", "core_error"),
    }
}

/// Specific, locale-aware (i18n) voice error key mapped directly from each failure cause.
pub(crate) fn voice_error_message(err: &VoiceError) -> &'static str {
    match err {
        VoiceError::Capture(CaptureError::Permission) => "voice.err.permission",
        VoiceError::Capture(CaptureError::Device) => "voice.err.device",
        VoiceError::Capture(CaptureError::Format) => "voice.err.format",
        VoiceError::Capture(CaptureError::Interrupted) => "voice.err.interrupted",
        VoiceError::Capture(CaptureError::Overflow) => "voice.err.overflow",
        VoiceError::Capture(CaptureError::DeviceLost) => "voice.err.disconnected",
        VoiceError::Capture(CaptureError::Stalled) => "voice.err.stalled",
        VoiceError::Capture(CaptureError::Empty)
        | VoiceError::Recognition(AsrError::EmptyAudio) => "voice.err.too_short",
        VoiceError::Recognition(AsrError::InvalidAudio) => "voice.err.invalid_audio",
        VoiceError::Capture(CaptureError::TooLong) => "voice.err.too_long",
        VoiceError::Capture(CaptureError::Encoding) => "voice.err.encoding",
        VoiceError::Recognition(AsrError::NoSpeech) => "voice.err.no_speech",
        VoiceError::Recognition(AsrError::Provider) => "voice.err.asr_service",
        VoiceError::Recognition(AsrError::Authentication) => "voice.err.asr_auth",
        VoiceError::Recognition(AsrError::RateLimited) => "voice.err.asr_rate_limit",
        VoiceError::Recognition(AsrError::Timeout) => "voice.err.asr_timeout",
        VoiceError::Recognition(AsrError::Unavailable) => "voice.err.asr_unavailable",
        VoiceError::Recognition(AsrError::SessionClosed) => "voice.err.asr_disconnected",
        VoiceError::Recognition(
            AsrError::Policy
            | AsrError::Unsupported
            | AsrError::ModelUnavailable
            | AsrError::Configuration,
        ) => "voice.err.asr_generic",
        VoiceError::Recognition(AsrError::InvalidResponse) | VoiceError::InvalidResponse => {
            "voice.err.empty_transcript"
        }
        VoiceError::Upload(UploadError::Unauthorized)
        | VoiceError::Core(Error::Guest | Error::SessionChanged) => "voice.err.session_expired",
        VoiceError::Upload(UploadError::Transient) => "voice.err.network",
        VoiceError::Upload(
            UploadError::Rejected | UploadError::NotFound | UploadError::Conflict,
        ) => "voice.err.service_unavailable",
        VoiceError::Core(Error::Storage | Error::Busy) => "voice.err.storage_busy",
        VoiceError::Core(_) => "voice.err.generic",
    }
}

impl Voice {
    pub fn new() -> Self {
        Self {
            open_tx: stored(None),
            phase: signal(Phase::Text),
            cancel: signal(false),
            holding: signal(false),
            hold_stage: signal(false),
            finalized: signal(false),
            released_at: stored(None),
            streaming: signal(true),
            committed: signal(String::new()),
            draft: signal(String::new()),
            switching: signal(false),
            level: signal(0.0),
            dictate_target: stored(None),
            tx: stored(None),
        }
    }

    pub fn listen(self, state: Capture) {
        effect(move || {
            if !state.signed_in.get() || state.snapshot.with(|s| s.needs_login) {
                self.close();
            } else if nsh_core::element::lifecycle() != nsh_core::platform::Lifecycle::Active {
                self.finish(false);
            }
        });
        // Load saved recognition mode once the session is ready so Settings reflects it.
        effect(move || {
            if !state.ready.get() {
                return;
            }
            if let Some(session) = state.session.get() {
                let generation = state.generation();
                spawn(async move {
                    if let Ok(mode) = session.recognition_mode().await
                        && state.generation() == generation
                    {
                        self.streaming.set(mode == RecognitionMode::Streaming);
                    }
                });
            }
        });
        // Own the tasks at the window, independent of the mounted composer controls.
        let (open_tx, mut opens) = mpsc::unbounded_channel();
        self.open_tx.with(|s| *s = Some(open_tx));
        spawn(async move {
            while let Some(session) = opens.recv().await {
                if self.phase.get_untracked() != Phase::Permission {
                    continue;
                }
                let (tx, mut rx) = mpsc::unbounded_channel();
                self.tx.with(|slot| *slot = Some(tx));
                let from_hold = self.holding.get_untracked();
                let run_started = std::time::Instant::now();
                let capture_started =
                    std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
                let first_preview_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
                let result = self
                    .run(
                        state,
                        session,
                        &mut rx,
                        capture_started.clone(),
                        first_preview_ms.clone(),
                    )
                    .await;
                let base_start = capture_started
                    .lock()
                    .ok()
                    .and_then(|g| *g)
                    .unwrap_or(run_started);
                let duration_ms = base_start.elapsed().as_millis() as u64;
                let ttft = first_preview_ms.load(std::sync::atomic::Ordering::Relaxed);
                let mode = if self.streaming.get_untracked() {
                    "stream"
                } else {
                    "batch"
                };
                let release_to_draft_ms =
                    if from_hold && matches!(result, Ok(RunOutcome::Drafted(_))) && !rx.is_closed()
                    {
                        self.released_at
                            .get()
                            .map(|at| at.elapsed().as_millis() as u64)
                    } else {
                        None
                    };
                let track_voice_end = |ok: bool,
                                       cancelled: bool,
                                       stage: &str,
                                       error_code: Option<&str>,
                                       sid: Option<String>| {
                    let mut props = serde_json::json!({
                        "ok": ok,
                        "cancelled": cancelled,
                        "mode": mode,
                        "stage": stage,
                        "duration_ms": duration_ms,
                    });
                    props["hold"] = serde_json::json!(from_hold);
                    if let Some(ms) = release_to_draft_ms {
                        props["release_to_draft_ms"] = serde_json::json!(ms);
                    }
                    if ttft > 0 {
                        props["client_ttft_ms"] = serde_json::json!(ttft);
                    }
                    if let Some(code) = error_code {
                        props["error_code"] = serde_json::json!(code);
                    }
                    if let Some(id) = sid.filter(|s| !s.is_empty()) {
                        props["voice_session_id"] = serde_json::json!(id);
                    }
                    state.track("voice_session_end", props);
                };
                if rx.is_closed() {
                    track_voice_end(true, true, "cancelled", None, None);
                    continue;
                }
                match result {
                    Err(err) => {
                        let (stage, error_code) = voice_error_code(&err);
                        track_voice_end(false, false, stage, Some(error_code), None);
                        self.tx.with(|s| *s = None);
                        self.hold_stage.set(false);
                        self.finalized.set(false);
                        self.phase.set(Phase::Error(voice_error_message(&err)));
                    }
                    Ok(RunOutcome::Drafted(sid)) => {
                        track_voice_end(true, false, "done", None, sid);
                        self.close();
                        state.open_composer();
                    }
                    Ok(RunOutcome::Committed(sid)) => {
                        track_voice_end(true, false, "done", None, sid);
                        self.close();
                        state.nav.list.scroll_to_offset(px(0.), !reduce_motion());
                    }
                    Ok(RunOutcome::Dictated(sid)) => {
                        track_voice_end(true, false, "done", None, sid);
                        self.close();
                    }
                    Ok(RunOutcome::Cancelled) => {
                        track_voice_end(true, true, "cancelled", None, None);
                        self.close();
                    }
                }
            }
        });
    }

    pub fn open(self, state: Capture) {
        self.holding.set(false);
        self.hold_stage.set(false);
        self.finalized.set(false);
        self.cancel.set(false);
        self.dictate_target.with(|s| *s = None);
        self.open_inner(state);
    }

    /// Start WeChat-style hold-to-speak voice capture from a long-press on the input bar.
    pub fn open_hold(self, state: Capture) {
        self.holding.set(true);
        self.hold_stage.set(true);
        self.finalized.set(false);
        self.cancel.set(false);
        self.dictate_target.with(|s| *s = None);
        haptic(Haptic::Impact(HapticImpact::Medium));
        self.open_inner(state);
    }

    /// Lift to stop recording. A pending permission request must never become hands-free.
    pub fn release_hold(self) {
        if !self.holding.get_untracked() {
            return;
        }
        let cancelled = self.cancel.get_untracked();
        let phase = self.phase.get_untracked();
        self.holding.set(false);
        if cancelled {
            haptic(Haptic::Impact(HapticImpact::Light));
            self.finish(false);
            self.close();
            return;
        }
        match phase {
            Phase::Recording(_) => {
                self.released_at.replace(Some(std::time::Instant::now()));
                haptic(Haptic::Impact(HapticImpact::Light));
                self.finish(true);
            }
            Phase::Error(_) => {
                self.hold_stage.set(false);
            } // Keep the failure visible after the finger lifts.
            _ => {
                self.finish(false);
                self.close();
            }
        }
    }

    /// Abort a hold-to-speak gesture when the touch sequence is interrupted/cancelled by the OS.
    pub fn cancel_hold(self) {
        if !self.holding.get_untracked() {
            return;
        }
        self.holding.set(false);
        self.hold_stage.set(false);
        self.finish(false);
        self.close();
    }

    /// Open streaming voice dictation targeting an existing editor draft signal.
    pub fn open_for_draft(self, state: Capture, target: Signal<String>) {
        self.holding.set(false);
        self.hold_stage.set(false);
        self.finalized.set(false);
        self.cancel.set(false);
        self.dictate_target.with(|s| *s = Some(target));
        self.open_inner(state);
    }

    fn open_inner(self, state: Capture) {
        if !state.signed_in.get_untracked() || state.snapshot.with_untracked(|s| s.needs_login) {
            self.holding.set(false);
            self.hold_stage.set(false);
            self.cancel.set(false);
            if crate::ui::theme::is_desktop_wide() && !state.signed_in.get_untracked() {
                state.nav.login_prompt.set(Some("login.prompt.voice"));
            } else {
                state.nav.settings_open.set(true);
                state.notice.set("login.prompt.voice_notice");
            }
        } else if let (Some(session), Some(tx)) = (state.session.get(), self.open_tx.get()) {
            state.editor.field.blur();
            dismiss_keyboard();
            state.editor.compose_open.set(false);
            self.phase.set(Phase::Permission);
            let _ = tx.send(session);
        } else {
            self.holding.set(false);
            self.hold_stage.set(false);
            self.cancel.set(false);
        }
    }

    pub fn close(self) {
        self.released_at.replace(None);
        self.tx.with(|s| *s = None);
        self.dictate_target.with(|s| *s = None);
        self.phase.set(Phase::Text);
        self.holding.set(false);
        self.hold_stage.set(false);
        self.finalized.set(false);
        self.cancel.set(false);
        self.committed.set(String::new());
        self.draft.set(String::new());
        self.switching.set(false);
        self.level.set(0.0);
    }

    /// Persist real-time voice transcription preference from Settings.
    pub fn toggle_preference(self, state: Capture) {
        if self.switching.get_untracked() {
            return;
        }
        let next = !self.streaming.get_untracked();
        self.streaming.set(next);
        if let Some(session) = state.session.get() {
            self.switching.set(true);
            let mode = if next {
                RecognitionMode::Streaming
            } else {
                RecognitionMode::Batch
            };
            let generation = state.generation();
            spawn(async move {
                let result = session.set_recognition_mode(mode).await;
                if state.generation() != generation {
                    return;
                }
                if result.is_err() {
                    self.streaming.set(!next);
                }
                self.switching.set(false);
            });
        }
    }

    fn send(self, action: Action) {
        if let Some(tx) = self.tx.get() {
            let _ = tx.send(action);
        }
    }

    pub fn begin(self) {
        if self.phase.get_untracked() == Phase::Ready
            && !self.switching.get_untracked()
            && nsh_core::element::lifecycle() == nsh_core::platform::Lifecycle::Active
        {
            self.cancel.set(false);
            self.phase.set(Phase::Starting);
            self.send(Action::Start);
        }
    }

    pub fn finish(self, send: bool) {
        let phase = self.phase.get_untracked();
        if matches!(phase, Phase::Recording(_) | Phase::Starting) {
            self.send(Action::Stop(
                send && !self.cancel.get_untracked() && phase != Phase::Starting,
            ));
        }
    }

    async fn await_upload_confirmation(self, rx: &mut mpsc::UnboundedReceiver<Action>) -> bool {
        if rx.is_closed() {
            return false;
        }
        self.hold_stage.set(false);
        self.phase.set(Phase::ConfirmUpload);
        matches!(rx.recv().await, Some(Action::ConfirmUpload)) && !rx.is_closed()
    }

    pub fn confirm_upload(self) {
        if self.phase.get_untracked() == Phase::ConfirmUpload {
            self.phase.set(Phase::Uploading);
            self.send(Action::ConfirmUpload);
        }
    }

    pub fn retry(self) {
        if self.phase.get_untracked() == Phase::Retry {
            self.phase.set(Phase::Uploading);
            self.send(Action::Retry);
        }
    }

    async fn run(
        self,
        state: Capture,
        session: Session,
        rx: &mut mpsc::UnboundedReceiver<Action>,
        capture_started: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
        first_preview_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<RunOutcome, VoiceError> {
        let from_hold = self.holding.get_untracked();
        let dictate = self.dictate_target.get().is_some();
        // Pre-warm the live streaming WebSocket immediately on TouchDown / Mic-Tap so
        // TLS + upstream ASR handshakes overlap with permission, AVAudioSession, and CPAL open.
        let mut prewarm = if dictate || self.streaming.get_untracked() {
            session.prewarm_stream()
        } else {
            None
        };
        let (perm_res, mode_res) = tokio::join!(audio::permission(), async {
            if dictate {
                Ok(RecognitionMode::Streaming)
            } else {
                session.recognition_mode().await
            }
        });
        perm_res?;
        if rx.is_closed() {
            return Ok(RunOutcome::Cancelled);
        }
        let mode = mode_res?;
        if mode != RecognitionMode::Streaming {
            prewarm = None;
        }
        if rx.is_closed() {
            return Ok(RunOutcome::Cancelled);
        }
        self.streaming.set(mode == RecognitionMode::Streaming);
        // Auto-start recording immediately when the user taps the Mic orb (design spec).
        let mut auto_start = true;
        while !rx.is_closed() {
            if auto_start {
                auto_start = false;
                // Preserve a slide-to-cancel made while waiting for permission.
                self.finalized.set(false);
                self.committed.set(String::new());
                self.draft.set(String::new());
                self.phase.set(Phase::Starting);
            } else {
                self.phase.set(Phase::Ready);
                self.finalized.set(false);
                self.committed.set(String::new());
                self.draft.set(String::new());
                match rx.recv().await {
                    Some(Action::Start) => (),
                    _ => continue,
                }
            }
            // A cancel or interruption already queued before startup aborts recording.
            if rx.is_closed() || !rx.is_empty() {
                continue;
            }
            let rec_started = std::time::Instant::now();
            if let Ok(mut slot) = capture_started.lock() {
                *slot = Some(rec_started);
            }
            first_preview_ms.store(0, std::sync::atomic::Ordering::Relaxed);
            let Some(mut clip) = self
                .capture(
                    &session,
                    rx,
                    rec_started,
                    first_preview_ms.clone(),
                    prewarm.take(),
                )
                .await?
            else {
                return Ok(RunOutcome::Cancelled);
            };
            self.phase.set(Phase::Uploading);
            if let Some(target) = self.dictate_target.get() {
                if let Some(text) = clip.take_transcript().await? {
                    if rx.is_closed() {
                        return Ok(RunOutcome::Cancelled);
                    }
                    let sid = clip.voice_session_id();
                    target.update(|cur| {
                        if cur.trim().is_empty() {
                            *cur = text;
                        } else {
                            cur.push('\n');
                            cur.push_str(&text);
                        }
                    });
                    return Ok(RunOutcome::Dictated(sid));
                }
                return Err(VoiceError::InvalidResponse);
            }
            // Decouple recognition from sending: place recognized text into the composer draft
            // so the user can review/edit before explicitly tapping Send.
            if let Some(text) = clip.take_transcript().await? {
                if rx.is_closed() {
                    return Ok(RunOutcome::Cancelled);
                }
                self.finalized.set(true);
                self.committed.set(text.clone());
                self.draft.set(String::new());
                if !reduce_motion() && self.streaming.get_untracked() {
                    // Hold long enough for the 380ms left-to-right `final` ink-lock sweep plus a
                    // calm 220ms settled beat so the refined final text is unmistakably visible
                    // before handing off to the expanded composer.
                    let _ =
                        background(tokio::time::sleep(std::time::Duration::from_millis(600))).await;
                    if rx.is_closed() {
                        return Ok(RunOutcome::Cancelled);
                    }
                }
                let sid = clip.voice_session_id();
                if let Some(ref id) = sid {
                    state
                        .editor
                        .draft_voice_sessions
                        .update(|ids| ids.push(id.clone()));
                }
                let mut cur = state.editor.draft.get_untracked();
                if cur.trim().is_empty() {
                    cur = text;
                } else {
                    cur.push('\n');
                    cur.push_str(&text);
                }
                state.editor.set_text(cur);
                let snapshot_hash = Capture::hash_text(&state.editor.draft.get_untracked());
                state.editor.draft_voice_hash.replace(Some(snapshot_hash));
                return Ok(RunOutcome::Drafted(sid));
            }
            // Batch transcription creates a server record. Lifting a finger only
            // requests dictation, so require an explicit save for this fallback.
            if from_hold && !self.await_upload_confirmation(rx).await {
                return Ok(RunOutcome::Cancelled);
            }
            while !rx.is_closed() {
                self.phase.set(Phase::Uploading);
                let sid = clip.voice_session_id();
                match clip.upload().await {
                    Ok(_) => return Ok(RunOutcome::Committed(sid)),
                    Err(
                        VoiceError::Upload(UploadError::Transient)
                        | VoiceError::Core(murmur_core::Error::Busy | murmur_core::Error::Storage),
                    ) => {
                        if rx.is_closed() {
                            break;
                        }
                        self.phase.set(Phase::Retry);
                        while !matches!(rx.recv().await, None | Some(Action::Retry)) {}
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(RunOutcome::Cancelled)
    }

    async fn capture(
        self,
        session: &Session,
        rx: &mut mpsc::UnboundedReceiver<Action>,
        started: std::time::Instant,
        first_preview_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
        prewarm: Option<PrewarmedStream>,
    ) -> Result<Option<VoiceClip>, VoiceError> {
        let _audio = audio::Active::start()?;
        let mode = if self.streaming.get_untracked() {
            RecognitionMode::Streaming
        } else {
            RecognitionMode::Batch
        };
        let recording = session.record_with_prewarm(mode, prewarm).await?;
        if let Some(mut preview_rx) = recording.preview() {
            // Keep forwarding preview & final text even after `capture` returns into `Uploading`,
            // so `Preview::Final` replaces `draft` in place smoothly before the card commits.
            spawn(async move {
                while preview_rx.changed().await.is_ok() {
                    if self.phase.get_untracked() == Phase::Text {
                        break;
                    }
                    let update = preview_rx.borrow_and_update().clone();
                    let has_text = matches!(
                        &update,
                        Preview::Text(t) | Preview::Final(t) if !t.is_empty()
                    ) || matches!(
                        &update,
                        Preview::Live { committed, draft } if !committed.is_empty() || !draft.is_empty()
                    );
                    if has_text {
                        let elapsed = (started.elapsed().as_millis() as u64).max(1);
                        let _ = first_preview_ms.compare_exchange(
                            0,
                            elapsed,
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                        );
                    }
                    match update {
                        Preview::Listening | Preview::BatchFallback => {}
                        Preview::Text(text) => {
                            self.committed.set(String::new());
                            self.draft.set(text);
                        }
                        Preview::Live { committed, draft } => {
                            self.committed.set(committed);
                            self.draft.set(draft);
                        }
                        Preview::Final(text) => {
                            self.finalized.set(true);
                            self.committed.set(text);
                            self.draft.set(String::new());
                        }
                    }
                }
            });
        }
        let mut status = recording.watch_status();
        let mut level = recording.watch_level();
        let mut limit = false;
        loop {
            if rx.is_closed() {
                recording.cancel().await;
                return Ok(None);
            }
            let progress = status.borrow_and_update().clone();
            match progress {
                Status::Recording(time) => self.phase.set(Phase::Recording(time.as_secs())),
                Status::LimitReached => {
                    limit = true;
                    self.phase
                        .set(Phase::Recording(murmur_core::voice::MAX_SECONDS.into()));
                }
                Status::Failed(err) => return Err(err.into()),
            }
            tokio::select! {
                biased;
                action = rx.recv() => {
                    self.level.set(0.0);
                    if matches!(action, Some(Action::Stop(true)))
                        && nsh_core::element::lifecycle() == nsh_core::platform::Lifecycle::Active
                        && !rx.is_closed()
                    {
                        self.phase.set(Phase::Uploading);
                        return recording.stop().await.map(Some);
                    }
                    recording.cancel().await;
                    return Ok(None);
                }
                changed = level.changed() => {
                    if changed.is_ok() {
                        self.level.set(*level.borrow_and_update());
                    }
                }
                change = status.changed(), if !limit => {
                    change.map_err(|_| VoiceError::Capture(CaptureError::Interrupted))?;
                }
            }
        }
    }
}

#[cfg(target_os = "ios")]
mod audio {
    use super::{CaptureError, VoiceError};
    use objc2_avf_audio::{
        AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryRecord,
        AVAudioSessionModeDefault,
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    static MIC_PERMISSION_GRANTED: AtomicBool = AtomicBool::new(false);

    #[allow(deprecated)]
    pub async fn permission() -> Result<(), VoiceError> {
        if MIC_PERMISSION_GRANTED.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sender = Mutex::new(Some(tx));
        let callback = block2::RcBlock::new(move |allowed: objc2::runtime::Bool| {
            if let Some(tx) = sender.lock().unwrap().take() {
                let _ = tx.send(allowed.as_bool());
            }
        });
        // AVAudioSession copies the completion block and may invoke it on any queue.
        unsafe {
            AVAudioSession::sharedInstance().requestRecordPermission(&callback);
        }
        if rx.await.unwrap_or(false) {
            MIC_PERMISSION_GRANTED.store(true, Ordering::Relaxed);
            Ok(())
        } else {
            Err(VoiceError::Capture(CaptureError::Permission))
        }
    }

    pub struct Active;
    impl Active {
        pub fn start() -> Result<Self, VoiceError> {
            // Murmur owns the shared iOS audio session only during CPAL capture.
            // Enable Bluetooth HFP input (e.g. AirPods) while keeping AVAudioSessionModeDefault
            // so iOS retains full-level handheld mic DSP (eval showed raw iOS capture is optimal).
            unsafe {
                let session = AVAudioSession::sharedInstance();
                let category = AVAudioSessionCategoryRecord
                    .ok_or(VoiceError::Capture(CaptureError::Device))?;
                let configured = if let Some(mode) = AVAudioSessionModeDefault {
                    session
                        .setCategory_mode_options_error(
                            category,
                            mode,
                            AVAudioSessionCategoryOptions::AllowBluetoothHFP,
                        )
                        .is_ok()
                } else {
                    false
                };
                if !configured {
                    session
                        .setCategory_error(category)
                        .map_err(|_| VoiceError::Capture(CaptureError::Device))?;
                }
                session
                    .setActive_error(true)
                    .map_err(|_| VoiceError::Capture(CaptureError::Device))?;
            }
            Ok(Self)
        }
    }
    impl Drop for Active {
        fn drop(&mut self) {
            unsafe {
                let _ = AVAudioSession::sharedInstance().setActive_error(false);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod audio {
    use super::{CaptureError, VoiceError};
    use objc2::runtime::{AnyClass, Bool};
    use objc2::{class, msg_send};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    static MIC_PERMISSION_GRANTED: AtomicBool = AtomicBool::new(false);

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    pub async fn permission() -> Result<(), VoiceError> {
        if MIC_PERMISSION_GRANTED.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(ns_string_cls) = AnyClass::get(c"NSString") else {
            return Ok(());
        };
        // AVMediaTypeAudio = "soun"
        let media_type: *mut objc2::runtime::AnyObject =
            unsafe { msg_send![ns_string_cls, stringWithUTF8String: c"soun".as_ptr()] };
        let status: isize = unsafe {
            msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: media_type]
        };
        match status {
            3 => {
                MIC_PERMISSION_GRANTED.store(true, Ordering::Relaxed);
                Ok(())
            } // AVAuthorizationStatusAuthorized
            1 | 2 => Err(VoiceError::Capture(CaptureError::Permission)), // Restricted | Denied
            _ => {
                // AVAuthorizationStatusNotDetermined: trigger native macOS microphone prompt.
                let (tx, rx) = tokio::sync::oneshot::channel();
                let sender = Mutex::new(Some(tx));
                let callback = block2::RcBlock::new(move |allowed: Bool| {
                    if let Some(tx) = sender.lock().unwrap().take() {
                        let _ = tx.send(allowed.as_bool());
                    }
                });
                unsafe {
                    let _: () = msg_send![
                        class!(AVCaptureDevice),
                        requestAccessForMediaType: media_type,
                        completionHandler: &*callback
                    ];
                }
                if rx.await.unwrap_or(false) {
                    MIC_PERMISSION_GRANTED.store(true, Ordering::Relaxed);
                    Ok(())
                } else {
                    Err(VoiceError::Capture(CaptureError::Permission))
                }
            }
        }
    }

    pub struct Active;
    impl Active {
        pub fn start() -> Result<Self, VoiceError> {
            // macOS CoreAudio opens the default input device directly via CPAL without AVAudioSession.
            Ok(Self)
        }
    }
}

#[cfg(target_os = "android")]
mod audio {
    use super::{CaptureError, VoiceError};
    use nsh::permissions::{self, Permission};

    pub async fn permission() -> Result<(), VoiceError> {
        match permissions::request(&["android.permission.RECORD_AUDIO"]).await {
            Ok(answers) if answers.first() == Some(&Permission::Granted) => Ok(()),
            _ => Err(VoiceError::Capture(CaptureError::Permission)),
        }
    }

    pub struct Active;
    impl Active {
        pub fn start() -> Result<Self, VoiceError> {
            // Android AAudio/Oboe via CPAL uses the ndk-context initialized by NSH directly.
            Ok(Self)
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
mod audio {
    use super::{CaptureError, VoiceError};
    pub async fn permission() -> Result<(), VoiceError> {
        Err(VoiceError::Capture(CaptureError::Device))
    }
    pub struct Active;
    impl Active {
        pub fn start() -> Result<Self, VoiceError> {
            Err(VoiceError::Capture(CaptureError::Device))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::platform::{Languages, Locale};
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    fn zh_config(root: Root) -> EngineConfig {
        let mut config = EngineConfig::new(root);
        let zh = Locale::parse("zh-CN").unwrap();
        config.environment.locale = zh;
        config.environment.locale_settings.languages = Languages::one(zh);
        config
    }

    #[component]
    fn VoicePillFixture() -> impl IntoElement {
        crate::i18n::init();
        let voice = Voice::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        voice.tx.with(|s| *s = Some(tx));
        voice.streaming.set(true);
        voice.phase.set(Phase::Ready);
        spawn(async move {
            while let Some(action) = rx.recv().await {
                voice.phase.set(match action {
                    Action::Start => {
                        voice.committed.set("刚刚想到".into());
                        voice.draft.set("一件事".into());
                        Phase::Recording(62)
                    }
                    Action::Stop(false) => Phase::Ready,
                    Action::Stop(true) => Phase::Retry,
                    Action::Retry | Action::ConfirmUpload => Phase::Uploading,
                });
            }
        });
        crate::ui::voice::controls(voice)
    }

    #[test]
    fn live_mode_shows_preview_and_finish_or_cancel_works() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<VoicePillFixture>())).unwrap();
        use nsh_core::platform::ColorScheme;
        app.set_viewport(nsh_core::geometry::Size::new(px(375.), px(640.)))?;
        app.set_environment("appearance", |env| env.color_scheme = ColorScheme::Dark)?;
        app.wait_for(crate::test_ids::sel::VOICE_FINISH)?;
        let finish = app
            .screen()
            .layout(crate::test_ids::sel::VOICE_FINISH)?
            .unwrap();
        assert!(!finish.clipped && !finish.hidden);
        app.press(crate::test_ids::sel::VOICE_FINISH)?;
        app.wait_for("01:02")?;
        app.wait_for("刚刚想到一件事")?;
        app.press(crate::test_ids::sel::VOICE_FINISH)?;
        app.wait_for("重试")?;
        app.press(crate::test_ids::sel::VOICE_FINISH)?;
        app.wait_for_gone("text:重试", std::time::Duration::from_secs(2))?;
        Ok(())
    }

    #[test]
    fn cancel_button_closes_recording() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<VoicePillFixture>())).unwrap();
        app.wait_for(crate::test_ids::sel::VOICE_FINISH)?;
        app.press(crate::test_ids::sel::VOICE_FINISH)?;
        app.wait_for("01:02")?;
        app.press(crate::test_ids::sel::VOICE_CANCEL)?;
        app.wait_for_gone("text:01:02", std::time::Duration::from_secs(2))?;
        Ok(())
    }

    #[component]
    fn HoldVoiceFixture() -> impl IntoElement {
        crate::i18n::init();
        let voice = Voice::new();
        voice.streaming.set(true);
        voice.holding.set(true);
        voice.hold_stage.set(true);
        voice.phase.set(Phase::Recording(5));
        voice.committed.set("长按输入条".into());
        voice.draft.set("直接说话".into());
        view()
            .w_full()
            .gap_3()
            .child(crate::ui::voice::hold_controls(voice))
            .child(
                nsh_base::button()
                    .test_id(crate::test_ids::VOICE_TEST_TOGGLE_CANCEL)
                    .accessibility_label("切换取消")
                    .on_press(move || voice.cancel.update(|c| *c = !*c))
                    .child(text("toggle")),
            )
    }

    #[test]
    fn hold_to_speak_hud_shows_send_and_slide_up_cancel_states() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<HoldVoiceFixture>())).unwrap();
        app.set_viewport(nsh_core::geometry::Size::new(px(375.), px(640.)))?;
        app.wait_for("00:05")?;
        app.wait_for("长按输入条直接说话")?;
        app.wait_for("松开结束 · 上滑取消")?;
        app.wait_for(crate::test_ids::sel::VOICE_HUD_CANCEL_BADGE)?;
        app.press(crate::test_ids::sel::VOICE_TEST_TOGGLE_CANCEL)?;
        app.wait_for("松开取消")?;
        app.wait_for_gone("text:00:05", std::time::Duration::from_secs(2))?;
        Ok(())
    }

    #[component]
    fn HoldReleaseFixture() -> impl IntoElement {
        crate::i18n::init();
        let v = Voice::new();
        // Release before recording must drop the sender, even during permission.
        for phase in [Phase::Permission, Phase::Starting] {
            let (tx, rx) = mpsc::unbounded_channel();
            v.tx.with(|s| *s = Some(tx));
            v.phase.set(phase);
            v.holding.set(true);
            v.release_hold();
            assert!(rx.is_closed());
            assert_eq!(v.phase.get_untracked(), Phase::Text);
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        v.tx.with(|s| *s = Some(tx));
        v.phase.set(Phase::Recording(1));
        v.holding.set(true);
        v.cancel.set(true);
        v.release_hold();
        assert!(matches!(rx.try_recv(), Ok(Action::Stop(false))));
        assert!(rx.is_closed());

        let (tx, mut rx) = mpsc::unbounded_channel();
        v.tx.with(|s| *s = Some(tx));
        v.phase.set(Phase::Recording(2));
        v.holding.set(true);
        v.release_hold();
        v.release_hold();
        assert!(matches!(rx.try_recv(), Ok(Action::Stop(true))));
        assert!(rx.is_empty());
        assert!(v.released_at.get().is_some());
        let confirmed = signal(false);
        spawn(async move {
            confirmed.set(v.await_upload_confirmation(&mut rx).await);
        });
        view()
            .child(crate::ui::voice::controls(v))
            .child(when(confirmed, || text("已确认")))
    }

    #[test]
    fn release_stops_once_and_batch_save_requires_confirmation() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<HoldReleaseFixture>())).unwrap();
        app.wait_for("转写并保存为新记录？")?;
        app.press(crate::test_ids::sel::VOICE_FINISH)?;
        app.wait_for("正在识别…")?;
        app.wait_for("已确认")?;
        Ok(())
    }

    #[component]
    fn StreamingGrowthFixture() -> impl IntoElement {
        crate::i18n::init();
        let voice = Voice::new();
        voice.streaming.set(true);
        voice.phase.set(Phase::Recording(1));
        voice.committed.set("第一行先说一句".into());
        view()
            .w_full()
            .gap_3()
            .child(crate::ui::voice::controls(voice))
            .child(
                nsh_base::button()
                    .test_id(crate::test_ids::VOICE_TEST_APPEND)
                    .accessibility_label("追加更多")
                    .on_press(move || {
                        voice.committed.set(
                            "第一行先说一句，然后继续说第二行很长很长的话，接着第三行也继续往后面流式输出很多很多文字看看高度会不会长高。".into(),
                        );
                    })
                    .child(text("more")),
            )
    }

    #[test]
    fn streaming_transcript_grows_beyond_first_line() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<StreamingGrowthFixture>())).unwrap();
        app.set_viewport(nsh_core::geometry::Size::new(px(375.), px(640.)))?;
        app.wait_for("第一行先说一句")?;
        let before = app
            .screen()
            .layout(crate::test_ids::sel::VOICE_FINISH)?
            .unwrap();
        app.press(crate::test_ids::sel::VOICE_TEST_APPEND)?;
        app.wait_for("第一行先说一句，然后继续说第二行很长很长的话，接着第三行也继续往后面流式输出很多很多文字看看高度会不会长高。")?;
        let after = app
            .screen()
            .layout(crate::test_ids::sel::VOICE_FINISH)?
            .unwrap();
        assert!(
            after.bounds.origin.y > before.bounds.origin.y,
            "expected unified stage to grow vertically: before={:?} after={:?}",
            before.bounds.origin,
            after.bounds.origin
        );
        Ok(())
    }

    #[component]
    fn RapidStreamingFixture() -> impl IntoElement {
        crate::i18n::init();
        let voice = Voice::new();
        voice.streaming.set(true);
        voice.holding.set(true);
        voice.hold_stage.set(true);
        voice.phase.set(Phase::Recording(0));
        // Simulate real-world ASR: rapid draft partials + 1s timer ticks + mid-stream final promotion!
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            voice.draft.set("今天".into());
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            voice.phase.set(Phase::Recording(1));
            voice.draft.set("今天天气真不错".into());
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            voice.committed.set("今天天气真不错，".into());
            voice.draft.set("我们出去散步吧".into());
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            voice.phase.set(Phase::Recording(2));
        });
        view()
            .w_full()
            .child(crate::ui::voice::hold_controls(voice))
    }

    #[test]
    fn rapid_streaming_partials_and_phase_ticks_never_stall() -> Result<(), String> {
        let mut app = Headless::start(zh_config(Root::of::<RapidStreamingFixture>())).unwrap();
        app.set_viewport(nsh_core::geometry::Size::new(px(375.), px(640.)))?;
        app.wait_for("今天天气真不错，我们出去散步吧")?;
        Ok(())
    }
}
