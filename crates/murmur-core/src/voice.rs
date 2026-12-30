//! Authenticated, in-memory voice capture. The host grants microphone access
//! and configures its audio session before calling start_recording.
use galac_voice::{AsrEngine, Audio, Format, Language, Mode, Policy, Request, capture};
pub use galac_voice::{AsrError, CaptureError};
pub use galac_voice::{MAX_SECONDS, SAMPLE_RATE, capture::Status};

use crate::{Error, Remote, Session, UploadError, store};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Debug, thiserror::Error, Eq, PartialEq)]
pub enum VoiceError {
    #[error(transparent)]
    Core(#[from] Error),
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    Recognition(#[from] galac_voice::AsrError),
    #[error("voice upload failed: {0:?}")]
    Upload(UploadError),
    #[error("invalid transcription response")]
    InvalidResponse,
}

/// The session gates recording and binds the resulting clip to its owner.
pub struct Recording {
    session: Session,
    inner: capture::Recording,
    live: Option<Live>,
    level: watch::Receiver<f32>,
}

impl Recording {
    pub fn watch_status(&self) -> watch::Receiver<Status> {
        self.inner.watch_status()
    }

    /// Real-time normalized microphone loudness in `0.0..=1.0` computed from live PCM frames.
    pub fn watch_level(&self) -> watch::Receiver<f32> {
        self.level.clone()
    }

    pub fn preview(&self) -> Option<watch::Receiver<Preview>> {
        self.live.as_ref().map(|live| live.preview.clone())
    }

    pub async fn cancel(self) {
        drop(self.live);
        self.inner.cancel().await;
    }

    pub async fn stop(self) -> Result<VoiceClip, VoiceError> {
        let wav = self.inner.stop().await;
        self.session.check_voice()?;
        let mut clip = VoiceClip::new(self.session, wav?);
        clip.live = self.live;
        Ok(clip)
    }
}

/// Pre-warmed live transcription stream opened before microphone hardware initialization
/// completes, overlapping client->server WS TLS and server->upstream ASR handshakes with
/// local audio session startup. Dropping it cancels the stream cleanly without leaking.
pub struct PrewarmedStream {
    live: Live,
    tap: Tap,
}

impl Session {
    fn check_voice(&self) -> Result<(), VoiceError> {
        let view = self.updates.borrow();
        if view.closed {
            return Err(Error::SessionChanged.into());
        }
        if self.account.is_none() {
            return Err(Error::Guest.into());
        }
        if view.needs_login {
            return Err(VoiceError::Upload(UploadError::Unauthorized));
        }
        Ok(())
    }

    /// Preference is local to the current account on this device and defaults to streaming.
    pub async fn recognition_mode(&self) -> Result<RecognitionMode, Error> {
        self.update(move |state| {
            let mut stmt = state
                .db
                .prepare("SELECT mode FROM voice_mode WHERE owner=?")?;
            let mut rows = stmt.query([&state.owner])?;
            let mode = match rows.next()? {
                Some(row) if row.get::<_, String>(0)? == "batch" => RecognitionMode::Batch,
                _ => RecognitionMode::Streaming,
            };
            Ok(mode)
        })
        .await
    }

    pub async fn set_recognition_mode(&self, mode: RecognitionMode) -> Result<(), Error> {
        if self.account.is_none() {
            return Err(Error::Guest);
        }
        self.update(move |state| {
            let value = match mode {
                RecognitionMode::Streaming => "streaming",
                RecognitionMode::Batch => "batch",
            };
            state.db.execute(
                "INSERT INTO voice_mode(owner, mode) VALUES (?, ?)
                 ON CONFLICT(owner) DO UPDATE SET mode = excluded.mode",
                [state.owner.as_str(), value],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn start_recording(&self) -> Result<Recording, VoiceError> {
        self.record(RecognitionMode::Batch).await
    }

    /// Begins opening the live streaming ASR WebSocket immediately so network handshakes
    /// overlap with OS permission checks, `AVAudioSession::setActive`, and microphone open.
    pub fn prewarm_stream(&self) -> Option<PrewarmedStream> {
        if self.check_voice().is_err() {
            return None;
        }
        let (live, tap) = Live::start(self.clone());
        Some(PrewarmedStream { live, tap })
    }

    pub async fn record(&self, mode: RecognitionMode) -> Result<Recording, VoiceError> {
        self.record_with_prewarm(mode, None).await
    }

    pub async fn record_with_prewarm(
        &self,
        mode: RecognitionMode,
        prewarm: Option<PrewarmedStream>,
    ) -> Result<Recording, VoiceError> {
        self.check_voice()?;
        let permit = self
            .mic
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy)?;
        let owner = self.clone();
        let (live, mut live_tap) = match mode {
            RecognitionMode::Batch => {
                drop(prewarm);
                (None, None)
            }
            RecognitionMode::Streaming => match prewarm {
                Some(warm) => (Some(warm.live), Some(warm.tap)),
                None => {
                    let (live, tap) = Live::start(self.clone());
                    (Some(live), Some(tap))
                }
            },
        };
        let (level_tx, level_rx) = watch::channel(0.0_f32);
        let tap: Tap = Box::new(move |samples: &[i16]| {
            let _ = level_tx.send_replace(pcm_level(samples));
            if let Some(inner_tap) = live_tap.as_mut() {
                inner_tap(samples);
            }
        });
        let active = move || {
            // The worker must hold the permit until the microphone is released.
            let _guard = &permit;
            owner.check_voice().is_ok()
        };
        // macOS/desktop bare CPAL capture runs 8-10 dB quieter than iOS handheld mics;
        // galac-voice software AGC lifts quiet/whispered speech without regressing normal clips.
        // iOS hardware mic gain is already well-leveled (eval showed software AGC regressed CER).
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let inner = capture::start_with_pcm(active, Some(tap)).await;
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let inner =
            capture::start_with_agc(active, Some(tap), galac_voice::AgcConfig::default()).await;
        self.check_voice()?;
        Ok(Recording {
            session: self.clone(),
            inner: inner?,
            live,
            level: level_rx,
        })
    }

    /// Accept mono PCM from hosts that already own the microphone.
    pub async fn voice_from_pcm(
        &self,
        samples: Vec<i16>,
        rate: u32,
    ) -> Result<VoiceClip, VoiceError> {
        self.check_voice()?;
        let wav = tokio::task::spawn_blocking(move || {
            galac_voice::encode_pcm(Zeroizing::new(samples), rate)
        })
        .await
        .map_err(|_| CaptureError::Encoding)??;
        self.check_voice()?;
        Ok(VoiceClip::new(self.clone(), wav))
    }
}

/// Bound to the originating session. A manual retry reuses the exact same
/// bytes and key. Drop to discard the clip without writing audio to disk.
pub struct VoiceClip {
    session: Session,
    key: Uuid,
    wav: Arc<Zeroizing<Vec<u8>>>,
    receipt: Option<String>,
    live: Option<Live>,
    transcript: Option<String>,
    voice_session_id: Option<String>,
}

impl VoiceClip {
    fn new(session: Session, wav: Zeroizing<Vec<u8>>) -> Self {
        Self {
            session,
            key: Uuid::new_v4(),
            wav: Arc::new(wav),
            receipt: None,
            live: None,
            transcript: None,
            voice_session_id: None,
        }
    }

    /// Server-assigned `voice_session_id` for the completed live streaming clip, if any.
    pub fn voice_session_id(&self) -> Option<String> {
        self.voice_session_id.clone()
    }

    /// Consume the clip locally. No upload, timeline write or automatic cloud fallback.
    pub async fn transcribe_local(
        self,
        engine: &dyn AsrEngine,
        language: &str,
    ) -> Result<String, VoiceError> {
        self.session.check_voice()?;
        let result = galac_voice::transcribe(
            engine,
            Request {
                audio: Audio {
                    bytes: &self.wav,
                    format: Format::Wav,
                },
                language: Language::new(language)?,
                policy: Policy::LocalOnly,
                mode: Mode::Batch,
            },
        )
        .await;
        self.session.check_voice()?;
        Ok(result?)
    }

    /// Resolves the live streaming transcript without creating a new fragment,
    /// for dictating directly into an existing note editor. A missing or blank
    /// transcript leaves the audio available for batch upload.
    pub async fn take_transcript(&mut self) -> Result<Option<String>, VoiceError> {
        self.session.check_voice()?;
        if let Some(live) = self.live.take() {
            let sid = live.session_id.clone();
            self.transcript = live.finish().await;
            self.voice_session_id = sid.lock().ok().and_then(|mut s| s.take());
            self.session.check_voice()?;
        }
        let text = self
            .transcript
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if text.is_some() {
            self.wav = Arc::default();
        }
        Ok(text)
    }

    /// Resolves the live streaming transcript and, when present, commits it locally
    /// to SQLite immediately (`input_type = "voice"`) so the timeline updates without
    /// waiting for synchronous server LLM enrichment. Returns `Ok(None)` when batch
    /// audio upload (`upload()`) is still required.
    pub async fn commit_transcript(&mut self) -> Result<Option<Uuid>, VoiceError> {
        self.session.check_voice()?;
        if let Some(live) = self.live.take() {
            self.transcript = live.finish().await;
            self.session.check_voice()?;
        }
        let Some(text) = self
            .transcript
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        let key = self.key;
        self.session
            .update(move |s| {
                s.write(|tx, owner| store::insert_with_type(tx, owner, key, &text, "voice"))
            })
            .await?;
        self.wav = Arc::default();
        Ok(Some(key))
    }

    /// Returns the remote fragment ID after committing the transcript locally.
    pub async fn upload(&mut self) -> Result<String, VoiceError> {
        self.session.check_voice()?;
        if let Some(id) = &self.receipt {
            return Ok(id.clone());
        }
        // Resolve once. An ambiguous HTTP failure must retry the same payload and key.
        if let Some(live) = self.live.take() {
            self.transcript = live.finish().await;
            self.session.check_voice()?;
        }
        let (reply, rx) = oneshot::channel();
        self.session
            .voice
            .try_send(Upload {
                key: self.key,
                transcript: self.transcript.clone(),
                wav: self.wav.clone(),
                reply,
            })
            .map_err(|err| match err {
                tokio::sync::mpsc::error::TrySendError::Full(_) => Error::Busy,
                tokio::sync::mpsc::error::TrySendError::Closed(_) => Error::SessionChanged,
            })?;
        let id = rx.await.map_err(|_| Error::SessionChanged)??;
        self.receipt = Some(id.clone());
        self.wav = Arc::default();
        Ok(id)
    }
}

pub(crate) struct Upload {
    transcript: Option<String>,
    key: Uuid,
    wav: Arc<Zeroizing<Vec<u8>>>,
    reply: oneshot::Sender<Result<String, VoiceError>>,
}

impl Upload {
    pub async fn run(self, session: &Session, remote: &dyn Remote) {
        if self.reply.is_closed() {
            return;
        }
        let result = self.send(session, remote).await;
        let _ = self.reply.send(result);
    }

    async fn send(&self, session: &Session, remote: &dyn Remote) -> Result<String, VoiceError> {
        let result = match &self.transcript {
            Some(text) => remote.save_transcript(self.key, text).await,
            None => remote.upload_voice(self.key, &self.wav).await,
        };
        let item = match result {
            Ok(item) => item,
            Err(error) => {
                if error == UploadError::Unauthorized {
                    session
                        .update(|s| {
                            s.publish(|v| v.needs_login = true);
                            Ok(())
                        })
                        .await?;
                }
                return Err(VoiceError::Upload(error));
            }
        };
        if item.input_type != "voice"
            || item.fragment.id.is_empty()
            || item.content.trim().is_empty()
        {
            return Err(VoiceError::InvalidResponse);
        }
        let id = item.fragment.id.clone();
        session
            .update(move |s| {
                s.cache_changed(&item.fragment.id);
                s.write(|tx, owner| store::merge_snapshot(tx, owner, item, false))
            })
            .await?;
        Ok(id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecognitionMode {
    #[default]
    Batch,
    Streaming,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    Listening,
    Text(String),
    Live { committed: String, draft: String },
    Final(String),
    BatchFallback,
}

pub struct StreamInput {
    pub frames: mpsc::Receiver<Zeroizing<Vec<u8>>>,
    pub preview: watch::Sender<Preview>,
    pub session_id: Arc<std::sync::Mutex<Option<String>>>,
}

type Tap = Box<dyn FnMut(&[i16]) + Send>;

/// Compute normalized microphone loudness (`0.0..=1.0`) from mono PCM16 samples using dBFS scaling.
fn pcm_level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s) / f64::from(i16::MAX);
            v * v
        })
        .sum();
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    if rms <= 1e-4 {
        return 0.0;
    }
    let db = 20.0 * rms.log10();
    ((db + 52.0) / 46.0).clamp(0.0, 1.0)
}
struct Live {
    preview: watch::Receiver<Preview>,
    session_id: Arc<std::sync::Mutex<Option<String>>>,
    task: tokio::task::JoinHandle<Option<String>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Live {
    fn start(session: Session) -> (Self, Tap) {
        let (preview, updates) = watch::channel(Preview::Listening);
        let session_id = Arc::new(std::sync::Mutex::new(None));
        // Hold ~10s of live PCM frames so cold-start WS handshakes + 1 upstream retry
        // never overflow into BatchFallback.
        let (tx, frames) = mpsc::channel(512);
        let (overflow, failed) = oneshot::channel();
        let mut overflow = Some(overflow);
        // Never block capture. A single lost frame invalidates the entire live result.
        let tap = Box::new(move |samples: &[i16]| {
            if overflow.is_none() || tx.is_closed() {
                return;
            }
            let bytes = Zeroizing::new(samples.iter().flat_map(|s| s.to_le_bytes()).collect());
            if tx.try_send(bytes).is_err()
                && let Some(signal) = overflow.take()
            {
                let _ = signal.send(());
            }
        });
        let mut timeline = session.updates.clone();
        let session_id_for_task = session_id.clone();
        let task = tokio::spawn(async move {
            let run = async {
                let remote = session.remote.as_ref()?.upgrade()?;
                remote
                    .stream_voice(StreamInput {
                        frames,
                        preview: preview.clone(),
                        session_id: session_id_for_task,
                    })
                    .await
            };
            let result = tokio::select! {
                biased;
                _ = timeline.wait_for(|t| t.closed || t.needs_login) => return None,
                Ok(()) = failed => None,
                result = run => result.filter(|s| !s.trim().is_empty()),
            };
            if result.is_none() {
                preview.send_replace(Preview::BatchFallback);
            }
            result
        });
        (
            Self {
                preview: updates,
                session_id,
                task,
            },
            tap,
        )
    }

    async fn finish(mut self) -> Option<String> {
        tokio::time::timeout(std::time::Duration::from_secs(8), &mut self.task)
            .await
            .ok()?
            .ok()?
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scheduling;
