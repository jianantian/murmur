//! Transcription only. The client explicitly commits the final text via POST /fragments.
use super::*;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use galac_voice::{EventKind, Format, StreamSession, transport};
use std::collections::HashSet;
use tokio::time::timeout;

pub(super) const PATH: &str = "/fragments/voice/stream";
const FRAME_LIMIT: usize = 16_384;

pub(super) async fn open(
    State(app): State<App>,
    Extension(Account(account_id)): User,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    if app.model.streaming.is_none() {
        return Err(detail(503, "Streaming ASR unavailable"));
    }
    let opus = headers
        .get("x-murmur-audio")
        .is_some_and(|v| v == transport::CODEC);
    let allow_backflow = asr_log::backflow_enabled(&headers);
    let platform = asr_log::client_platform(&headers);
    let mut response = ws
        .max_frame_size(FRAME_LIMIT)
        .max_message_size(FRAME_LIMIT)
        .on_upgrade(move |mut socket| async move {
            let mut decoder = if opus {
                let Ok(d) = transport::Decoder::new() else {
                    return;
                };
                Some(d)
            } else {
                None
            };
            let pers_start = std::time::Instant::now();
            let (personalization, cache_hit) = asr_log::load_personalization(
                &app,
                &account_id,
                app.model.hotword_weight(),
                app.model.context_enabled(),
            )
            .await;
            let personalization_ms = pers_start.elapsed().as_millis() as u64;
            let limit = app.voice_max.min(220 * 16000 * 2);

            // Connect upstream concurrently while draining any early client audio frames
            // (and cancelling immediately if the client disconnects during prewarm).
            let connect_start = std::time::Instant::now();
            let open_fut = timeout(
                Duration::from_secs(8),
                app.model.open_stream(
                    Format::Pcm16Le,
                    &personalization.hotwords,
                    personalization.context.as_deref(),
                ),
            );
            tokio::pin!(open_fut);

            let mut pre_frames: Vec<Vec<u8>> = Vec::new();
            let mut pre_received: usize = 0;
            let mut pre_finishing = false;
            let mut first_audio_at: Option<std::time::Instant> = None;

            let mut session = loop {
                tokio::select! {
                    biased;
                    res = &mut open_fut => {
                        match res {
                            Ok(Ok(session)) => break session,
                            Ok(Err(err)) => {
                                tracing::error!(error = %err, platform, "asr_stream_upstream_start_failed");
                                return;
                            }
                            Err(_) => {
                                tracing::warn!(platform, "asr_stream_upstream_start_timeout");
                                return;
                            }
                        }
                    }
                    incoming = socket.recv() => {
                        match incoming {
                            Some(Ok(Message::Binary(bytes))) if !pre_finishing && !bytes.is_empty() => {
                                let pcm = if let Some(codec) = &mut decoder {
                                    let Ok(decoded) = codec.decode(&bytes) else {
                                        return;
                                    };
                                    decoded.to_vec()
                                } else {
                                    bytes.to_vec()
                                };
                                pre_received += pcm.len();
                                if pre_received > limit || !pcm.len().is_multiple_of(2) || pre_frames.len() >= 256 {
                                    return;
                                }
                                if first_audio_at.is_none() {
                                    first_audio_at = Some(std::time::Instant::now());
                                }
                                pre_frames.push(pcm);
                            }
                            Some(Ok(Message::Text(t))) if t == "finish" && !pre_finishing && pre_received > 0 => {
                                pre_finishing = true;
                            }
                            Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                            _ => return,
                        }
                    }
                }
            };
            let upstream_connect_ms = connect_start.elapsed().as_millis() as u64;
            let prewarmed = first_audio_at.is_none();
            if !matches!(
                timeout(
                    Duration::from_secs(240),
                    relay(
                        &app,
                        &account_id,
                        &mut socket,
                        &mut *session,
                        decoder,
                        pre_frames,
                        pre_received,
                        pre_finishing,
                        first_audio_at,
                        limit,
                        opus,
                        allow_backflow,
                        platform,
                        personalization_ms,
                        cache_hit,
                        upstream_connect_ms,
                        prewarmed,
                        personalization.hotwords.len(),
                        personalization.context.is_some(),
                    )
                )
                .await,
                Ok(Some(()))
            ) {
                session.cancel();
            }
        });
    if opus {
        response.headers_mut().insert(
            "x-murmur-audio",
            axum::http::HeaderValue::from_static(transport::CODEC),
        );
    }
    Ok(response)
}

struct CommittedSegment {
    /// Latest streaming (partial) output observed right before this segment committed.
    partial: Option<String>,
    /// Finalized output for this segment.
    final_text: String,
}

#[derive(Default)]
struct Transcript {
    committed: Vec<CommittedSegment>,
    committed_ids: HashSet<String>,
    /// Single in-flight revisable hypothesis tail. Providers such as DashScope
    /// `qwen-audio-3.1-asr-flash-streaming` revise `sentence.begin_time` (and thus
    /// `segment_id`) mid-sentence, so keeping only one active draft prevents stale
    /// earlier partials from being concatenated ahead of the finalized sentence.
    active_partial: Option<String>,
}

impl Transcript {
    fn update(&mut self, id: Option<String>, text: String, committed: bool) {
        if let Some(ref seg_id) = id
            && self.committed_ids.contains(seg_id)
        {
            return;
        }
        if committed {
            if let Some(seg_id) = id {
                self.committed_ids.insert(seg_id);
            }
            let partial = self.active_partial.take();
            self.committed.push(CommittedSegment {
                partial,
                final_text: text,
            });
        } else {
            self.active_partial = Some(text);
        }
    }

    /// Returns `(full, committed, draft)` so clients can anchor finalized clauses and
    /// style only the active trailing revision softly without layout jumps.
    fn snapshot(&self) -> (String, String, String) {
        let mut committed = String::new();
        for seg in &self.committed {
            committed.push_str(&seg.final_text);
        }
        let draft = self.active_partial.clone().unwrap_or_default();
        let mut full = String::with_capacity(committed.len() + draft.len());
        full.push_str(&committed);
        full.push_str(&draft);
        (full, committed, draft)
    }

    /// Final transcript once upstream finishes. Accepts trailing partial text if upstream
    /// closed cleanly without emitting a redundant final event for the last clause.
    fn complete(&self) -> Option<String> {
        let (full, _, _) = self.snapshot();
        (!full.trim().is_empty()).then_some(full)
    }

    /// Concatenated streaming (`Partial`) outputs across all segments, falling back to
    /// `final_text` only when a segment arrived directly as `Final`.
    fn streaming_summary(&self) -> String {
        let mut out = String::new();
        for seg in &self.committed {
            out.push_str(seg.partial.as_deref().unwrap_or(&seg.final_text));
        }
        if let Some(draft) = &self.active_partial {
            out.push_str(draft);
        }
        out
    }

    /// Structured per-segment comparison between streaming (`partial`) and finalized (`final`).
    fn segments_json(&self) -> V {
        let mut items: Vec<V> = self
            .committed
            .iter()
            .map(|s| {
                json!({
                    "partial": s.partial,
                    "final": s.final_text,
                    "committed": true,
                })
            })
            .collect();
        if let Some(draft) = &self.active_partial {
            items.push(json!({
                "partial": draft,
                "final": V::Null,
                "committed": false,
            }));
        }
        V::Array(items)
    }
}

struct StreamTiming {
    platform: &'static str,
    personalization_ms: u64,
    personalization_cache_hit: bool,
    upstream_connect_ms: u64,
    prewarmed: bool,
    first_audio_at: Option<std::time::Instant>,
    first_token_at: Option<std::time::Instant>,
    finish_at: Option<std::time::Instant>,
    upstream_finished_at: Option<std::time::Instant>,
    started_at: std::time::Instant,
    frames: u64,
    partial_events: u64,
    final_events: u64,
    opus: bool,
    hotword_count: usize,
    has_context: bool,
}

impl StreamTiming {
    fn to_json(&self) -> V {
        let ttft_ms = match (self.first_audio_at, self.first_token_at) {
            (Some(a), Some(t)) if t >= a => Some(t.duration_since(a).as_millis() as u64),
            _ => None,
        };
        let finalize_ms = match (self.finish_at, self.upstream_finished_at) {
            (Some(f), Some(done)) => Some(done.saturating_duration_since(f).as_millis() as u64),
            (Some(f), None) => Some(f.elapsed().as_millis() as u64),
            _ => None,
        };
        let total_ms = self.started_at.elapsed().as_millis() as u64;
        json!({
            "platform": self.platform,
            "personalization_ms": self.personalization_ms,
            "personalization_cache_hit": self.personalization_cache_hit,
            "upstream_connect_ms": self.upstream_connect_ms,
            "prewarmed": self.prewarmed,
            "ttft_ms": ttft_ms,
            "finalize_ms": finalize_ms,
            "total_ms": total_ms,
            "frames": self.frames,
            "partial_events": self.partial_events,
            "final_events": self.final_events,
            "opus": self.opus,
            "hotword_count": self.hotword_count,
            "has_context": self.has_context,
        })
    }
}

#[allow(clippy::too_many_arguments)]
async fn relay(
    app: &App,
    account_id: &str,
    socket: &mut WebSocket,
    session: &mut dyn StreamSession,
    mut decoder: Option<transport::Decoder>,
    pre_frames: Vec<Vec<u8>>,
    pre_received: usize,
    pre_finishing: bool,
    first_audio_at: Option<std::time::Instant>,
    limit: usize,
    opus: bool,
    allow_backflow: bool,
    platform: &'static str,
    personalization_ms: u64,
    personalization_cache_hit: bool,
    upstream_connect_ms: u64,
    prewarmed: bool,
    hotword_count: usize,
    has_context: bool,
) -> Option<()> {
    let mut transcript = Transcript::default();
    let mut last_sent = (String::new(), String::new());
    let mut pcm_buf: Vec<u8> = Vec::new();
    let mut received = pre_received;
    let mut finishing = pre_finishing;
    let mut upstream_done = false;
    let voice_session_id = id();
    let mut timing = StreamTiming {
        platform,
        personalization_ms,
        personalization_cache_hit,
        upstream_connect_ms,
        prewarmed,
        first_audio_at,
        first_token_at: None,
        finish_at: pre_finishing.then(std::time::Instant::now),
        upstream_finished_at: None,
        started_at: std::time::Instant::now(),
        frames: 0,
        partial_events: 0,
        final_events: 0,
        opus,
        hotword_count,
        has_context,
    };
    for pcm in pre_frames {
        timing.frames += 1;
        if allow_backflow {
            pcm_buf.extend_from_slice(&pcm);
        }
        if let Err(err) = session.push(&pcm).await {
            tracing::warn!(voice_session_id = %voice_session_id, error = %err, "asr_stream_upstream_push_failed");
            return None;
        }
    }
    if finishing {
        session.finish_input();
    }
    loop {
        let message = tokio::select! {
            incoming = socket.recv() => {
                match incoming?.ok()? {
                    Message::Binary(bytes) if !finishing && !bytes.is_empty() => {
                        let decoded;
                        let pcm = if let Some(codec) = &mut decoder {
                            decoded = codec.decode(&bytes).ok()?;
                            decoded.as_slice()
                        } else {
                            bytes.as_ref()
                        };
                        received += pcm.len();
                        if received > limit || !pcm.len().is_multiple_of(2) {
                            return None;
                        }
                        if timing.first_audio_at.is_none() {
                            timing.first_audio_at = Some(std::time::Instant::now());
                        }
                        timing.frames += 1;
                        if allow_backflow {
                            pcm_buf.extend_from_slice(pcm);
                        }
                        if !upstream_done && let Err(err) = session.push(pcm).await {
                            tracing::warn!(voice_session_id = %voice_session_id, error = %err, "asr_stream_upstream_push_failed");
                            return None;
                        }
                    }
                    Message::Text(t) if t == "finish" && !finishing && received > 0 => {
                        finishing = true;
                        timing.finish_at = Some(std::time::Instant::now());
                        if upstream_done {
                            let final_text = transcript.complete()?;
                            persist_stream_utterance(
                                app,
                                account_id,
                                &voice_session_id,
                                &transcript,
                                &final_text,
                                &pcm_buf,
                                received,
                                allow_backflow,
                                &timing,
                            )
                            .await;
                            socket
                                .send(Message::Text(
                                    json!({
                                        "final": final_text,
                                        "voice_session_id": voice_session_id,
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await
                                .ok()?;
                            return Some(());
                        }
                        session.finish_input();
                    }
                    Message::Ping(_) | Message::Pong(_) => (),
                    _ => return None,
                }
                continue;
            }
            event = session.next_event(), if !upstream_done => {
                let kind = event?.kind;
                let committed = matches!(kind, EventKind::Final { .. });
                match kind {
                    EventKind::Partial { segment, text } | EventKind::Final { segment, text } => {
                        if committed {
                            timing.final_events += 1;
                        } else {
                            timing.partial_events += 1;
                        }
                        if timing.first_token_at.is_none() && !text.trim().is_empty() {
                            timing.first_token_at = Some(std::time::Instant::now());
                        }
                        transcript.update(segment, text, committed);
                        let (full, locked, tail) = transcript.snapshot();
                        if last_sent.0 == locked && last_sent.1 == tail {
                            continue;
                        }
                        last_sent = (locked.clone(), tail.clone());
                        json!({
                            "preview": full,
                            "committed": locked,
                            "draft": tail,
                        })
                    }
                    EventKind::Finished => {
                        upstream_done = true;
                        timing.upstream_finished_at = Some(std::time::Instant::now());
                        if finishing {
                            let final_text = transcript.complete()?;
                            persist_stream_utterance(
                                app,
                                account_id,
                                &voice_session_id,
                                &transcript,
                                &final_text,
                                &pcm_buf,
                                received,
                                allow_backflow,
                                &timing,
                            )
                            .await;
                            json!({
                                "final": final_text,
                                "voice_session_id": voice_session_id,
                            })
                        } else {
                            // Upstream VAD finished before client tapped finish; hold the
                            // finalized transcript until the client sends "finish".
                            continue;
                        }
                    }
                    EventKind::Failed(err) => {
                        tracing::error!(voice_session_id = %voice_session_id, error = %err, "asr_stream_upstream_failed");
                        return None;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(12)) => return None,
        };
        socket
            .send(Message::Text(message.to_string().into()))
            .await
            .ok()?;
        if message.get("final").is_some() {
            return Some(());
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn persist_stream_utterance(
    app: &App,
    account_id: &str,
    voice_session_id: &str,
    transcript: &Transcript,
    final_text: &str,
    pcm_buf: &[u8],
    received_bytes: usize,
    allow_backflow: bool,
    timing: &StreamTiming,
) {
    let duration_ms = ((received_bytes as u64) * 1000 / (16_000 * 2)).min(i32::MAX as u64) as i32;
    let metrics = timing.to_json();
    let streaming_model = app.model.streaming_model().to_owned();
    let persist_ms = if allow_backflow {
        let persist_start = std::time::Instant::now();
        let wav = asr_log::wav_from_pcm16(pcm_buf, 16_000);
        let rec = asr_log::UtteranceRecord {
            id: voice_session_id.to_owned(),
            account_id: account_id.to_owned(),
            fragment_id: None,
            audio_codec: "wav".into(),
            audio_ext: "wav".into(),
            content_type: "audio/wav".into(),
            sample_rate: 16_000,
            duration_ms,
            entry_mode: "streaming",
            streaming_model: streaming_model.clone(),
            streaming_text: Some(transcript.streaming_summary()),
            batch_model: streaming_model.clone(),
            batch_text: Some(final_text.to_owned()),
            segments: transcript.segments_json(),
            metrics: metrics.clone(),
            initial_text: final_text.to_owned(),
            final_text: None,
            was_edited: None,
            cer: None,
            outcome: "pending",
        };
        asr_log::record_and_backflow(app.clone(), rec, wav).await;
        Some(persist_start.elapsed().as_millis() as u64)
    } else {
        None
    };
    tracing::info!(
        voice_session_id = %voice_session_id,
        platform = timing.platform,
        model = %streaming_model,
        audio_ms = duration_ms,
        personalization_ms = timing.personalization_ms,
        personalization_cache_hit = timing.personalization_cache_hit,
        upstream_connect_ms = timing.upstream_connect_ms,
        prewarmed = timing.prewarmed,
        ttft_ms = metrics["ttft_ms"].as_u64(),
        finalize_ms = metrics["finalize_ms"].as_u64(),
        persist_ms = persist_ms,
        total_ms = metrics["total_ms"].as_u64(),
        frames = timing.frames,
        partial_events = timing.partial_events,
        final_events = timing.final_events,
        opus = timing.opus,
        hotword_count = timing.hotword_count,
        has_context = timing.has_context,
        backflow = allow_backflow,
        "asr_stream_completed"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_splits_committed_and_draft_without_truncating() {
        let mut t = Transcript::default();
        let a = Some("a".to_owned());
        t.update(a.clone(), "您".into(), false);
        assert_eq!(t.snapshot(), ("您".into(), "".into(), "您".into()));
        t.update(a.clone(), "你好，".into(), true);
        t.update(a, "重复".into(), true);
        t.update(None, "今天".into(), false);
        assert_eq!(
            t.snapshot(),
            ("你好，今天".into(), "你好，".into(), "今天".into())
        );
        // Complete preserves trailing partial text if upstream finished cleanly.
        assert_eq!(t.complete().as_deref(), Some("你好，今天"));
        t.update(None, "今天天气不错。".into(), true);
        assert_eq!(
            t.snapshot(),
            (
                "你好，今天天气不错。".into(),
                "你好，今天天气不错。".into(),
                "".into()
            )
        );
        assert_eq!(t.complete().as_deref(), Some("你好，今天天气不错。"));
        assert_eq!(t.streaming_summary(), "您今天");
        let segs = t.segments_json();
        assert_eq!(segs.as_array().map(Vec::len), Some(2));
        assert_eq!(segs[0]["partial"], "您");
        assert_eq!(segs[0]["final"], "你好，");
    }

    #[test]
    fn drifting_dashscope_begin_time_replaces_active_draft_without_duplicating() {
        let mut t = Transcript::default();
        // Mirrors real DashScope qwen-audio-3.1-asr-flash-streaming events where begin_time
        // shifts mid-sentence (seg0 -> seg80 -> seg120 -> seg160 -> seg120 final).
        t.update(Some("seg0".into()), "周末".into(), false);
        t.update(Some("seg80".into()), "周末约了".into(), false);
        t.update(Some("seg120".into()), "周末约了林医生".into(), false);
        t.update(Some("seg160".into()), "周末约了林医生复查".into(), false);
        assert_eq!(
            t.snapshot(),
            (
                "周末约了林医生复查".into(),
                "".into(),
                "周末约了林医生复查".into()
            )
        );
        t.update(
            Some("seg120".into()),
            "周末约了林医生复查牙齿。".into(),
            true,
        );
        // Late duplicate for already-committed seg120 must be ignored.
        t.update(Some("seg120".into()), "重复".into(), true);
        // Next sentence starts cleanly with its own drifting begin_time.
        t.update(Some("seg3200".into()), "如果".into(), false);
        t.update(Some("seg3240".into()), "如果周六下雨。".into(), true);
        assert_eq!(
            t.complete().as_deref(),
            Some("周末约了林医生复查牙齿。如果周六下雨。")
        );
        assert_eq!(t.streaming_summary(), "周末约了林医生复查如果");
    }
}
