use super::*;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::HashSet;

pub fn open(path: PathBuf) -> Result<Connection, Error> {
    let db = Connection::open(path)?;
    match db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? {
        0 => db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE captures (
                local_id TEXT PRIMARY KEY NOT NULL,
                owner TEXT NOT NULL,
                content TEXT NOT NULL,
                created_ms INTEGER NOT NULL,
                delivery TEXT NOT NULL,
                server_id TEXT,
                UNIQUE(owner, server_id)
            );
            CREATE INDEX captures_owner ON captures(owner);
            PRAGMA user_version = 1;
            COMMIT;",
        )?,
        1..=5 => (),
        _ => return Err(Error::Storage),
    }
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 1 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE captures ADD COLUMN input_type TEXT NOT NULL DEFAULT 'text';
            ALTER TABLE captures ADD COLUMN created_us INTEGER;
            ALTER TABLE captures ADD COLUMN stale INTEGER NOT NULL DEFAULT 0;
            PRAGMA user_version = 2;
            COMMIT;",
        )?;
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS streaming_voice (owner TEXT PRIMARY KEY NOT NULL);
        CREATE TABLE IF NOT EXISTS voice_mode (owner TEXT PRIMARY KEY NOT NULL, mode TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS capture_voice_sessions (
            local_id TEXT PRIMARY KEY NOT NULL,
            session_ids TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS capture_media (
            local_id TEXT NOT NULL,
            sort_order INTEGER NOT NULL,
            local_path TEXT NOT NULL,
            mime_type TEXT NOT NULL,
            remote_id TEXT NOT NULL DEFAULT '',
            remote_url TEXT NOT NULL DEFAULT '',
            width INTEGER,
            height INTEGER,
            PRIMARY KEY (local_id, sort_order)
        );",
    )?;
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 2 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE captures ADD COLUMN frozen_text TEXT;
             ALTER TABLE captures ADD COLUMN mutation TEXT CHECK(mutation IN ('edit','delete'));
             ALTER TABLE captures ADD COLUMN mutation_seq INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE captures ADD COLUMN mutation_attempts INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE captures ADD COLUMN mutation_due INTEGER DEFAULT 0;
             UPDATE captures SET frozen_text=content WHERE owner<>'' AND server_id IS NULL
                AND json_extract(delivery,'$.Pending.attempts')>0;
             PRAGMA user_version=3;
             COMMIT;",
        )?;
    }
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 3 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE captures ADD COLUMN conflict_text TEXT;
             -- A v3 client may have been refused a PATCH after server upgrade.
             -- Resume with GET so it can show both texts before any overwrite.
             UPDATE captures SET mutation_due=0 WHERE mutation='edit' AND mutation_due IS NULL
               AND json_extract(delivery,'$.Synced.content_version') IS NULL;
             PRAGMA user_version=4;
             COMMIT;",
        )?;
    }
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 4 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE captures ADD COLUMN remote_deleted INTEGER NOT NULL DEFAULT 0;
             -- Reconcile previously blocked 404 edits and unversioned deletes once.
             UPDATE captures SET mutation_due=0,
                delivery=json_remove(delivery,'$.Synced.content_version')
             WHERE mutation IS NOT NULL
                AND server_id IS NOT NULL AND mutation_due IS NULL AND conflict_text IS NULL;
             PRAGMA user_version=5;
             COMMIT;",
        )?;
    }
    afterthoughts::install(&db)?;
    cleanup::install(&db)?;
    cleanup::drain(&db);
    Ok(db)
}

fn read_local_media(db: &Connection, local_id: &str) -> Result<Vec<MediaAttachment>, Error> {
    let mut stmt = db.prepare_cached(
        "SELECT local_path, mime_type, remote_id, remote_url, width, height
         FROM capture_media WHERE local_id = ? ORDER BY sort_order ASC",
    )?;
    let mut rows = stmt.query([local_id])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let local_path: String = row.get(0)?;
        let mime_type: String = row.get(1)?;
        let remote_id: String = row.get(2)?;
        let remote_url: String = row.get(3)?;
        let width: Option<i64> = row.get(4)?;
        let height: Option<i64> = row.get(5)?;
        items.push(MediaAttachment {
            id: remote_id,
            url: remote_url,
            local_path: (!local_path.is_empty()).then_some(local_path),
            mime_type,
            width: width.and_then(|v| u32::try_from(v).ok()),
            height: height.and_then(|v| u32::try_from(v).ok()),
        });
    }
    Ok(items)
}

type Projection = (Vec<Arc<Entry>>, WriteStatus);

fn read(db: &Connection, owner: &str, only: Option<Uuid>) -> Result<Projection, Error> {
    let select =
        "SELECT local_id, content, created_ms, delivery, input_type, mutation, mutation_seq, mutation_attempts, mutation_due,
            EXISTS(SELECT 1 FROM capture_media WHERE capture_media.local_id=captures.local_id), conflict_text, remote_deleted
         FROM captures
        WHERE owner = ?1";
    let suffix = if only.is_some() {
        " AND local_id=?2"
    } else {
        " ORDER BY COALESCE(created_us,created_ms*1000) DESC, server_id DESC, rowid DESC"
    };
    let mut stmt = db.prepare_cached(&format!("{select}{suffix}"))?;
    let mut rows = match only {
        Some(id) => stmt.query(params![owner, id.to_string()])?,
        None => stmt.query([owner])?,
    };
    let mut entries = Vec::new();
    let mut writes = WriteStatus::default();
    while let Some(row) = rows.next()? {
        let local_id_str: String = row.get(0)?;
        let mut delivery: Delivery =
            serde_json::from_str(&row.get::<_, String>(3)?).map_err(|_| Error::Storage)?;
        let id = Uuid::parse_str(&local_id_str).map_err(|_| Error::Storage)?;
        let kind = row.get::<_, Option<String>>(5)?;
        let deleted = kind.as_deref() == Some("delete");
        let remote_deleted = row.get::<_, bool>(11)?;
        let conflict_text = row.get::<_, Option<String>>(10)?;
        let sync = match &delivery {
            Delivery::Pending { attempts, due_ms } => {
                writes.push(mutations::Work {
                    id,
                    due: *due_ms,
                    attempts: *attempts,
                    change: None,
                });
                if owner.is_empty() {
                    SyncState::Local
                } else {
                    SyncState::queued(WriteKind::Create, *attempts)
                }
            }
            Delivery::Rejected => {
                let incomplete = row.get::<_,bool>(9)? && db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM capture_media WHERE local_id=? AND remote_id='')",
                    [&local_id_str], |r| r.get::<_,bool>(0))?;
                SyncState::Failed(if incomplete {
                    WriteKind::UploadImage
                } else {
                    WriteKind::Create
                })
            }
            Delivery::Conflict => SyncState::CreateConflict,
            Delivery::Synced(_) if remote_deleted => SyncState::RemoteDeleted,
            Delivery::Synced(_) if conflict_text.is_some() => SyncState::EditConflict,
            Delivery::Synced(fragment) if kind.is_some() => {
                let op = if deleted {
                    WriteKind::Delete
                } else if fragment.content_version.is_none() {
                    WriteKind::Reconcile
                } else {
                    WriteKind::Edit
                };
                if let Some(due) = row.get::<_, Option<i64>>(8)? {
                    let text = if deleted { None } else { Some(row.get(1)?) };
                    let attempts = row.get(7)?;
                    writes.push(mutations::Work {
                        id,
                        due: due as u64,
                        attempts,
                        change: Some(mutations::Change::new(
                            fragment,
                            row.get(6)?,
                            text,
                            if deleted {
                                db.query_row(
                                    "SELECT token FROM afterthoughts WHERE original=? AND owner=?",
                                    params![local_id_str, owner],
                                    |r| Ok((r.get(0)?, row.get(1)?)),
                                )
                                .optional()?
                            } else {
                                None
                            },
                            if !deleted && fragment.content_version.is_none() {
                                db.query_row(
                                    "SELECT token FROM pending_restores WHERE original=?",
                                    [&local_id_str],
                                    |r| r.get(0),
                                )
                                .optional()?
                            } else {
                                None
                            },
                        )),
                    });
                    SyncState::queued(op, attempts)
                } else {
                    SyncState::Failed(op)
                }
            }
            Delivery::Synced(fragment) => {
                if fragment.enrichment_status == Enrichment::Pending
                    && let Some(version) = fragment.content_version
                {
                    writes.analyzing.insert((fragment.id.clone(), version));
                }
                SyncState::Synced
            }
        };
        if sync.needs_attention() {
            writes.block();
        } else if deleted {
            continue;
        }
        let local_media = if row.get::<_, bool>(9)? {
            read_local_media(db, &local_id_str)?
        } else {
            Vec::new()
        };
        let media = match &delivery {
            Delivery::Synced(fragment) if !fragment.media.is_empty() => fragment
                .media
                .iter()
                .enumerate()
                .map(|(idx, m)| {
                    let mut merged = m.clone();
                    if merged.local_path.is_none() {
                        merged.local_path = local_media
                            .iter()
                            .find(|lm| !lm.id.is_empty() && lm.id == m.id)
                            .or_else(|| local_media.get(idx))
                            .and_then(|lm| lm.local_path.clone());
                    }
                    merged
                })
                .collect(),
            _ => local_media,
        };
        let conflict = match conflict_text {
            Some(text) => {
                let Delivery::Synced(fragment) = &delivery else {
                    return Err(Error::Storage);
                };
                Some(EditConflict {
                    text,
                    content_version: fragment.content_version.ok_or(Error::Storage)?,
                })
            }
            None => None,
        };
        // The displayed draft is newer than the cached analysis. Keep the
        // durable snapshot intact in case the user adopts the remote text.
        if kind.as_deref() == Some("edit")
            && let Delivery::Synced(fragment) = &mut delivery
        {
            fragment.title.clear();
            fragment.tags.clear();
            fragment.thread_id = None;
            fragment.enrichment_status = Enrichment::Pending;
        }
        entries.push(Arc::new(Entry {
            sync,
            remote_deleted,
            conflict,
            local_id: id,
            text: row.get(1)?,
            created_ms: row.get(2)?,
            input_type: row.get(4)?,
            delivery,
            media,
        }));
    }
    Ok((entries, writes))
}

pub fn cached_preview(db: &Connection) -> Result<Vec<Entry>, Error> {
    Ok(read(db, "", None)?
        .0
        .into_iter()
        .map(Arc::unwrap_or_clone)
        .collect())
}

pub fn bind(db: &mut Connection, owner: &str) -> Result<Projection, Error> {
    let tx = db.transaction()?;
    if !owner.is_empty() {
        tx.execute("UPDATE captures SET owner=? WHERE owner=''", [owner])?;
        tx.execute("UPDATE afterthoughts SET owner=? WHERE owner=''", [owner])?;
        tx.execute(
            "UPDATE OR IGNORE editor_drafts SET owner=? WHERE owner=''",
            [owner],
        )?;
    }
    let entries = read(&tx, owner, None)?;
    tx.commit()?;
    Ok(entries)
}

pub fn insert_draft(
    tx: &Transaction,
    owner: &str,
    id: Uuid,
    draft: &CaptureDraft,
) -> Result<(), Error> {
    insert_with_type(tx, owner, id, &draft.text, draft.input_type())?;
    if !draft.voice_session_ids.is_empty() {
        let json = serde_json::to_string(&draft.voice_session_ids).map_err(|_| Error::Storage)?;
        tx.execute(
            "INSERT OR REPLACE INTO capture_voice_sessions(local_id, session_ids) VALUES (?, ?)",
            params![id.to_string(), json],
        )?;
    }
    for (idx, img) in draft.images.iter().enumerate() {
        tx.execute(
            "INSERT OR REPLACE INTO capture_media(
                local_id, sort_order, local_path, mime_type, remote_id, remote_url, width, height
            ) VALUES (?, ?, ?, ?, '', '', ?, ?)",
            params![
                id.to_string(),
                idx as i64,
                img.local_path,
                img.mime_type,
                img.width.map(i64::from),
                img.height.map(i64::from),
            ],
        )?;
    }
    Ok(())
}

pub struct PendingMediaRow {
    pub sort_order: i64,
    pub local_path: String,
    pub mime_type: String,
    pub remote_id: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

pub fn media_rows(db: &Connection, id: Uuid) -> Result<Vec<PendingMediaRow>, Error> {
    let mut stmt = db.prepare(
        "SELECT sort_order, local_path, mime_type, remote_id, width, height
         FROM capture_media WHERE local_id = ? ORDER BY sort_order ASC",
    )?;
    let mut rows = stmt.query([id.to_string()])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let width: Option<i64> = row.get(4)?;
        let height: Option<i64> = row.get(5)?;
        out.push(PendingMediaRow {
            sort_order: row.get(0)?,
            local_path: row.get(1)?,
            mime_type: row.get(2)?,
            remote_id: row.get(3)?,
            width: width.and_then(|v| u32::try_from(v).ok()),
            height: height.and_then(|v| u32::try_from(v).ok()),
        });
    }
    Ok(out)
}

pub fn mark_media_uploaded(
    tx: &Transaction,
    id: Uuid,
    sort_order: i64,
    remote_id: &str,
    remote_url: &str,
) -> Result<(), Error> {
    if tx.execute(
        "UPDATE capture_media SET remote_id = ?, remote_url = ? WHERE local_id = ? AND sort_order = ?",
        params![remote_id, remote_url, id.to_string(), sort_order],
    )? != 1 { return Err(Error::Storage); }
    Ok(())
}

pub fn voice_sessions(db: &Connection, id: Uuid) -> Result<Vec<String>, Error> {
    let mut stmt =
        db.prepare("SELECT session_ids FROM capture_voice_sessions WHERE local_id = ?")?;
    let mut rows = stmt.query([id.to_string()])?;
    match rows.next()? {
        Some(row) => {
            let raw: String = row.get(0)?;
            serde_json::from_str(&raw).map_err(|_| Error::Storage)
        }
        None => Ok(Vec::new()),
    }
}

pub fn insert_with_type(
    tx: &Transaction,
    owner: &str,
    id: Uuid,
    text: &str,
    input_type: &str,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO captures(local_id, owner, content, created_ms, input_type, delivery)
        VALUES (?, ?, ?, ?, ?, ?)",
        params![
            id.to_string(),
            owner,
            text,
            now_ms() as i64,
            input_type,
            serde_json::to_string(&Delivery::ready()).map_err(|_| Error::Storage)?
        ],
    )?;
    Ok(())
}

pub fn set(tx: &Transaction, owner: &str, id: Uuid, mut delivery: Delivery) -> Result<(), Error> {
    // A replayed POST can return a later version edited by another device.
    // The local text is still based on the initial create. Force reconciliation
    // via GET before editing instead of silently adopting the newer base.
    if let Delivery::Synced(fragment) = &mut delivery
        && fragment.content_version.is_some_and(|version| version > 1)
    {
        fragment.content_version = None;
    }
    let server_id = match &delivery {
        Delivery::Synced(fragment) => Some(&fragment.id),
        _ => None,
    };
    // Before v8, a GET could cache a separate server-generated ID.
    // Keep the original local ID when the idempotent POST finally succeeds.
    if let Some(remote) = server_id
        && *remote != id.to_string()
    {
        // A concurrent page may already have supplied the server timestamp.
        tx.execute(
            "UPDATE captures AS original SET created_ms=cached.created_ms,created_us=cached.created_us
             FROM captures AS cached WHERE original.owner=?1 AND original.local_id=?2
             AND cached.owner=?1 AND cached.server_id=?3 AND cached.local_id<>?2",
            params![owner,id.to_string(),remote],
        )?;
        // A pending deletion wins on either copy. Otherwise keep the local
        // original's edit, or adopt the cached copy's outstanding change.
        tx.execute(
            "UPDATE captures AS original SET
                content=cached.content, mutation=cached.mutation,
                mutation_seq=original.mutation_seq+1, mutation_due=0, mutation_attempts=0
             FROM captures AS cached
             WHERE original.owner=?1 AND original.local_id=?2
                AND cached.owner=?1 AND cached.server_id=?3 AND cached.local_id<>?2
                AND cached.mutation IS NOT NULL
                AND (original.mutation IS NULL OR cached.mutation='delete')",
            params![owner, id.to_string(), remote],
        )?;
        tx.execute(
            "DELETE FROM captures WHERE owner=? AND server_id=? AND local_id<>?",
            params![owner, remote, id.to_string()],
        )?;
    }
    if server_id.is_some() {
        tx.execute(
            "DELETE FROM capture_voice_sessions WHERE local_id=?",
            params![id.to_string()],
        )?;
    }
    // A definitive rejection created no server row. A subsequent edit can
    // replace the payload, including an edit made while the POST was in flight.
    if matches!(delivery, Delivery::Rejected) {
        if tx.execute(
            "DELETE FROM captures WHERE owner=? AND local_id=? AND mutation='delete'",
            params![owner, id.to_string()],
        )? == 1
        {
            return Ok(());
        }
        tx.execute(
            "UPDATE captures SET frozen_text=NULL, mutation=NULL,
                delivery=CASE WHEN mutation='edit' THEN ? ELSE ? END
             WHERE owner=? AND local_id=?",
            params![
                serde_json::to_string(&Delivery::ready()).map_err(|_| Error::Storage)?,
                serde_json::to_string(&delivery).map_err(|_| Error::Storage)?,
                owner,
                id.to_string()
            ],
        )?;
        return Ok(());
    }
    if tx.execute(
        "UPDATE captures SET delivery=?1, server_id=?2, frozen_text=CASE WHEN ?2 IS NULL THEN frozen_text END WHERE local_id=?3 AND owner=?4",
        params![
            serde_json::to_string(&delivery).map_err(|_| Error::Storage)?,
            server_id,
            id.to_string(),
            owner
        ],
    )? != 1
    {
        return Err(Error::Storage);
    }
    Ok(())
}

// A page can replace entries in place only if membership, queue and sort keys
// are unchanged. Inserts, tombstones and edits use the normal full projection.
pub(super) enum Refresh {
    All,
    Rows(HashSet<Uuid>),
}

pub fn merge(
    tx: &Transaction,
    owner: &str,
    page: Page,
    first: bool,
    protected: &HashSet<String>,
) -> Result<(Vec<String>, Refresh), Error> {
    // Only a complete traversal can prove that a cached row was deleted remotely.
    if first {
        tx.execute(
            "UPDATE captures SET stale=1 WHERE owner=? AND server_id IS NOT NULL",
            [owner],
        )?;
    }
    for id in protected {
        tx.execute(
            "UPDATE captures SET stale=0 WHERE owner=? AND server_id=?",
            params![owner, id],
        )?;
    }
    let mut modified = Refresh::Rows(HashSet::new());
    let mut replaceable = tx.prepare_cached(
        "SELECT local_id FROM captures WHERE owner=? AND server_id=? AND created_us=? AND mutation IS NULL"
    )?;
    // A repeated page still clears stale markers. Only exact matches may
    // reuse the projection: URLs and legacy snapshots can change at equal revision.
    let mut unchanged = tx.prepare_cached(
        "UPDATE captures SET stale=0 WHERE owner=? AND server_id=? AND mutation IS NULL
         AND created_us=? AND input_type=? AND content=? AND delivery=?",
    )?;
    for item in page.items {
        let f = &item.fragment;
        if unchanged.execute(params![
            owner,
            f.id,
            item.created_at.timestamp_micros(),
            item.input_type,
            item.content,
            serde_json::to_string(&Delivery::Synced(f.clone())).map_err(|_| Error::Storage)?
        ])? == 1
        {
            continue;
        }
        if let Refresh::Rows(ids) = &mut modified {
            let local: Option<String> = replaceable
                .query_row(
                    params![owner, f.id, item.created_at.timestamp_micros()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(local) = local {
                ids.insert(Uuid::parse_str(&local).map_err(|_| Error::Storage)?);
            } else {
                modified = Refresh::All;
            }
        }
        let changed = protected.contains(&f.id);
        merge_snapshot(tx, owner, item, changed)?;
    }
    if page.has_more {
        return Ok((Vec::new(), modified));
    }
    let mut delete=tx.prepare("DELETE FROM captures WHERE owner=? AND stale=1 AND server_id IS NOT NULL AND mutation IS NULL RETURNING server_id")?;
    let removed = delete
        .query_map([owner], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !removed.is_empty() {
        modified = Refresh::All;
    }
    Ok((removed, modified))
}

impl State {
    pub fn publish(&self, change: impl FnOnce(&mut Timeline)) {
        self.updates.send_modify(|snapshot| {
            let next = Arc::make_mut(snapshot);
            change(next);
            next.revision += 1;
        });
    }

    pub fn write(
        &mut self,
        change: impl FnOnce(&Transaction, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.write_with(
            |tx, owner| {
                change(tx, owner)?;
                Ok(Refresh::All)
            },
            |_| {},
        )
    }

    // Editing text does not change the sort key. When no other write is
    // queued or blocked, the edited row determines the entire write queue.
    // Keep other records' analysis polls. Fall back for competing writes.
    pub fn edit(
        &mut self,
        id: Uuid,
        change: impl FnOnce(&Transaction, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let current = self.updates.borrow().clone();
        let writes = &current.writes;
        if current.has_mutation_errors()
            || current.pending_count() > 1
            || writes.next.as_ref().is_some_and(|w| w.id != id)
        {
            return self.write(change);
        }
        let Some(index) = current.entries.iter().position(|e| e.local_id == id) else {
            return self.write(change);
        };
        let tx = self.db.transaction()?;
        change(&tx, &self.owner)?;
        let (mut rows, mut updated) = read(&tx, &self.owner, Some(id))?;
        let entry = rows.pop().ok_or(Error::Storage)?;
        updated.analyzing.clone_from(&writes.analyzing);
        if let Delivery::Synced(f) = &current.entries[index].delivery
            && let Some(version) = f.content_version
        {
            updated.analyzing.remove(&(f.id.clone(), version));
        }
        tx.commit()?;
        drop(current);
        self.publish(|next| {
            Arc::make_mut(&mut next.entries)[index] = entry;
            next.writes = updated;
            next.storage_error = false;
        });
        Ok(())
    }

    pub fn write_with(
        &mut self,
        change: impl FnOnce(&Transaction, &str) -> Result<Refresh, Error>,
        finish: impl FnOnce(&mut Timeline),
    ) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        let modified = change(&tx, &self.owner)?;
        let mut replacements = Vec::new();
        let projection = match modified {
            Refresh::All => Some(read(&tx, &self.owner, None)?),
            Refresh::Rows(mut ids) => {
                if !ids.is_empty() {
                    let current = self.updates.borrow();
                    for (index, old) in current.entries.iter().enumerate() {
                        if !ids.remove(&old.local_id) {
                            continue;
                        }
                        let (mut rows, status) = read(&tx, &self.owner, Some(old.local_id))?;
                        replacements.push((
                            index,
                            rows.pop().ok_or(Error::Storage)?,
                            status.analyzing,
                        ));
                        if ids.is_empty() {
                            break;
                        }
                    }
                }
                if ids.is_empty() {
                    None
                } else {
                    Some(read(&tx, &self.owner, None)?)
                }
            }
        };
        tx.commit()?;
        cleanup::drain(&self.db);
        self.publish(|next| {
            if let Some((entries, writes)) = projection {
                next.writes = writes;
                next.entries = Arc::new(entries);
            } else if !replacements.is_empty() {
                let entries = Arc::make_mut(&mut next.entries);
                for (index, entry, polls) in replacements {
                    if let Delivery::Synced(f) = &entries[index].delivery
                        && let Some(version) = f.content_version
                    {
                        next.writes.analyzing.remove(&(f.id.clone(), version));
                    }
                    next.writes.analyzing.extend(polls);
                    entries[index] = entry;
                }
            }
            next.storage_error = false;
            finish(next);
        });
        Ok(())
    }
}

// A read of a frozen creation is also proof that POST committed. Bind
// the existing row before merging so its edits, attachments and tombstone
// never compete with a second editable copy.
pub fn merge_snapshot(
    tx: &Transaction,
    owner: &str,
    item: PageItem,
    changed: bool,
) -> Result<(), Error> {
    let f = &item.fragment;
    let cached: Option<(i64, i64, bool)> = tx
        .query_row(
            "SELECT coalesce(json_extract(delivery,'$.Synced.content_version'),0),
                coalesce(json_extract(delivery,'$.Synced.revision'),0), mutation IS NOT NULL
         FROM captures WHERE owner=? AND server_id=?",
            params![owner, f.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut local = Uuid::new_v4();
    if let Some((version, revision, dirty)) = cached {
        // Old snapshots still prove existence for full traversal cleanup.
        // Legacy snapshots without revision retain content-version ordering.
        let order = if revision > 0 {
            f.revision.cmp(&revision)
        } else {
            (f.content_version.unwrap_or(0), f.revision).cmp(&(version, 0))
        };
        if dirty || order.is_lt() || changed && order.is_eq() {
            tx.execute("UPDATE captures SET stale=0,created_ms=?,created_us=? WHERE owner=? AND server_id=?",
                params![item.created_at.timestamp_millis(), item.created_at.timestamp_micros(),owner,f.id])?;
            return Ok(());
        }
    } else if changed {
        // A newer deletion won the race.
        return Ok(());
    } else if let Ok(id) = Uuid::parse_str(&f.id) {
        // SQLite local IDs are global to the device, remote IDs are account scoped.
        // Never bind a different owner's row when two accounts use the same UUID.
        let existing: Option<bool> = tx
            .query_row(
                "SELECT owner=? AND server_id IS NULL AND frozen_text IS NOT NULL
                AND json_type(delivery,'$.Pending') IS NOT NULL
             FROM captures WHERE local_id=?",
                params![owner, f.id],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            None => local = id,
            Some(true) => {
                set(tx, owner, id, Delivery::Synced(f.clone()))?;
                tx.execute("UPDATE captures SET created_ms=?,created_us=?,stale=0 WHERE owner=? AND local_id=?",
                    params![item.created_at.timestamp_millis(),item.created_at.timestamp_micros(),owner,f.id])?;
            }
            Some(false) => {}
        }
    }
    let remote = f.id.clone();
    tx.execute(
        "INSERT INTO captures
            (local_id,owner,content,created_ms,created_us,input_type,delivery,server_id)
            VALUES (?,?,?,?,?,?,?,?)
            ON CONFLICT(owner,server_id) DO UPDATE SET content=excluded.content,
              created_ms=excluded.created_ms,created_us=excluded.created_us,
              input_type=excluded.input_type,delivery=excluded.delivery,stale=0
              WHERE captures.mutation IS NULL",
        params![
            local.to_string(),
            owner,
            item.content,
            item.created_at.timestamp_millis(),
            item.created_at.timestamp_micros(),
            item.input_type,
            serde_json::to_string(&Delivery::Synced(item.fragment)).map_err(|_| Error::Storage)?,
            remote
        ],
    )?;
    Ok(())
}
