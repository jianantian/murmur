//! Window-local projections. The session owns network access, pagination and SQLite.
use crate::store::Capture;
use murmur_core::{
    Delivery, EditConflict, Entry, Error, Fragment, SyncState, UploadError, WriteKind,
    library::{Listing, ThreadDetail},
};
use nsh_core::prelude::*;
use std::sync::Arc;

fn message(error: Error) -> &'static str {
    match error {
        Error::Library(UploadError::Unauthorized) => "error.library.unauthorized",
        Error::Library(UploadError::NotFound) => "error.library.not_found",
        Error::NotRetryable => "error.library.not_retryable",
        Error::Storage => "error.library.storage",
        _ => "error.library.network",
    }
}

/// Requests belong to the tab or page, even if the initiating button disappears.
#[derive(Clone, Copy)]
pub struct Request {
    owner: Owner,
    pub busy: Signal<bool>,
    pub error: Signal<&'static str>,
    pub unauthorized: Signal<bool>,
}
impl Request {
    pub fn new() -> Self {
        Self {
            owner: Owner::current(),
            busy: signal(false),
            error: signal(""),
            unauthorized: signal(false),
        }
    }
    pub fn run(self, job: impl Future<Output = Result<(), Error>> + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set("");
        self.unauthorized.set(false);
        self.owner.run(|| {
            spawn(async move {
                let result = job.await;
                if !self.busy.try_set(false) {
                    return;
                }
                if let Err(e) = result {
                    self.unauthorized
                        .set(matches!(e, Error::Library(UploadError::Unauthorized)));
                    self.error.set(message(e));
                }
            })
        });
    }
}

pub struct Pages<T: 'static> {
    listing: Stored<Option<Listing<T>>>,
    pub rows: Signal<Arc<Vec<T>>>,
    pub more: Signal<bool>,
    pub request: Request,
    pub paging: Signal<bool>,
}
impl<T> Copy for Pages<T> {}
impl<T> Clone for Pages<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: serde::de::DeserializeOwned + Clone + PartialEq + 'static> Pages<T> {
    pub fn new_cached(list: Listing<T>, initial: Arc<Vec<T>>) -> Self {
        Self {
            listing: stored(Some(list)),
            rows: signal(initial),
            more: signal(false),
            request: Request::new(),
            paging: signal(false),
        }
    }
    pub fn fetch(self, more: bool) {
        if self.request.busy.get_untracked() || more && !self.more.get_untracked() {
            return;
        }
        self.paging.set(more);
        self.request.run(async move {
            let Some(mut listing) = self.listing.with(|s| s.take()) else {
                return Ok(());
            };
            let result = if more {
                listing.load_more().await
            } else {
                listing.refresh().await
            };
            if result.is_ok() {
                self.more.set(listing.has_more());
                self.rows.set(Arc::new(listing.items().to_vec()));
            }
            self.listing.replace(Some(listing));
            result
        });
    }
    pub fn next(self) {
        if self.request.error.get_untracked().is_empty() {
            self.fetch(true);
        }
    }
}

#[derive(Clone, Copy)]
pub struct Topic {
    pub data: Signal<Option<ThreadDetail>>,
    pub request: Request,
    id: Stored<String>,
}
impl Topic {
    pub fn new(state: Capture, id: &str) -> Self {
        let topic = Self {
            data: signal(None),
            request: Request::new(),
            id: stored(id.to_owned()),
        };
        topic.load(state, false);
        topic
    }
    pub fn load(self, state: Capture, regenerate: bool) {
        let Some(session) = state.session.get() else {
            return;
        };
        self.request.run(async move {
            let id = self.id.get();
            if regenerate {
                session.refresh_thread(&id).await?;
                state.cache.thread_revision.update(|n| *n += 1);
            }
            self.data.set(Some(session.thread(&id).await?));
            Ok(())
        });
    }
}

/// During a conflict the server title and tags describe the other version.
pub fn display_fragment(entry: &Entry) -> Option<&Fragment> {
    match &entry.delivery {
        Delivery::Synced(f) if entry.conflict.is_none() && !entry.remote_deleted => Some(f),
        _ => None,
    }
}

pub fn tag_query(query: &str) -> &str {
    query.strip_prefix('#').unwrap_or(query).trim()
}

/// The query is trimmed and lowercased once per search. Keep literal hashtags
/// in the body searchable even when no analysis metadata is available.
pub fn matches_search(entry: &Entry, query: &str) -> bool {
    if query.is_empty() || entry.text.to_lowercase().contains(query) {
        return true;
    }
    let tag_query = tag_query(query);
    display_fragment(entry).is_some_and(|f| {
        f.title.to_lowercase().contains(query)
            || (!tag_query.is_empty()
                && f.tags.iter().any(|t| t.to_lowercase().contains(tag_query)))
    })
}

pub fn sync_label(entry: &Entry) -> Option<&'static str> {
    Some(match entry.sync {
        SyncState::RemoteDeleted => "sync_label.remote_deleted",
        SyncState::EditConflict => "sync_label.edit_conflict",
        SyncState::CreateConflict => "sync_label.create_conflict",
        SyncState::Failed(WriteKind::UploadImage) => "sync_label.upload_image_failed",
        SyncState::Failed(WriteKind::Create) => "sync_label.create_failed",
        SyncState::Failed(WriteKind::Edit) => "sync_label.edit_failed",
        SyncState::Failed(WriteKind::Delete) => "sync_label.delete_failed",
        SyncState::Failed(WriteKind::Reconcile) => "sync_label.reconcile_failed",
        SyncState::Backoff(_) => "sync_label.backoff",
        _ => return None,
    })
}

/// Freeze the version at confirmation open, even if the timeline refreshes.
#[derive(Clone, Copy, PartialEq)]
pub struct DeleteTarget {
    pub local_id: murmur_core::Uuid,
    version: Option<i64>,
    remote_deleted: bool,
}

impl DeleteTarget {
    pub fn capture(state: Capture, local_id: murmur_core::Uuid) -> Option<Self> {
        state.snapshot.with_untracked(|s| {
            let entry = s.entries.iter().find(|e| e.local_id == local_id)?;
            let version = match &entry.delivery {
                Delivery::Synced(f) => f.content_version,
                _ => None,
            };
            Some(Self {
                local_id,
                version,
                remote_deleted: entry.remote_deleted,
            })
        })
    }

    pub fn requires_confirmation(self, state: Capture) -> bool {
        self.remote_deleted
            || state.snapshot.with_untracked(|s| {
                s.entries
                    .iter()
                    .find(|e| e.local_id == self.local_id)
                    .is_none_or(|e| {
                        e.remote_deleted
                            || e.conflict.is_some()
                            || e.sync == murmur_core::SyncState::CreateConflict
                    })
            })
    }
    pub fn blocked_by_draft(self, state: Capture) -> bool {
        if !self.remote_deleted && state.journal.get(&self.local_id.to_string()).is_some() {
            state.notify(None, "toast.unsaved_edit_blocks_delete");
            return true;
        }
        false
    }

    pub async fn apply(
        self,
        session: &murmur_core::Session,
    ) -> Result<Option<murmur_core::Uuid>, Error> {
        if self.remote_deleted {
            session.delete_record(self.local_id).await.map(|_| None)
        } else {
            session.archive_record(self.local_id, self.version).await
        }
    }
}

#[derive(Clone, Copy)]
pub struct Record {
    local_id: Stored<murmur_core::Uuid>,
    pub confirm: Signal<Option<DeleteTarget>>,
    pub draft: Signal<String>,
    pub composing: Signal<bool>,
    pub saved: Signal<bool>,
    pub request: Request,
}
#[derive(Clone, PartialEq)]
pub struct RecordData {
    pub sync: SyncState,
    pub has_images: bool,
    pub fragment: Option<Fragment>,
    pub text: String,
    pub created_ms: i64,
    pub conflict: Option<EditConflict>,
    pub remote_deleted: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum EditBase {
    Local,
    Synced(Option<i64>),
    Resolve(i64),
}
pub enum Edit {
    Retry(SyncState),
    CancelDelete,
    Read,
    Update(EditBase, String),
    Participation(bool),
    Delete(DeleteTarget),
    SaveAsNew(String),
}
impl Record {
    pub fn new(state: Capture, serial: u64, local_id: murmur_core::Uuid, confirm: bool) -> Self {
        let record = Self {
            local_id: stored(local_id),
            confirm: signal(if confirm {
                DeleteTarget::capture(state, local_id)
            } else {
                None
            }),
            draft: signal(String::new()),
            composing: signal(false),
            saved: signal(false),
            request: Request::new(),
        };
        if record.remote_id(state).is_some() {
            record.apply(state, serial, Edit::Read);
        }
        record
    }
    pub fn read(self, state: Capture) -> Option<RecordData> {
        let local_id = self.local_id.get();
        state.snapshot.with(|s| {
            s.entries.iter().find_map(|e| {
                (e.local_id == local_id).then(|| RecordData {
                    sync: e.sync,
                    has_images: !e.media.is_empty(),
                    fragment: display_fragment(e).cloned(),
                    text: e.text.clone(),
                    created_ms: e.created_ms,
                    conflict: e.conflict.clone(),
                    remote_deleted: e.remote_deleted,
                })
            })
        })
    }
    fn remote_id(self, state: Capture) -> Option<String> {
        if !state.signed_in.get_untracked() || state.snapshot.with_untracked(|s| s.needs_login) {
            return None;
        }
        let local_id = self.local_id.get();
        state.snapshot.with_untracked(|s| {
            s.entries.iter().find_map(|e| {
                if e.local_id == local_id
                    && !e.sync.needs_attention()
                    && let Delivery::Synced(f) = &e.delivery
                {
                    return Some(f.id.clone());
                }
                None
            })
        })
    }
    pub fn apply(self, state: Capture, serial: u64, edit: Edit) {
        let Some(session) = state.session.get() else {
            return;
        };
        let local_id = self.local_id.get();
        self.request.run(async move {
            match edit {
                Edit::Retry(expected) => {
                    session.retry_if(local_id, expected).await?;
                    if expected == SyncState::Failed(WriteKind::Delete) {
                        state.leave(serial);
                    }
                }
                Edit::CancelDelete => {
                    session.cancel_delete(local_id).await?;
                }
                Edit::Read => {
                    if let Some(id) = self.remote_id(state) {
                        session.refresh_fragment(&id).await?;
                    }
                }
                Edit::Update(base, content) => {
                    self.saved.set(false);
                    match base {
                        EditBase::Local => session.update_record(local_id, &content).await?,
                        EditBase::Synced(version) => {
                            session
                                .update_record_at(local_id, version, &content)
                                .await?
                        }
                        EditBase::Resolve(version) => {
                            session.resolve_edit(local_id, version, &content).await?
                        }
                    }
                    state.journal.put(state, local_id.to_string(), None);
                    if !self.draft.try_set(content) {
                        return Ok(());
                    }
                    dismiss_keyboard();
                    state.cache.thread_revision.update(|n| *n += 1);
                    self.flash_saved();
                }
                Edit::Participation(enabled) => {
                    if let Some(id) = self.remote_id(state) {
                        session.set_spine_participation(&id, enabled).await?;
                    }
                }
                Edit::SaveAsNew(text) => {
                    let new_id = session.save_as_new(local_id, &text).await?;
                    state.cache.thread_revision.update(|n| *n += 1);
                    if serial == 0 {
                        state.nav.selected_record.set(Some(new_id));
                    } else {
                        state.leave(serial);
                    }
                }
                Edit::Delete(target) => {
                    if target.blocked_by_draft(state) {
                        self.confirm.set(None);
                        return Ok(());
                    }
                    if let Some(token) = target.apply(&session).await? {
                        state.notify(Some(token), "toast.moved_to_afterthoughts");
                    }
                    state.cache.thread_revision.update(|n| *n += 1);
                    state.leave(serial);
                }
            }
            Ok(())
        });
    }
    fn flash_saved(self) {
        self.saved.set(true);
        self.request.owner.run(|| {
            spawn(async move {
                let _ =
                    background(tokio::time::sleep(std::time::Duration::from_millis(1400))).await;
                self.saved.set(false);
            })
        });
    }
}
