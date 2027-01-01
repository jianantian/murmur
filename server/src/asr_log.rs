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

/// Extracts an allowlisted client platform label from `X-Murmur-Platform` for
/// platform-separated ASR observability (`ios` / `macos` / `android` / `linux` / `windows`).
pub(crate) fn client_platform(headers: &HeaderMap) -> &'static str {
    match headers
        .get("x-murmur-platform")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("ios") => "ios",
        Some("macos") => "macos",
        Some("android") => "android",
        Some("linux") => "linux",
        Some("windows") => "windows",
        _ => "unknown",
    }
}

/// Computes audio duration in milliseconds from a RIFF/WAVE header. Returns `0` for
/// non-WAV or malformed payloads.
pub(crate) fn wav_duration_ms(wav: &[u8]) -> i32 {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return 0;
    }
    let mut pos = 12usize;
    let mut byte_rate: Option<u32> = None;
    let mut data_len: Option<u32> = None;
    while pos + 8 <= wav.len() {
        let tag = &wav[pos..pos + 4];
        let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]);
        let payload_start = pos + 8;
        if tag == b"fmt " && payload_start + 12 <= wav.len() {
            byte_rate = Some(u32::from_le_bytes([
                wav[payload_start + 8],
                wav[payload_start + 9],
                wav[payload_start + 10],
                wav[payload_start + 11],
            ]));
        } else if tag == b"data" {
            let available = wav.len().saturating_sub(payload_start) as u32;
            data_len = Some(size.min(available));
            break;
        }
        let step = (size as usize).saturating_add(size as usize & 1);
        match payload_start.checked_add(step) {
            Some(next) if next > pos => pos = next,
            _ => break,
        }
    }
    match (byte_rate, data_len) {
        (Some(rate), Some(len)) if rate > 0 => {
            ((u64::from(len) * 1000) / u64::from(rate)).min(i32::MAX as u64) as i32
        }
        _ => 0,
    }
}

/// Per-account ASR personalization: top recent entities as DashScope inline hotwords
/// (up to 50 terms) and a concise recent-fragment context snippet.
#[derive(Clone, Default)]
pub(crate) struct AsrPersonalization {
    pub hotwords: Vec<(String, i64)>,
    pub context: Option<String>,
}

const PERSONALIZATION_CACHE_TTL: Duration = Duration::from_secs(300);
const PERSONALIZATION_CACHE_MAX_ACCOUNTS: usize = 2048;

struct CachedPersonalization {
    value: AsrPersonalization,
    hotword_weight: i64,
    context_enabled: bool,
    loaded_at: std::time::Instant,
}

/// Bounded in-memory TTL cache for per-account ASR hotwords and recent context so
/// streaming startup hits memory in ~0ms instead of querying Postgres on every utterance.
#[derive(Default)]
pub(crate) struct PersonalizationCache {
    entries: std::sync::RwLock<HashMap<String, CachedPersonalization>>,
}

impl PersonalizationCache {
    pub(crate) fn get(
        &self,
        account_id: &str,
        hotword_weight: i64,
        context_enabled: bool,
    ) -> Option<AsrPersonalization> {
        let guard = self.entries.read().ok()?;
        let entry = guard.get(account_id)?;
        if entry.loaded_at.elapsed() <= PERSONALIZATION_CACHE_TTL
            && entry.hotword_weight == hotword_weight
            && entry.context_enabled == context_enabled
        {
            Some(entry.value.clone())
        } else {
            None
        }
    }

    pub(crate) fn insert(
        &self,
        account_id: &str,
        hotword_weight: i64,
        context_enabled: bool,
        value: AsrPersonalization,
    ) {
        let Ok(mut guard) = self.entries.write() else {
            return;
        };
        if guard.len() >= PERSONALIZATION_CACHE_MAX_ACCOUNTS && !guard.contains_key(account_id) {
            guard.retain(|_, v| v.loaded_at.elapsed() <= PERSONALIZATION_CACHE_TTL);
            if guard.len() >= PERSONALIZATION_CACHE_MAX_ACCOUNTS
                && let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.loaded_at)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            account_id.to_owned(),
            CachedPersonalization {
                value,
                hotword_weight,
                context_enabled,
                loaded_at: std::time::Instant::now(),
            },
        );
    }

    pub(crate) fn invalidate(&self, account_id: &str) {
        if let Ok(mut guard) = self.entries.write() {
            guard.remove(account_id);
        }
    }
}

/// Loads bounded per-account hotwords and recent context with a strict 250ms budget.
/// Checks the in-memory `PersonalizationCache` first (~0ms hit) and fails open on DB error.
pub(crate) async fn load_personalization(
    app: &App,
    account_id: &str,
    hotword_weight: i64,
    context_enabled: bool,
) -> (AsrPersonalization, bool) {
    if hotword_weight <= 0 && !context_enabled {
        return (AsrPersonalization::default(), false);
    }
    if let Some(cached) = app
        .asr_cache
        .get(account_id, hotword_weight, context_enabled)
    {
        return (cached, true);
    }
    let query = tokio::time::timeout(
        Duration::from_millis(250),
        sqlx::query_as::<_, (String, String, sqlx::types::Json<V>)>(
            "SELECT title, content, entities
             FROM fragments
             WHERE account_id = $1
             ORDER BY created_at DESC, id DESC
             LIMIT 80",
        )
        .bind(account_id)
        .fetch_all(&app.db),
    )
    .await;
    let Ok(Ok(rows)) = query else {
        return (AsrPersonalization::default(), false);
    };
    let value = build_personalization(&rows, hotword_weight, context_enabled);
    app.asr_cache
        .insert(account_id, hotword_weight, context_enabled, value.clone());
    (value, false)
}

fn build_personalization(
    rows: &[(String, String, sqlx::types::Json<V>)],
    hotword_weight: i64,
    context_enabled: bool,
) -> AsrPersonalization {
    use std::collections::HashMap;
    let mut scores: HashMap<String, (String, u64)> = HashMap::new();
    let mut context_parts: Vec<String> = Vec::new();
    let mut context_chars = 0usize;

    for (idx, (title, content, entities)) in rows.iter().enumerate() {
        if hotword_weight > 0
            && let Some(items) = entities.0.as_array()
        {
            let recency_bonus = 80u64.saturating_sub(idx as u64) / 20;
            for item in items {
                let raw = item
                    .as_str()
                    .or_else(|| item.get("name").and_then(V::as_str))
                    .unwrap_or_default()
                    .trim();
                let len = raw.chars().count();
                if !(2..=32).contains(&len) {
                    continue;
                }
                let key = raw.to_ascii_lowercase();
                let entry = scores.entry(key).or_insert_with(|| (raw.to_owned(), 0));
                entry.1 = entry.1.saturating_add(2 + recency_bonus);
            }
        }
        if context_enabled && context_parts.len() < 4 && context_chars < 380 {
            let trimmed_title = title.trim();
            let trimmed_content = content.trim();
            let snippet = if !trimmed_title.is_empty() {
                trimmed_title.to_owned()
            } else if !trimmed_content.is_empty() {
                trimmed_content.chars().take(80).collect()
            } else {
                String::new()
            };
            if !snippet.is_empty() {
                context_chars += snippet.chars().count() + 1;
                context_parts.push(snippet);
            }
        }
    }

    let mut ranked: Vec<(String, u64)> = scores.into_values().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let hotwords = if hotword_weight > 0 {
        ranked
            .into_iter()
            .take(50)
            .map(|(term, _)| (term, hotword_weight))
            .collect()
    } else {
        Vec::new()
    };

    let context = if context_enabled && !context_parts.is_empty() {
        Some(format!("近期记录主题：{}", context_parts.join("；")))
    } else {
        None
    };

    AsrPersonalization { hotwords, context }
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
    let res = tokio::time::timeout(
        Duration::from_millis(500),
        sqlx::query(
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
        .execute(&app.db),
    )
    .await;
    match res {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            tracing::error!(utterance_id = %rec.id, error = %err, "asr_utterance_insert_failed");
            return;
        }
        Err(_) => {
            // Fail open so transient DB stalls never push streaming finalization past the client timeout.
            tracing::warn!(utterance_id = %rec.id, "asr_utterance_insert_timeout");
            return;
        }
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

    #[test]
    fn platform_header_allowlists_known_values() {
        let mut h = HeaderMap::new();
        assert_eq!(client_platform(&h), "unknown");
        for (raw, expected) in [
            ("iOS", "ios"),
            ("macos", "macos"),
            ("Android", "android"),
            ("evil\ninjection", "unknown"),
        ] {
            if let Ok(val) = raw.parse() {
                h.insert("x-murmur-platform", val);
                assert_eq!(client_platform(&h), expected);
            }
        }
    }

    #[test]
    fn wav_duration_parses_generated_pcm16_wav() {
        let wav = wav_from_pcm16(&vec![0u8; 32_000], 16_000);
        assert_eq!(wav_duration_ms(&wav), 1000);
        assert_eq!(wav_duration_ms(b"not-a-wav"), 0);
    }

    #[test]
    fn personalization_ranks_entities_and_caps_at_fifty() {
        let rows = vec![
            (
                "语音链路优化".into(),
                "把 Murmur 迁到 galac-voice".into(),
                sqlx::types::Json(json!(["Murmur", "galac-voice", "a"])),
            ),
            (
                "".into(),
                "继续排查 Murmur 评测框架问题".into(),
                sqlx::types::Json(json!(["murmur", "Orchest"])),
            ),
        ];
        let p = build_personalization(&rows, 50, true);
        assert_eq!(p.hotwords[0], ("Murmur".into(), 50));
        assert_eq!(p.hotwords.len(), 3);
        assert!(p.context.as_deref().unwrap().contains("语音链路优化"));

        let cache = PersonalizationCache::default();
        assert!(cache.get("acct-1", 50, true).is_none());
        cache.insert("acct-1", 50, true, p.clone());
        let hit = cache.get("acct-1", 50, true).unwrap();
        assert_eq!(hit.hotwords, p.hotwords);
        assert!(cache.get("acct-1", 5, true).is_none());
        cache.invalidate("acct-1");
        assert!(cache.get("acct-1", 50, true).is_none());
    }
}
