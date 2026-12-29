use super::*;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::Instant;

// Poll only clean pending rows independently of foreground reads. Keep the
// budget per server ID and content version, even when a refresh returns pending.
#[derive(Default)]
struct AnalysisPolls {
    schedule: HashMap<(String, i64), (Instant, u32)>,
    next_read: Option<Instant>,
}

impl AnalysisPolls {
    async fn next(&mut self, pending: &HashSet<(String, i64)>) -> library::Request {
        self.schedule.retain(|key, _| pending.contains(key));
        for key in pending {
            self.schedule
                .entry(key.clone())
                .or_insert((Instant::now() + Duration::from_secs(1), 0));
        }
        let Some(((id, _), (due, attempt))) = self
            .schedule
            .iter_mut()
            .filter(|(_, (_, attempt))| *attempt < 9)
            .min_by_key(|(_, (due, _))| *due)
        else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until((*due).max(self.next_read.unwrap_or(*due))).await;
        *attempt += 1;
        *due = Instant::now() + Duration::from_secs(1 << *attempt);
        self.next_read = Some(Instant::now() + Duration::from_secs(1));
        library::Request::get(&["fragments", id])
    }
}

pub async fn run(
    session: Session,
    remote: Arc<dyn Remote>,
    telemetry: Option<telemetry::TelemetryClient>,
    mut uploads: tokio::sync::mpsc::Receiver<voice::Upload>,
    mut requests: tokio::sync::mpsc::Receiver<timeline::Request>,
    jobs: tokio::sync::mpsc::Receiver<library::Job>,
) {
    // One owner cancels every lane on account switch or authentication loss.
    // No task spawned here can outlive this session.
    let mut status = session.updates.clone();
    let remote = remote.as_ref();
    tokio::select! {
        _ = status.wait_for(|v| v.closed || v.needs_login) => {}
        _ = writes(&session, remote, telemetry.as_ref(), jobs) => {}
        _ = async {
            while let Some(upload) = uploads.recv().await {
                upload.run(&session, remote).await;
            }
        } => {}
        _ = async {
            let mut pager=timeline::Pager::default();
            while let Some(request) = requests.recv().await {
                pager.serve(&session, remote, request, telemetry.as_ref()).await;
            }
        } => {}
        _ = poll_analysis(&session, remote) => {}
    }
}

async fn poll_analysis(session: &Session, remote: &dyn Remote) {
    let mut analysis = AnalysisPolls::default();
    let mut changes = session.watch_timeline();
    loop {
        let view = changes.snapshot();
        tokio::select! {
            changed = changes.changed() => if changed.is_none() { return; },
            request = analysis.next(&view.writes.analyzing) => {
                if request.valid_path() {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5), request.execute(session, remote),
                    ).await;
                }
            }
        }
    }
}

// A recovery window begins at the first eligible send, excluding prior idle time.
// It includes any subsequent backoff and newly queued work until the queue drains.
struct Recovery<'a> {
    client: &'a telemetry::TelemetryClient,
    started: Instant,
    initial: usize,
    attempts: usize,
    retries: usize,
    storage_errors: usize,
    session: &'a Session,
}

impl Drop for Recovery<'_> {
    fn drop(&mut self) {
        let outcome = {
            let view = self.session.updates.borrow();
            if view.needs_login {
                "unauthorized"
            } else if view.closed || view.pending_count() != 0 {
                "interrupted"
            } else if view.has_mutation_errors() {
                "blocked"
            } else {
                "drained"
            }
        };
        self.client.record(
            "write_recovery_end",
            serde_json::json!({
                "initial_pending": self.initial, "attempts": self.attempts,
                "retries": self.retries, "storage_errors": self.storage_errors,
                "outcome": outcome, "ok": outcome == "drained",
                "error_code": (outcome != "drained").then_some(outcome),
                "latency_ms": self.started.elapsed().as_millis() as u64,
            }),
        );
    }
}

async fn writes(
    session: &Session,
    remote: &dyn Remote,
    telemetry: Option<&telemetry::TelemetryClient>,
    mut jobs: tokio::sync::mpsc::Receiver<library::Job>,
) {
    let mut changes = session.watch_timeline();
    let mut recovery: Option<Recovery<'_>> = None;
    loop {
        let view = changes.snapshot();
        if view.closed || view.needs_login {
            return;
        }
        let pending = view.pending_count();
        if pending == 0 {
            recovery = None;
        }
        let next = view.writes.next.clone();
        let now = now_ms();
        let delay = next.as_ref().map(|w| w.due.saturating_sub(now).min(60_000));
        let Some(work) = next.filter(|w| w.due <= now) else {
            tokio::select! {
                biased;
                // A local commit may have landed since the snapshot above.
                changed = changes.changed() => if changed.is_none() {return;},
                Some(job) = jobs.recv() => job.run(session, remote).await,
                _ = tokio::time::sleep(Duration::from_millis(delay.unwrap_or_default())), if delay.is_some() => (),
            }
            continue;
        };
        if recovery.is_none() && (pending > 1 || work.attempts > 0) {
            recovery = telemetry.map(|client| Recovery {
                client,
                started: Instant::now(),
                initial: pending,
                attempts: 0,
                retries: 0,
                storage_errors: 0,
                session,
            });
        }
        if let Some(r) = &mut recovery {
            r.attempts += 1;
            r.retries += usize::from(work.attempts > 0);
        }
        drop(view);
        let saved = send(session, remote, telemetry, work).await;
        match saved {
            Ok(()) => (),
            Err(Error::Storage) => {
                if let Some(r) = &mut recovery {
                    r.storage_errors += 1;
                }
                // An uncommitted receipt is safe to replay with the original key.
                if session
                    .update(|s| {
                        s.updates.send_modify(|snapshot| {
                            let next = Arc::make_mut(snapshot);
                            next.storage_error = true;
                            next.revision += 1;
                        });
                        Ok(())
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            Err(_) => return,
        }
    }
}

async fn send(
    session: &Session,
    remote: &dyn Remote,
    telemetry: Option<&telemetry::TelemetryClient>,
    work: mutations::Work,
) -> Result<(), Error> {
    let mutations::Work {
        id,
        attempts,
        change,
        ..
    } = work;
    if let Some(change) = change {
        // A work item can be selected just before a local undo. Skip stale moves.
        if let Some(token) = change.archive_token() {
            let token = token.to_owned();
            let active = session
                .update(move |s| {
                    Ok(s.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM afterthoughts
                    WHERE token=? AND owner=? AND original=?)",
                        rusqlite::params![token, s.owner, id.to_string()],
                        |row| row.get::<_, bool>(0),
                    )?)
                })
                .await?;
            if !active {
                return Ok(());
            }
        }
        let result = change.send(remote).await;
        return session
            .update(move |s| {
                if matches!(result, Err(UploadError::Unauthorized)) {
                    s.publish(|v| v.needs_login = true);
                    return Ok(());
                }
                if result.is_ok() || matches!(result, Err(UploadError::NotFound)) {
                    s.cache_changed(&change.remote);
                }
                s.write(|tx, owner| change.finish(tx, owner, id, attempts, result))
            })
            .await;
    }

    let (voice_session_ids, media_rows) = session
        .update(move |s| {
            Ok((
                store::voice_sessions(&s.db, id)?,
                store::media_rows(&s.db, id)?,
            ))
        })
        .await?;
    let mut media_ids = Vec::with_capacity(media_rows.len());
    let mut media_err: Option<UploadError> = None;
    let mut media_err_code: Option<&'static str> = None;
    let pending_media_count = media_rows.iter().filter(|r| r.remote_id.is_empty()).count();
    let media_upload_started = (pending_media_count > 0).then(std::time::Instant::now);
    let mut uploaded_bytes: u64 = 0;
    let mut uploaded_count: usize = 0;
    for row in media_rows {
        if !row.remote_id.is_empty() {
            media_ids.push(row.remote_id);
            continue;
        }
        let path = row.local_path.clone();
        let bytes = match tokio::task::spawn_blocking(move || std::fs::read(&path)).await {
            Ok(Ok(b)) => b,
            _ => {
                media_err = Some(UploadError::Rejected);
                media_err_code = Some("local_read_failed");
                break;
            }
        };
        let byte_len = bytes.len() as u64;
        let filename = std::path::Path::new(&row.local_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image.jpg")
            .to_owned();
        match remote
            .upload_image(bytes, &filename, &row.mime_type, row.width, row.height)
            .await
        {
            Ok(uploaded) => {
                uploaded_bytes = uploaded_bytes.saturating_add(byte_len);
                uploaded_count += 1;
                let remote_id = uploaded.id.clone();
                let remote_url = uploaded.url.clone();
                let sort_order = row.sort_order;
                let saved = session
                    .update(move |s| {
                        // An unsent draft can disappear while the image is uploading.
                        if !s.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM captures WHERE local_id=? AND owner=?)",
                            rusqlite::params![id.to_string(), s.owner],
                            |r| r.get::<_, bool>(0),
                        )? {
                            return Ok(false);
                        }
                        s.write(|tx, _| {
                            store::mark_media_uploaded(tx, id, sort_order, &remote_id, &remote_url)
                        })?;
                        Ok(true)
                    })
                    .await?;
                if !saved {
                    return Ok(());
                }
                media_ids.push(uploaded.id);
            }
            Err(err) => {
                media_err = Some(err);
                media_err_code = Some(match err {
                    UploadError::Unauthorized => "unauthorized",
                    UploadError::Transient => "network_transient",
                    UploadError::Conflict => "conflict",
                    UploadError::NotFound => "not_found",
                    UploadError::Rejected => "rejected",
                });
                break;
            }
        }
    }
    if let (Some(t), Some(started)) = (telemetry, media_upload_started) {
        let mut props = serde_json::json!({
            "ok": media_err.is_none(),
            "count": pending_media_count,
            "uploaded_count": uploaded_count,
            "total_bytes": uploaded_bytes,
            "latency_ms": started.elapsed().as_millis() as u64,
        });
        if let Some(code) = media_err_code {
            props["error_code"] = serde_json::json!(code);
        }
        t.record("media_upload_end", props);
    }
    let result = match media_err {
        Some(err) => Err(err),
        None => {
            // Freeze just before POST. A draft deleted during image upload has no row.
            let payload = session
                .update(move |s| {
                    use rusqlite::OptionalExtension;
                    Ok(s.db
                        .query_row(
                            "UPDATE captures SET frozen_text=coalesce(frozen_text,content)
                         WHERE local_id=? AND owner=? AND server_id IS NULL
                         RETURNING frozen_text,input_type",
                            rusqlite::params![id.to_string(), s.owner],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                        )
                        .optional()?)
                })
                .await?;
            let Some((text, input_type)) = payload else {
                return Ok(());
            };
            remote
                .create_with_attachments(id, &text, &input_type, &voice_session_ids, &media_ids)
                .await
        }
    };
    session
        .update(move |s| {
            // A GET can acknowledge a creation before POST finishes. Neither
            // a late success nor a transport failure may undo that snapshot.
            if !s.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM captures WHERE owner=? AND local_id=? AND server_id IS NULL)",
                rusqlite::params![s.owner,id.to_string()], |r| r.get::<_,bool>(0)
            )? {
                return Ok(());
            }
            let delivery = match result {
                Ok(fragment) => {
                    s.cache_changed(&fragment.id);
                    Delivery::Synced(fragment)
                }
                Err(UploadError::Transient) => Delivery::Pending {
                    attempts: attempts.saturating_add(1),
                    due_ms: mutations::retry_at(attempts),
                },
                Err(UploadError::Unauthorized) => {
                    s.updates.send_modify(|snapshot| {
                        let next = Arc::make_mut(snapshot);
                        next.needs_login = true;
                        next.revision += 1;
                    });
                    return Ok(());
                }
                Err(UploadError::Conflict) => Delivery::Conflict,
                Err(UploadError::Rejected | UploadError::NotFound) => Delivery::Rejected,
            };
            s.write(|tx, owner| store::set(tx, owner, id, delivery))
        })
        .await
}
