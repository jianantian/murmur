//! Transcription only. The client explicitly commits the final text via POST /fragments.
use super::*;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use galac_voice::{EventKind, Format, Language, Policy, StreamRequest, StreamSession, transport};
use indexmap::IndexMap;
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
    let mut response = ws
        .max_frame_size(FRAME_LIMIT)
        .max_message_size(FRAME_LIMIT)
        .on_upgrade(move |mut socket| async move {
            let Some(engine) = app.model.streaming.as_deref() else {
                return;
            };
            let request = StreamRequest {
                format: Format::Pcm16Le,
                language: Language::new("zh").unwrap(),
                policy: Policy::CloudOnly,
            };
            let connect_start = std::time::Instant::now();
            let mut session = match timeout(
                Duration::from_secs(8),
                galac_voice::transcribe_stream(engine, request),
            )
            .await
            {
                Ok(Ok(session)) => session,
                Ok(Err(err)) => {
                    tracing::error!(error = %err, "asr_stream_upstream_start_failed");
                    return;
                }
                Err(_) => {
                    tracing::warn!("asr_stream_upstream_start_timeout");
                    return;
                }
            };
            let upstream_connect_ms = connect_start.elapsed().as_millis() as u64;
            let limit = app.voice_max.min(220 * 16000 * 2);
            if !matches!(
                timeout(
                    Duration::from_secs(240),
                    relay(
                        &app,
                        &account_id,
                        &mut socket,
                        &mut *session,
                        limit,
                        opus,
                        allow_backflow,
                        upstream_connect_ms,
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

#[derive(Default)]
struct Segment {
    /// Latest streaming (partial) output observed for this segment before finalization.
    partial: Option<String>,
    /// Finalized (non-streaming replacement) output for this segment.
    final_text: Option<String>,
    committed: bool,
}

impl Segment {
    fn current(&self) -> &str {
        self.final_text
            .as_deref()
            .or(self.partial.as_deref())
            .unwrap_or("")
    }
}

#[derive(Default)]
struct Transcript {
    parts: IndexMap<String, Segment>,
    anonymous: usize,
}

impl Transcript {
    fn update(&mut self, id: Option<String>, text: String, committed: bool) {
        let key = match id {
            Some(id) => format!("id:{id}"),
            None => {
                let key = self.anonymous.to_string();
                if committed {
                    self.anonymous += 1;
                }
                key
            }
        };
        let part = self.parts.entry(key).or_default();
        if !part.committed {
            if committed {
                part.final_text = Some(text);
                part.committed = true;
            } else {
                part.partial = Some(text);
            }
        }
    }

    /// Returns `(full, committed, draft)` so clients can anchor finalized clauses and
    /// style only the active trailing revision softly without layout jumps.
    fn snapshot(&self) -> (String, String, String) {
        let mut full = String::new();
        let mut committed = String::new();
        let mut draft = String::new();
        for seg in self.parts.values() {
            let text = seg.current();
            full.push_str(text);
            if seg.committed {
                committed.push_str(text);
            } else {
                draft.push_str(text);
            }
        }
        (full, committed, draft)
    }

    /// Final transcript once upstream finishes. Accepts trailing partial text if upstream
    /// closed cleanly without emitting a redundant final event for the last clause.
    fn complete(&self) -> Option<String> {
        let text: String = self.parts.values().map(Segment::current).collect();
        (!text.trim().is_empty()).then_some(text)
    }

    /// Concatenated streaming (`Partial`) outputs across all segments, falling back to
    /// `final_text` only when a segment arrived directly as `Final`.
    fn streaming_summary(&self) -> String {
        self.parts
            .values()
            .map(|s| {
                s.partial
                    .as_deref()
                    .or(s.final_text.as_deref())
                    .unwrap_or("")
            })
            .collect()
    }

    /// Structured per-segment comparison between streaming (`partial`) and finalized (`final`).
    fn segments_json(&self) -> V {
        V::Array(
            self.parts
                .values()
                .map(|s| {
                    json!({
                        "partial": s.partial,
                        "final": s.final_text,
                        "committed": s.committed,
                    })
                })
                .collect(),
        )
    }
}

struct StreamTiming {
    upstream_connect_ms: u64,
    first_audio_at: Option<std::time::Instant>,
    first_token_at: Option<std::time::Instant>,
    finish_at: Option<std::time::Instant>,
    started_at: std::time::Instant,
    frames: u64,
    partial_events: u64,
    final_events: u64,
    opus: bool,
}

impl StreamTiming {
    fn to_json(&self) -> V {
        let ttft_ms = match (self.first_audio_at, self.first_token_at) {
            (Some(a), Some(t)) if t >= a => Some(t.duration_since(a).as_millis() as u64),
            _ => None,
        };
        let finalize_ms = self.finish_at.map(|f| f.elapsed().as_millis() as u64);
        let total_ms = self.started_at.elapsed().as_millis() as u64;
        json!({
            "upstream_connect_ms": self.upstream_connect_ms,
            "ttft_ms": ttft_ms,
            "finalize_ms": finalize_ms,
            "total_ms": total_ms,
            "frames": self.frames,
            "partial_events": self.partial_events,
            "final_events": self.final_events,
            "opus": self.opus,
        })
    }
}

#[allow(clippy::too_many_arguments)]
async fn relay(
    app: &App,
    account_id: &str,
    socket: &mut WebSocket,
    session: &mut dyn StreamSession,
    limit: usize,
    opus: bool,
    allow_backflow: bool,
    upstream_connect_ms: u64,
) -> Option<()> {
    let mut decoder = if opus {
        Some(transport::Decoder::new().ok()?)
    } else {
        None
    };
    let mut transcript = Transcript::default();
    let mut last_sent = (String::new(), String::new());
    let mut pcm_buf: Vec<u8> = Vec::new();
    let mut received = 0;
    let mut finishing = false;
    let mut upstream_done = false;
    let voice_session_id = id();
    let mut timing = StreamTiming {
        upstream_connect_ms,
        first_audio_at: None,
        first_token_at: None,
        finish_at: None,
        started_at: std::time::Instant::now(),
        frames: 0,
        partial_events: 0,
        final_events: 0,
        opus,
    };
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
    tracing::info!(
        voice_session_id = %voice_session_id,
        audio_ms = duration_ms,
        upstream_connect_ms = timing.upstream_connect_ms,
        ttft_ms = metrics["ttft_ms"].as_u64(),
        finalize_ms = metrics["finalize_ms"].as_u64(),
        total_ms = metrics["total_ms"].as_u64(),
        frames = timing.frames,
        partial_events = timing.partial_events,
        final_events = timing.final_events,
        opus = timing.opus,
        backflow = allow_backflow,
        "asr_stream_completed"
    );
    if !allow_backflow {
        return;
    }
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
        streaming_model: env("ASR_STREAMING_MODEL", "qwen-audio-3.1-asr-flash-streaming"),
        streaming_text: Some(transcript.streaming_summary()),
        batch_model: env("ASR_STREAMING_MODEL", "qwen-audio-3.1-asr-flash-streaming"),
        batch_text: Some(final_text.to_owned()),
        segments: transcript.segments_json(),
        metrics,
        initial_text: final_text.to_owned(),
        final_text: None,
        was_edited: None,
        cer: None,
        outcome: "pending",
    };
    asr_log::record_and_backflow(app.clone(), rec, wav).await;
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
}
