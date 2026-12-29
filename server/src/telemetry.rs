//! Lightweight client telemetry ingestion endpoint (`POST /api/v1/telemetry/events`).
//!
//! Validates batched events from iOS/macOS clients, applies a bounded per-key rate
//! limit, optionally attaches the authenticated `user_id`, and emits structured
//! `tracing::info!` JSON events to stdout (`target = "murmur_server::client_telemetry"`,
//! `event_source = "client"`) for unified Tencent Cloud CLS dashboards & alerting.

use super::*;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_EVENTS_PER_BATCH: usize = 100;
const MAX_EVENT_NAME_LEN: usize = 64;
const MAX_ID_LEN: usize = 64;
const MAX_SHORT_LEN: usize = 32;
const MAX_PROPS_BYTES: usize = 2048;

const RATE_WINDOW: Duration = Duration::from_secs(60);
const RATE_MAX_REQUESTS: u32 = 60;
const RATE_MAX_KEYS: usize = 4096;

#[derive(Default)]
pub(super) struct RateLimiter {
    buckets: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    pub(super) fn allow(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() > RATE_MAX_KEYS {
            guard.retain(|_, (start, _)| now.duration_since(*start) < RATE_WINDOW);
        }
        let entry = guard.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= RATE_WINDOW {
            *entry = (now, 1);
            true
        } else if entry.1 < RATE_MAX_REQUESTS {
            entry.1 += 1;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Deserialize)]
struct DeviceInfo {
    #[serde(default)]
    install_id: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    os_version: String,
    #[serde(default)]
    locale: String,
}

#[derive(Debug, Deserialize)]
struct ClientEvent {
    event: String,
    ts_ms: i64,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    props: V,
}

#[derive(Debug, Deserialize)]
struct TelemetryBatch {
    device: DeviceInfo,
    events: Vec<ClientEvent>,
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/telemetry/events", post(ingest))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
}

fn valid_event_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_EVENT_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn clip(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len {
        return s;
    }
    let mut end = max_len;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn rate_key(headers: &HeaderMap, user_id: Option<&str>, install_id: &str) -> String {
    if let Some(uid) = user_id {
        return format!("u:{uid}");
    }
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
    {
        if !install_id.is_empty() {
            return format!("ip:{ip}:{}", clip(install_id, MAX_ID_LEN));
        }
        return format!("ip:{ip}");
    }
    if !install_id.is_empty() {
        return format!("d:{}", clip(install_id, MAX_ID_LEN));
    }
    "anon".to_owned()
}

async fn ingest(
    State(app): State<App>,
    headers: HeaderMap,
    Json(batch): Json<TelemetryBatch>,
) -> Result<(StatusCode, Json<V>)> {
    if batch.events.len() > MAX_EVENTS_PER_BATCH {
        return Err(detail(422, "Too many telemetry events in a single batch"));
    }

    let user_id = app.auth.optional_account(&headers).await;
    let key = rate_key(&headers, user_id.as_deref(), &batch.device.install_id);
    if !app.telemetry_limiter.allow(&key) {
        return Err(detail(429, "Telemetry rate limit exceeded"));
    }

    let install_id = clip(batch.device.install_id.trim(), MAX_ID_LEN);
    let platform = clip(batch.device.platform.trim(), MAX_SHORT_LEN);
    let app_version = clip(batch.device.app_version.trim(), MAX_SHORT_LEN);
    let os_version = clip(batch.device.os_version.trim(), MAX_ID_LEN);
    let locale = clip(batch.device.locale.trim(), MAX_SHORT_LEN);
    let uid = user_id.as_deref().unwrap_or("");

    let mut accepted = 0usize;
    let mut rejected = 0usize;

    for ev in &batch.events {
        if !valid_event_name(&ev.event) {
            rejected += 1;
            continue;
        }
        let props_value = match &ev.props {
            V::Null => json!({}),
            V::Object(_) => ev.props.clone(),
            _ => {
                rejected += 1;
                continue;
            }
        };
        let props_json = match serde_json::to_string(&props_value) {
            Ok(s) if s.len() <= MAX_PROPS_BYTES => s,
            _ => {
                rejected += 1;
                continue;
            }
        };
        let session_id = clip(ev.session_id.trim(), MAX_ID_LEN);
        let obj = props_value.as_object();
        let prop_ok = obj.and_then(|m| m.get("ok")).and_then(V::as_bool);
        let prop_stage = obj
            .and_then(|m| m.get("stage"))
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| clip(s, MAX_SHORT_LEN));
        let prop_error_code = obj
            .and_then(|m| m.get("error_code"))
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| clip(s, MAX_ID_LEN));
        let prop_duration_ms = obj.and_then(|m| m.get("duration_ms")).and_then(V::as_u64);
        let prop_latency_ms = obj.and_then(|m| m.get("latency_ms")).and_then(V::as_u64);
        let prop_client_ttft_ms = obj
            .and_then(|m| m.get("client_ttft_ms"))
            .and_then(V::as_u64)
            .filter(|&v| v > 0);
        let prop_voice_session_id = obj
            .and_then(|m| m.get("voice_session_id"))
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| clip(s, MAX_ID_LEN));
        tracing::info!(
            target: "murmur_server::client_telemetry",
            event_source = "client",
            event = %ev.event,
            ts_ms = ev.ts_ms,
            session_id = %session_id,
            install_id = %install_id,
            platform = %platform,
            app_version = %app_version,
            os_version = %os_version,
            locale = %locale,
            user_id = %uid,
            ok = prop_ok,
            stage = prop_stage,
            error_code = prop_error_code,
            duration_ms = prop_duration_ms,
            latency_ms = prop_latency_ms,
            client_ttft_ms = prop_client_ttft_ms,
            voice_session_id = prop_voice_session_id,
            props = %props_json,
            "client_event"
        );
        accepted += 1;
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": accepted, "rejected": rejected })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_event_names() {
        assert!(valid_event_name("voice_session_end"));
        assert!(valid_event_name("app_launch"));
        assert!(valid_event_name("v2_sync_01"));
        assert!(!valid_event_name(""));
        assert!(!valid_event_name("VoiceSession"));
        assert!(!valid_event_name("voice-session"));
        assert!(!valid_event_name("voice session"));
        assert!(!valid_event_name(&"a".repeat(65)));
    }

    #[test]
    fn rate_limiter_enforces_window_cap() {
        let limiter = RateLimiter::default();
        for _ in 0..RATE_MAX_REQUESTS {
            assert!(limiter.allow("u:test"));
        }
        assert!(!limiter.allow("u:test"));
        assert!(limiter.allow("u:other"));
    }

    #[test]
    fn clip_respects_utf8_boundaries() {
        assert_eq!(clip("hello", 10), "hello");
        assert_eq!(clip("你好世界", 4), "你");
        assert_eq!(clip("你好世界", 6), "你好");
    }
}
