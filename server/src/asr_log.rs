//! ASR audio backflow & training data flywheel logging (`asr_utterances`).
use super::*;
use chrono::Utc;

/// Returns `false` when the client explicitly opts out of voice data backflow via
/// `X-Murmur-Backflow: 0` (anonymous timing telemetry still runs; raw audio and
/// transcripts are neither persisted to `asr_utterances` nor uploaded to COS).
pub(crate) fn backflow_enabled(headers: &HeaderMap) -> bool {
    !headers
        .get("x-murmur-backflow")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
}

pub(crate) struct UtteranceRecord {
    pub id: String,
    pub account_id: String,
    pub fragment_id: Option<String>,
    pub audio_codec: String,
    pub audio_ext: String,
    pub content_type: String,
    pub sample_rate: i32,
    pub duration_ms: i32,
    pub entry_mode: &'static str,
    pub streaming_model: String,
    pub streaming_text: Option<String>,
    pub batch_model: String,
    pub batch_text: Option<String>,
    pub segments: V,
    pub metrics: V,
    pub initial_text: String,
    pub final_text: Option<String>,
    pub was_edited: Option<bool>,
    pub cer: Option<f64>,
    pub outcome: &'static str,
}

/// Wraps raw 16-bit signed little-endian mono PCM into a standard 44-byte WAV container
/// so backflowed streaming audio is directly playable and consumable by ASR training pipelines.
pub(crate) fn wav_from_pcm16(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_len = pcm.len().min(u32::MAX as usize - 36) as u32;
    let riff_len = 36 + data_len;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // Mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // Block align
    out.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&pcm[..data_len as usize]);
    out
}

/// Character Error Rate (Levenshtein distance / reference length) between initial ASR text
/// and user-edited final text. Returns `0.0` when identical.
pub(crate) fn character_error_rate(initial: &str, final_text: &str) -> f64 {
    let a: Vec<char> = initial.trim().chars().collect();
    let b: Vec<char> = final_text.trim().chars().collect();
    if a == b {
        return 0.0;
    }
    if b.is_empty() {
        return if a.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()] as f64 / b.len() as f64
}

/// Persists the `asr_utterances` row immediately (so subsequent `POST /fragments` linking
/// never races with object storage upload) and then asynchronously uploads the audio bytes
/// to Tencent COS / Aliyun OSS and updates `audio_object_key`.
pub(crate) async fn record_and_backflow(app: App, rec: UtteranceRecord, audio_bytes: Vec<u8>) {
    let audio_len = audio_bytes.len().min(i32::MAX as usize) as i32;
    let now = Utc::now();
    let submitted_at = (rec.outcome == "submitted").then_some(now);
    let res = sqlx::query(
        "INSERT INTO asr_utterances (
            id, account_id, fragment_id,
            audio_object_key, audio_codec, sample_rate, duration_ms, audio_bytes,
            entry_mode, streaming_model, streaming_text, batch_model, batch_text, segments, metrics,
            initial_text, final_text, was_edited, cer, outcome, multi_clip,
            created_at, submitted_at
        ) VALUES (
            $1, $2, $3,
            '', $4, $5, $6, $7,
            $8, $9, $10, $11, $12, $13, $14,
            $15, $16, $17, $18, $19, FALSE,
            $20, $21
        ) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&rec.id)
    .bind(&rec.account_id)
    .bind(&rec.fragment_id)
    .bind(&rec.audio_codec)
    .bind(rec.sample_rate)
    .bind(rec.duration_ms)
    .bind(audio_len)
    .bind(rec.entry_mode)
    .bind(&rec.streaming_model)
    .bind(&rec.streaming_text)
    .bind(&rec.batch_model)
    .bind(&rec.batch_text)
    .bind(sqlx::types::Json(&rec.segments))
    .bind(sqlx::types::Json(&rec.metrics))
    .bind(&rec.initial_text)
    .bind(&rec.final_text)
    .bind(rec.was_edited)
    .bind(rec.cer)
    .bind(rec.outcome)
    .bind(now)
    .bind(submitted_at)
    .execute(&app.db)
    .await;
    if let Err(err) = res {
        tracing::error!(utterance_id = %rec.id, error = %err, "asr_utterance_insert_failed");
        return;
    }

    let Some(storage) = app.storage.clone() else {
        return;
    };
    if audio_bytes.is_empty() {
        return;
    }
    let db = app.db.clone();
    let id = rec.id;
    let account_id = rec.account_id;
    let ext = rec.audio_ext;
    let content_type = rec.content_type;
    tokio::spawn(async move {
        let upload_start = std::time::Instant::now();
        let key = storage.object_key("audio", &account_id, &id, &ext);
        match storage.put_object(&key, audio_bytes, &content_type).await {
            Ok(()) => {
                let cos_upload_ms = upload_start.elapsed().as_millis() as i64;
                tracing::info!(
                    utterance_id = %id,
                    object_key = %key,
                    cos_upload_ms,
                    "asr_audio_backflow_uploaded"
                );
                if let Err(err) = sqlx::query(
                    "UPDATE asr_utterances
                     SET audio_object_key = $1,
                         metrics = metrics || jsonb_build_object('cos_upload_ms', $2)
                     WHERE id = $3",
                )
                .bind(&key)
                .bind(cos_upload_ms)
                .bind(&id)
                .execute(&db)
                .await
                {
                    tracing::error!(
                        utterance_id = %id,
                        error = %err,
                        "asr_utterance_audio_key_update_failed"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    utterance_id = %id,
                    error = %err,
                    "asr_audio_backflow_upload_failed"
                );
            }
        }
    });
}

/// Links one or more `voice_session_ids` to a newly created fragment, computing `was_edited`,
/// `cer`, and `multi_clip` for ASR training data curation.
pub(crate) async fn link_submitted(
    db: &mut PgConnection,
    account_id: &str,
    fragment_id: &str,
    voice_session_ids: &[String],
    final_text: &str,
) {
    if voice_session_ids.is_empty() {
        return;
    }
    let multi_clip = voice_session_ids.len() > 1;
    let now = Utc::now();
    for session_id in voice_session_ids {
        let initial: Option<String> = sqlx::query_scalar(
            "SELECT initial_text FROM asr_utterances WHERE id = $1 AND account_id = $2",
        )
        .bind(session_id)
        .bind(account_id)
        .fetch_optional(&mut *db)
        .await
        .ok()
        .flatten();
        let Some(initial) = initial else {
            continue;
        };
        let was_edited = initial.trim() != final_text.trim();
        let cer = character_error_rate(&initial, final_text);
        let _ = sqlx::query(
            "UPDATE asr_utterances
             SET fragment_id = $1, final_text = $2, was_edited = $3, cer = $4,
                 outcome = 'submitted', multi_clip = $5, submitted_at = $6
             WHERE id = $7 AND account_id = $8",
        )
        .bind(fragment_id)
        .bind(final_text)
        .bind(was_edited)
        .bind(cer)
        .bind(multi_clip)
        .bind(now)
        .bind(session_id)
        .bind(account_id)
        .execute(&mut *db)
        .await;
    }
}

/// Captures post-save edits made later in Record Detail for any utterance linked to `fragment_id`.
pub(crate) async fn record_post_save_edit(
    db: &mut PgConnection,
    account_id: &str,
    fragment_id: &str,
    post_save_text: &str,
) {
    let _ = sqlx::query(
        "UPDATE asr_utterances
         SET post_save_text = $1
         WHERE account_id = $2 AND fragment_id = $3",
    )
    .bind(post_save_text)
    .bind(account_id)
    .bind(fragment_id)
    .execute(&mut *db)
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cer_measures_character_edits_accurately() {
        assert_eq!(
            character_error_rate("今天去公园散步", "今天去公园散步"),
            0.0
        );
        // 1 substitution out of 7 chars
        let cer = character_error_rate("今天去公圆散步", "今天去公园散步");
        assert!((cer - 1.0 / 7.0).abs() < 1e-6);
    }

    #[test]
    fn wav_header_wraps_pcm16_cleanly() {
        let pcm = vec![0u8; 3200];
        let wav = wav_from_pcm16(&pcm, 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 3200);
    }

    #[test]
    fn backflow_header_honors_opt_out() {
        let mut h = HeaderMap::new();
        assert!(backflow_enabled(&h));
        h.insert("x-murmur-backflow", "1".parse().unwrap());
        assert!(backflow_enabled(&h));
        for val in ["0", "false", "OFF", "no"] {
            h.insert("x-murmur-backflow", val.parse().unwrap());
            assert!(!backflow_enabled(&h), "expected opt-out for {val}");
        }
    }
}
