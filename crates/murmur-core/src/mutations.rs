//! A create has one immutable payload once sent. The latest local intent waits
//! for its server ID. A newer edit or delete supersedes any earlier PATCH.
use super::*;
use reqwest::Method;
use rusqlite::{OptionalExtension, Transaction, params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteKind {
    Create,
    UploadImage,
    Edit,
    Delete,
    Reconcile,
}

/// A single projection of durable intent for the scheduler and every UI.
/// Conflicts require a decision and must never be treated as retryable errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    Local,
    Synced,
    Pending(WriteKind),
    Backoff(WriteKind),
    Failed(WriteKind),
    CreateConflict,
    EditConflict,
    RemoteDeleted,
}

impl SyncState {
    pub(crate) fn queued(kind: WriteKind, attempts: u32) -> Self {
        if attempts == 0 {
            Self::Pending(kind)
        } else {
            Self::Backoff(kind)
        }
    }
    pub fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::Failed(_) | Self::CreateConflict | Self::EditConflict | Self::RemoteDeleted
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct WriteStatus {
    count: usize,
    blocked: bool,
    pub(crate) next: Option<Work>,
    pub(crate) analyzing: std::collections::HashSet<(String, i64)>,
}

#[derive(Clone, Debug)]
pub(crate) struct Work {
    pub id: Uuid,
    pub due: u64,
    pub attempts: u32,
    pub change: Option<Change>,
}

#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub(crate) remote: String,
    expected_version: Option<i64>,
    archive: Option<(String, String)>,
    restore: Option<String>,
    seq: i64,
    text: Option<String>,
}

impl WriteStatus {
    pub(crate) fn push(&mut self, work: Work) {
        self.count += 1;
        if self.next.as_ref().is_none_or(|old| work.due <= old.due) {
            self.next = Some(work);
        }
    }

    pub(crate) fn block(&mut self) {
        self.blocked = true;
    }
}

impl Timeline {
    pub fn pending_count(&self) -> usize {
        self.writes.count
    }
    pub fn has_mutation_errors(&self) -> bool {
        self.writes.blocked
    }
}

impl Session {
    /// Requeue a rejected write or skip backoff. Retain the original base
    /// version, creation key and frozen payload. Ignore stale UI actions.
    pub async fn retry(&self, id: Uuid) -> Result<(), Error> {
        let state = self
            .updates
            .borrow()
            .entries
            .iter()
            .find(|e| e.local_id == id)
            .map(|e| e.sync)
            .ok_or(Error::NotRetryable)?;
        self.retry_if(id, state).await
    }

    pub async fn retry_if(&self, id: Uuid, expected: SyncState) -> Result<(), Error> {
        self.update(move |s| {
            let (SyncState::Failed(kind) | SyncState::Backoff(kind)) = expected else {
                return Err(Error::NotRetryable);
            };
            if !s.updates.borrow().entries.iter().any(|e| e.local_id == id && e.sync == expected) {
                return Err(Error::NotRetryable);
            }
            s.write(|tx,owner| {
                if matches!(kind, WriteKind::Create | WriteKind::UploadImage) {
                    return store::set(tx,owner,id,Delivery::ready());
                }
                let n = tx.execute(
                    "UPDATE captures SET mutation_due=0, mutation_attempts=0, mutation_seq=mutation_seq+1
                     WHERE owner=? AND local_id=? AND mutation IS NOT NULL
                       AND conflict_text IS NULL AND remote_deleted=0",
                    params![owner,id.to_string()])?;
                if n == 1 { Ok(()) } else { Err(Error::NotRetryable) }
            })
        }).await
    }

    /// Restore a definitively failed deletion. A pre-delete draft may differ
    /// from the cloud. Reconcile via GET before allowing any further write.
    pub async fn cancel_delete(&self, id: Uuid) -> Result<(), Error> {
        self.update(move |s| {
            s.write(|tx, owner| {
                let n = tx.execute(
                    "UPDATE captures SET mutation='edit',mutation_due=0,mutation_attempts=0,
                    mutation_seq=mutation_seq+1, stale=0,
                    delivery=json_remove(delivery,'$.Synced.content_version')
                 WHERE owner=? AND local_id=? AND mutation='delete' AND mutation_due IS NULL
                   AND server_id IS NOT NULL AND remote_deleted=0 AND conflict_text IS NULL",
                    params![owner, id.to_string()],
                )?;
                if n == 1 {
                    Ok(())
                } else {
                    Err(Error::NotRetryable)
                }
            })
        })
        .await
    }

    /// A successful return means the edit is durable locally, even during reauthentication.
    pub async fn update_record(&self, id: Uuid, text: &str) -> Result<(), Error> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return Err(Error::InvalidInput);
        }
        self.update(move |s| s.edit(id, |tx, owner| apply_change(tx, owner, id, Some(text))))
            .await
    }

    /// Use the version visible when the editor opened. A background refresh
    /// must not silently rebase the user's draft onto another device's edit.
    pub async fn update_record_at(
        &self,
        id: Uuid,
        expected_version: Option<i64>,
        text: &str,
    ) -> Result<(), Error> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return Err(Error::InvalidInput);
        }
        self.update(move |s| {
            s.edit(id, |tx, owner| {
                tx.execute(
                    "UPDATE captures SET conflict_text=content
                     WHERE owner=? AND local_id=? AND mutation IS NULL AND content<>?
                       AND json_extract(delivery,'$.Synced.content_version') IS NOT NULL
                       AND json_extract(delivery,'$.Synced.content_version') IS NOT ?",
                    params![owner, id.to_string(), text, expected_version],
                )?;
                apply_change(tx, owner, id, Some(text))
            })
        })
        .await
    }

    /// Resolve only the remote version the user actually reviewed. A newer
    /// server edit will cause a fresh conflict instead of being overwritten.
    pub async fn resolve_edit(
        &self,
        id: Uuid,
        expected_version: i64,
        text: &str,
    ) -> Result<(), Error> {
        let text = text.to_owned();
        self.update(move |s| {
            s.write(|tx, owner| {
                let resolved = tx.execute(
                    "UPDATE captures SET conflict_text=NULL,
                        mutation=CASE WHEN conflict_text<>?1 THEN 'edit' END,
                        mutation_seq=mutation_seq+1, mutation_attempts=0, mutation_due=0,
                        content=CASE WHEN conflict_text=?1 THEN ?1 ELSE ?2 END, stale=0
                     WHERE owner=?3 AND local_id=?4 AND conflict_text IS NOT NULL
                       AND json_extract(delivery,'$.Synced.content_version')=?5
                       AND (conflict_text=?1 OR ?2<>'')",
                    params![text, text.trim(), owner, id.to_string(), expected_version],
                )?;
                if resolved != 1 {
                    return Err(Error::InvalidInput);
                }
                Ok(())
            })
        })
        .await
    }

    pub async fn delete_record(&self, id: Uuid) -> Result<(), Error> {
        let version = self
            .updates
            .borrow()
            .entries
            .iter()
            .find(|entry| entry.local_id == id)
            .and_then(|entry| match &entry.delivery {
                Delivery::Synced(fragment) => fragment.content_version,
                _ => None,
            });
        self.delete_record_at(id, version).await
    }

    /// Check the version displayed when the user confirmed deletion.
    pub async fn delete_record_at(
        &self,
        id: Uuid,
        expected_version: Option<i64>,
    ) -> Result<(), Error> {
        self.delete_inner(id, expected_version, None).await
    }

    pub async fn archive_record(
        &self,
        id: Uuid,
        expected_version: Option<i64>,
    ) -> Result<Option<Uuid>, Error> {
        let token = Uuid::new_v4();
        self.delete_inner(id, expected_version, Some(token)).await?;
        Ok((!self
            .updates
            .borrow()
            .entries
            .iter()
            .any(|e| e.local_id == id))
        .then_some(token))
    }

    async fn delete_inner(
        &self,
        id: Uuid,
        expected_version: Option<i64>,
        archive: Option<Uuid>,
    ) -> Result<(), Error> {
        self.update(move |s| {
            let mut removed = None;
            s.write(|tx, owner| {
                // An archive action must never turn into accepting a remote deletion
                // if a sync landed after opening the menu. Only explicit discard may do that.
                if archive.is_some() && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM captures WHERE owner=? AND local_id=? AND remote_deleted=1)",
                    params![owner, id.to_string()], |row| row.get::<_, bool>(0)
                )? {
                    return Err(Error::NotRetryable);
                }
                removed = remove_missing(tx, owner, id)?;
                if removed.is_some() {
                    return Ok(());
                }
                let changed = tx.execute(
                    "UPDATE captures SET conflict_text=coalesce(conflict_text,content),
                        mutation='edit', mutation_due=NULL, mutation_seq=mutation_seq+1
                     WHERE owner=? AND local_id=? AND mutation IS NOT 'delete'
                       AND json_extract(delivery,'$.Synced.content_version') IS NOT NULL
                       AND json_extract(delivery,'$.Synced.content_version') IS NOT ?",
                    params![owner, id.to_string(), expected_version],
                )?;
                if changed == 1 {
                    return Ok(());
                }
                if let Some(token) = archive {
                    afterthoughts::archive(tx, owner, id, token)?;
                }
                apply_change(tx, owner, id, None)
            })?;
            if let Some(remote) = removed {
                s.cache_changed(&remote);
            }
            Ok(())
        })
        .await
    }

    /// Fork a deleted record or a conflicting creation under a fresh idempotency key. Only locally
    /// available images can be uploaded again after the server removed it.
    pub async fn save_as_new(&self, id: Uuid, text: &str) -> Result<Uuid, Error> {
        let text = text.trim().to_owned();
        let new_id = Uuid::new_v4();
        self.update(move |s| {
            let mut removed = None;
            s.write(|tx, owner| {
                let images: Vec<_> = store::media_rows(tx, id)?
                    .into_iter()
                    .map(|m| LocalImage {
                        local_path: m.local_path,
                        mime_type: m.mime_type,
                        width: m.width,
                        height: m.height,
                    })
                    .collect();
                if text.is_empty() && images.is_empty() {
                    return Err(Error::InvalidInput);
                }
                let voice_session_ids = store::voice_sessions(tx, id)?;
                removed = remove_missing(tx, owner, id)?;
                if removed.is_none() && !discard_conflicting_create(tx, owner, id)? {
                    return Err(Error::InvalidInput);
                }
                store::insert_draft(
                    tx,
                    owner,
                    new_id,
                    &CaptureDraft {
                        text,
                        images,
                        voice_session_ids,
                    },
                )
            })?;
            if let Some(remote) = removed {
                s.cache_changed(&remote);
            }
            Ok(new_id)
        })
        .await
    }
}

// Run before committing the replacement so a failed insert rolls back deletion
// and file cleanup together. A late GET may still reference the old server ID.
fn remove_missing(tx: &Transaction, owner: &str, id: Uuid) -> Result<Option<String>, Error> {
    Ok(tx.query_row(
        "DELETE FROM captures WHERE owner=? AND local_id=? AND remote_deleted=1 RETURNING server_id",
        params![owner,id.to_string()],|row|row.get(0)
    ).optional()?)
}

fn discard_conflicting_create(tx: &Transaction, owner: &str, id: Uuid) -> Result<bool, Error> {
    Ok(tx.execute(
        "DELETE FROM captures WHERE owner=? AND local_id=? AND server_id IS NULL AND delivery=?",
        params![
            owner,
            id.to_string(),
            serde_json::to_string(&Delivery::Conflict).map_err(|_| Error::Storage)?
        ],
    )? == 1)
}

fn apply_change(
    tx: &Transaction,
    owner: &str,
    id: Uuid,
    text: Option<String>,
) -> Result<(), Error> {
    if text.is_none() && discard_conflicting_create(tx, owner, id)? {
        return Ok(());
    }
    let id = id.to_string();
    if text.is_none() {
        let removed = tx.execute(
            "DELETE FROM captures WHERE owner=? AND local_id=?
             AND server_id IS NULL AND frozen_text IS NULL",
            params![owner, id],
        )?;
        if removed == 1 {
            return Ok(());
        }
    }
    let kind = if text.is_some() { "edit" } else { "delete" };
    let n = tx.execute(
        "UPDATE captures SET content=coalesce(?1,content),
                    delivery=CASE WHEN delivery=?5 THEN ?6 ELSE delivery END,
                    mutation=CASE WHEN server_id IS NOT NULL OR frozen_text IS NOT NULL THEN ?2 END,
                    mutation_seq=mutation_seq+1, mutation_attempts=0,
                    conflict_text=CASE WHEN ?2='edit' THEN conflict_text END,
                    mutation_due=CASE WHEN remote_deleted=0 AND (?2='delete' OR conflict_text IS NULL) THEN 0 END
                 WHERE owner=?3 AND local_id=?4 AND mutation IS NOT 'delete'",
        params![
            text,
            kind,
            owner,
            id,
            serde_json::to_string(&Delivery::Rejected).map_err(|_| Error::Storage)?,
            serde_json::to_string(&Delivery::ready()).map_err(|_| Error::Storage)?
        ],
    )?;
    if n != 1 {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

impl Change {
    pub(crate) fn new(
        fragment: &Fragment,
        seq: i64,
        text: Option<String>,
        archive: Option<(String, String)>,
        restore: Option<String>,
    ) -> Self {
        Self {
            archive,
            restore,
            remote: fragment.id.clone(),
            expected_version: fragment.content_version,
            seq,
            text,
        }
    }

    pub(crate) fn archive_token(&self) -> Option<&str> {
        self.archive.as_ref().map(|(token, _)| token.as_str())
    }

    pub(crate) async fn send(&self, remote: &dyn Remote) -> Result<Option<PageItem>, UploadError> {
        let path = ["fragments", &self.remote];
        let current = library::Request::get(&path);
        if !current.valid_path() {
            return Err(UploadError::Rejected);
        }
        // An unknown base must be read and confirmed, never blindly deleted.
        let data = if let Some(version) = self.expected_version.filter(|v| *v > 0) {
            let request = match &self.text {
                Some(text) => library::Request::new(
                    Method::PATCH,
                    &path,
                    Some(serde_json::json!({"content":text,"expected_version":version})),
                ),
                None if let Some((token, content)) = &self.archive => library::Request::new(
                    Method::POST,
                    &["afterthoughts", &self.remote, "move"],
                    Some(serde_json::json!({"content":content})),
                )
                .query("expected_version", version)
                .query("token", token),
                None => library::Request::new(Method::DELETE, &path, None)
                    .query("expected_version", version.to_string()),
            };
            match remote.library(&request).await {
                Ok(serde_json::Value::Null) if self.text.is_none() => return Ok(None),
                // An older server may not support recovery. Never discard a live
                // record just because the move endpoint returned 404.
                Err(UploadError::NotFound) if self.archive.is_some() => {
                    match remote.library(&current).await {
                        Ok(_) => return Err(UploadError::Rejected),
                        Err(e) => return Err(e),
                    }
                }
                Err(UploadError::Conflict) => remote.library(&current).await?,
                result => result?,
            }
        } else if let Some(token) = &self.restore {
            match remote.library(&current).await {
                Err(UploadError::NotFound) => {
                    let restore =
                        library::Request::new(Method::POST, &["afterthoughts", token], None);
                    match remote.library(&restore).await {
                        Err(UploadError::NotFound) => remote.library(&current).await?,
                        result => result?,
                    }
                }
                result => result?,
            }
        } else {
            remote.library(&current).await?
        };
        let item: PageItem = serde_json::from_value(data).map_err(|_| UploadError::Rejected)?;
        if item.fragment.id != self.remote
            || item.fragment.content_version.unwrap_or(0)
                < self.expected_version.unwrap_or(1).max(1)
        {
            return Err(UploadError::Rejected);
        }
        Ok(Some(item))
    }

    pub(crate) fn finish(
        self,
        tx: &Transaction,
        owner: &str,
        id: Uuid,
        attempts: u32,
        result: Result<Option<PageItem>, UploadError>,
    ) -> Result<(), Error> {
        let id = id.to_string();
        if matches!(result, Ok(None))
            && let Some((token, _)) = &self.archive
        {
            tx.execute(
                "DELETE FROM afterthoughts WHERE owner=? AND token=? AND original=?",
                params![owner, token, id],
            )?;
        }
        let result = match result {
            Err(UploadError::NotFound) if self.text.is_none() => Ok(None),
            Err(UploadError::NotFound) => {
                // Preserve even a newer draft typed while PATCH was in flight.
                tx.execute(
                    "UPDATE captures SET remote_deleted=1, mutation_due=NULL, conflict_text=NULL
                    WHERE owner=? AND local_id=? AND mutation='edit'",
                    params![owner, id],
                )?;
                return Ok(());
            }
            other => other,
        };
        match result {
            Ok(None) => {
                tx.execute(
                    "DELETE FROM captures WHERE owner=? AND local_id=? AND mutation_seq=?",
                    params![owner, id, self.seq],
                )?;
            }
            Ok(Some(item)) if self.text.is_none() => {
                let delivery = serde_json::to_string(&Delivery::Synced(item.fragment))
                    .map_err(|_| Error::Storage)?;
                tx.execute("UPDATE captures SET mutation='edit',mutation_due=NULL,conflict_text=?,delivery=?,stale=0
                    WHERE owner=? AND local_id=? AND mutation_seq=? AND mutation='delete'",
                    params![item.content,delivery,owner,id,self.seq])?;
            }
            Ok(Some(item)) => {
                let accepted = self.text.as_ref() == Some(&item.content);
                if accepted
                    && tx.execute(
                        "UPDATE captures SET mutation=NULL, mutation_attempts=0, mutation_due=0
                     WHERE owner=? AND local_id=? AND mutation_seq=?",
                        params![owner, id, self.seq],
                    )? == 1
                {
                    store::merge_snapshot(tx, owner, item, false)?;
                } else {
                    // A newer draft inherits the acknowledged version but keeps
                    // its text. On conflict it must also wait for resolution.
                    let remote_text = (!accepted).then_some(item.content);
                    let delivery = serde_json::to_string(&Delivery::Synced(item.fragment))
                        .map_err(|_| Error::Storage)?;
                    tx.execute(
                        "UPDATE captures SET delivery=?1, conflict_text=?2,
                            mutation_due=CASE WHEN ?2 IS NULL THEN mutation_due END
                         WHERE owner=?3 AND local_id=?4 AND mutation='edit'",
                        params![delivery, remote_text, owner, id],
                    )?;
                }
            }
            Err(e) => {
                let due = (e == UploadError::Transient).then(|| retry_at(attempts) as i64);
                tx.execute(
                    "UPDATE captures SET mutation_attempts=mutation_attempts+1, mutation_due=?
                    WHERE owner=? AND local_id=? AND mutation_seq=?",
                    params![due, owner, id, self.seq],
                )?;
            }
        }
        Ok(())
    }
}

pub(crate) fn retry_at(attempts: u32) -> u64 {
    now_ms() + (1000_u64 << attempts.min(8))
}
