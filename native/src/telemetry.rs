//! Native client telemetry wrapper, panic hook, and background flush loop.
//!
//! Strictly enforces privacy boundaries: never include note content, search
//! queries, voice transcripts, or credentials in telemetry `props`.

use murmur_core::telemetry::{DeviceMeta, TelemetryClient};
use nsh_core::platform::Os;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::Once,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static PANIC_HOOK_ONCE: Once = Once::new();

#[derive(Serialize, Deserialize)]
struct PanicRecord {
    ts_ms: i64,
    message: String,
    location: String,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn clip(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn install_panic_hook(panic_path: PathBuf) {
    PANIC_HOOK_ONCE.call_once(move || {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "panic".to_owned()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let rec = PanicRecord {
                ts_ms: now_ms(),
                message: clip(&msg, 256),
                location: clip(&location, 128),
            };
            if let Ok(json) = serde_json::to_string(&rec) {
                let _ = std::fs::write(&panic_path, json);
            }
            prev(info);
        }));
    });
}

#[derive(Clone, Default)]
pub struct Telemetry {
    client: Option<TelemetryClient>,
}

impl Telemetry {
    pub fn open(dir: PathBuf, local_only: bool) -> Self {
        if local_only {
            return Self { client: None };
        }
        let _ = std::fs::create_dir_all(&dir);
        let panic_path = dir.join("last_panic.json");
        install_panic_hook(panic_path.clone());

        let platform = match os() {
            Os::Ios => "ios",
            Os::MacOs => "macos",
            Os::Android => "android",
            Os::Windows => "windows",
            Os::Linux => "linux",
            _ => "unknown",
        };
        let meta = DeviceMeta {
            platform: platform.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            os_version: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            locale: locale().language().to_owned(),
        };
        let api_origin = option_env!("MURMUR_API_ORIGIN").unwrap_or(murmur_core::auth::ONLINE_API);
        let client = TelemetryClient::open(dir.join("telemetry.sqlite3"), api_origin, meta).ok();

        if let Some(ref c) = client
            && let Ok(raw) = std::fs::read_to_string(&panic_path)
        {
            let _ = std::fs::remove_file(&panic_path);
            if let Ok(rec) = serde_json::from_str::<PanicRecord>(&raw) {
                c.record_with_ts(
                    "app_panic",
                    rec.ts_ms,
                    serde_json::json!({
                        "message": rec.message,
                        "location": rec.location,
                    }),
                );
            }
        }

        Self { client }
    }

    pub fn record(&self, event: &str, props: serde_json::Value) {
        if let Some(ref c) = self.client {
            c.record(event, props);
        }
    }

    pub fn notify_flush(&self) {
        if let Some(ref c) = self.client {
            c.notify_flush();
        }
    }

    pub fn client(&self) -> Option<TelemetryClient> {
        self.client.clone()
    }

    /// Run background periodic & threshold-driven flushing with exponential backoff (30s -> 60s -> 120s).
    pub async fn run_flusher(self) {
        let Some(client) = self.client else {
            return;
        };
        tokio::time::sleep(Duration::from_secs(3)).await;
        let _ = client.flush(None).await;

        let mut backoff_secs = 30u64;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                _ = client.wait_for_flush_signal() => {}
            }
            match client.flush(None).await {
                Ok(_) => backoff_secs = 30,
                Err(_) => backoff_secs = (backoff_secs * 2).min(120),
            }
        }
    }
}
