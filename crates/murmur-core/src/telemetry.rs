//! Offline-first lightweight client telemetry queue.
//!
//! Stores events in a dedicated SQLite file (`telemetry_queue` + `telemetry_meta`)
//! with a strict 500-event FIFO cap and 7-day TTL, then flushes in batches of up to
//! 100 events to `POST /api/v1/telemetry/events` (with optional Bearer auth).

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;
use uuid::Uuid;

const MAX_QUEUE_ROWS: usize = 500;
const MAX_BATCH_SIZE: usize = 100;
const FLUSH_THRESHOLD: usize = 20;
const EVENT_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug)]
pub struct DeviceMeta {
    pub platform: String,
    pub app_version: String,
    pub os_version: String,
    pub locale: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeviceInfo {
    install_id: String,
    platform: String,
    app_version: String,
    os_version: String,
    locale: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct QueuedEvent {
    event: String,
    ts_ms: i64,
    session_id: String,
    props: serde_json::Value,
}

#[derive(Serialize)]
struct TelemetryBatch<'a> {
    device: &'a DeviceInfo,
    events: Vec<QueuedEvent>,
}

struct Inner {
    db: Mutex<Connection>,
    http: reqwest::Client,
    endpoint: String,
    device: DeviceInfo,
    session_id: String,
    notify: Notify,
}

#[derive(Clone)]
pub struct TelemetryClient {
    inner: Arc<Inner>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn open_db(path: PathBuf) -> Result<(Connection, String), rusqlite::Error> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let db = Connection::open(path)?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS telemetry_meta (
             key TEXT PRIMARY KEY NOT NULL,
             value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS telemetry_queue (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             payload TEXT NOT NULL,
             created_at_ms INTEGER NOT NULL
         );",
    )?;
    let install_id: String = match db.query_row(
        "SELECT value FROM telemetry_meta WHERE key = 'install_id'",
        [],
        |r| r.get(0),
    ) {
        Ok(id) => id,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            let id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO telemetry_meta (key, value) VALUES ('install_id', ?)",
                [&id],
            )?;
            id
        }
        Err(e) => return Err(e),
    };
    Ok((db, install_id))
}

impl TelemetryClient {
    pub fn open(
        db_path: PathBuf,
        api_origin: &str,
        meta: DeviceMeta,
    ) -> Result<Self, crate::Error> {
        let (db, install_id) = open_db(db_path).map_err(|_| crate::Error::Storage)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| crate::Error::Configuration)?;
        let endpoint = format!(
            "{}/api/v1/telemetry/events",
            api_origin.trim_end_matches('/')
        );
        Ok(Self {
            inner: Arc::new(Inner {
                db: Mutex::new(db),
                http,
                endpoint,
                device: DeviceInfo {
                    install_id,
                    platform: meta.platform,
                    app_version: meta.app_version,
                    os_version: meta.os_version,
                    locale: meta.locale,
                },
                session_id: Uuid::new_v4().to_string(),
                notify: Notify::new(),
            }),
        })
    }

    pub fn install_id(&self) -> &str {
        &self.inner.device.install_id
    }

    pub fn session_id(&self) -> &str {
        &self.inner.session_id
    }

    /// Record a telemetry event into the local SQLite queue.
    /// Never panics; silently drops on local storage errors so UI/core flows are unaffected.
    pub fn record(&self, event: &str, props: serde_json::Value) {
        self.record_with_ts(event, now_ms(), props);
    }

    /// Record a telemetry event with an explicit millisecond timestamp (e.g. deferred `app_panic`).
    pub fn record_with_ts(&self, event: &str, ts_ms: i64, props: serde_json::Value) {
        let queued = QueuedEvent {
            event: event.to_owned(),
            ts_ms,
            session_id: self.inner.session_id.clone(),
            props: if props.is_object() {
                props
            } else {
                serde_json::json!({})
            },
        };
        let Ok(payload) = serde_json::to_string(&queued) else {
            return;
        };
        let created_at = now_ms();
        let cutoff = created_at.saturating_sub(EVENT_TTL_MS);
        let should_notify = {
            let Ok(db) = self.inner.db.lock() else {
                return;
            };
            let _ = db.execute(
                "INSERT INTO telemetry_queue (payload, created_at_ms) VALUES (?, ?)",
                params![payload, created_at],
            );
            let _ = db.execute(
                "DELETE FROM telemetry_queue WHERE created_at_ms < ?",
                params![cutoff],
            );
            let count: usize = db
                .query_row("SELECT COUNT(*) FROM telemetry_queue", [], |r| {
                    r.get::<_, i64>(0)
                })
                .ok()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            if count > MAX_QUEUE_ROWS {
                let excess = (count - MAX_QUEUE_ROWS) as i64;
                let _ = db.execute(
                    "DELETE FROM telemetry_queue WHERE id IN (
                        SELECT id FROM telemetry_queue ORDER BY id ASC LIMIT ?
                    )",
                    params![excess],
                );
            }
            count >= FLUSH_THRESHOLD
        };
        if should_notify {
            self.inner.notify.notify_one();
        }
    }

    /// Wait until queued events reach the flush threshold (`FLUSH_THRESHOLD`) or `notify_flush()` is called.
    pub async fn wait_for_flush_signal(&self) {
        self.inner.notify.notified().await;
    }

    pub fn notify_flush(&self) {
        self.inner.notify.notify_one();
    }

    pub fn pending_count(&self) -> usize {
        let Ok(db) = self.inner.db.lock() else {
            return 0;
        };
        db.query_row("SELECT COUNT(*) FROM telemetry_queue", [], |r| {
            r.get::<_, i64>(0)
        })
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
    }

    /// Flush up to `MAX_BATCH_SIZE` queued events to the server.
    /// Returns `Ok(sent_count)` on success (or when queue is empty), `Err(UploadError::Transient)` on transient failure.
    pub async fn flush(&self, bearer_token: Option<&str>) -> Result<usize, crate::UploadError> {
        let cutoff = now_ms().saturating_sub(EVENT_TTL_MS);
        let batch: Vec<(i64, QueuedEvent)> = {
            let Ok(db) = self.inner.db.lock() else {
                return Err(crate::UploadError::Transient);
            };
            let _ = db.execute(
                "DELETE FROM telemetry_queue WHERE created_at_ms < ?",
                params![cutoff],
            );
            let Ok(mut stmt) =
                db.prepare("SELECT id, payload FROM telemetry_queue ORDER BY id ASC LIMIT ?")
            else {
                return Err(crate::UploadError::Transient);
            };
            let Ok(rows) = stmt.query_map(params![MAX_BATCH_SIZE as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            }) else {
                return Err(crate::UploadError::Transient);
            };
            let mut out = Vec::new();
            let mut malformed_ids = Vec::new();
            for row in rows.flatten() {
                match serde_json::from_str::<QueuedEvent>(&row.1) {
                    Ok(ev) => out.push((row.0, ev)),
                    Err(_) => malformed_ids.push(row.0),
                }
            }
            for id in malformed_ids {
                let _ = db.execute("DELETE FROM telemetry_queue WHERE id = ?", params![id]);
            }
            out
        };

        if batch.is_empty() {
            return Ok(0);
        }

        let ids: Vec<i64> = batch.iter().map(|(id, _)| *id).collect();
        let events: Vec<QueuedEvent> = batch.into_iter().map(|(_, ev)| ev).collect();
        let count = events.len();
        let body = TelemetryBatch {
            device: &self.inner.device,
            events,
        };

        let mut req = self.inner.http.post(&self.inner.endpoint).json(&body);
        if let Some(token) = bearer_token.filter(|t| !t.is_empty()) {
            req = req.bearer_auth(token);
        }

        let resp = req
            .send()
            .await
            .map_err(|_| crate::UploadError::Transient)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) || status == 422 {
            if let Ok(db) = self.inner.db.lock()
                && let Some((first, last)) = ids.first().zip(ids.last())
            {
                let _ = db.execute(
                    "DELETE FROM telemetry_queue WHERE id BETWEEN ? AND ?",
                    params![first, last],
                );
            }
            Ok(if (200..300).contains(&status) {
                count
            } else {
                0
            })
        } else {
            Err(crate::UploadError::Transient)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_db(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "murmur_telemetry_{}_{}.sqlite",
            name,
            Uuid::new_v4()
        ))
    }

    fn meta() -> DeviceMeta {
        DeviceMeta {
            platform: "ios".into(),
            app_version: "0.1.0".into(),
            os_version: "18.3".into(),
            locale: "zh-Hans".into(),
        }
    }

    #[test]
    fn install_id_persists_across_reopens_and_queue_enforces_fifo_cap() {
        let path = temp_db("fifo");
        let client1 = TelemetryClient::open(path.clone(), "http://127.0.0.1:9", meta()).unwrap();
        let id1 = client1.install_id().to_owned();
        for i in 0..(MAX_QUEUE_ROWS + 25) {
            client1.record("test_event", json!({ "idx": i }));
        }
        assert_eq!(client1.pending_count(), MAX_QUEUE_ROWS);
        drop(client1);

        let client2 = TelemetryClient::open(path.clone(), "http://127.0.0.1:9", meta()).unwrap();
        assert_eq!(client2.install_id(), id1);
        assert_eq!(client2.pending_count(), MAX_QUEUE_ROWS);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn flush_sends_batch_and_clears_queue() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: 27\r\n\r\n{\"accepted\":2,\"rejected\":0}";
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let path = temp_db("flush");
        let client =
            TelemetryClient::open(path.clone(), &format!("http://{addr}"), meta()).unwrap();
        client.record("app_launch", json!({ "logged_in": false }));
        client.record("page_view", json!({ "page": "notes" }));
        assert_eq!(client.pending_count(), 2);

        let sent = client.flush(Some("tok_test")).await.unwrap();
        assert_eq!(sent, 2);
        assert_eq!(client.pending_count(), 0);

        let raw_req = server_task.await.unwrap();
        assert!(raw_req.contains("POST /api/v1/telemetry/events"));
        assert!(
            raw_req.contains("authorization: Bearer tok_test")
                || raw_req.contains("Authorization: Bearer tok_test")
        );
        assert!(raw_req.contains("\"app_launch\""));
        assert!(raw_req.contains("\"page_view\""));
        let _ = std::fs::remove_file(path);
    }
}
