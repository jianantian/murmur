#![doc = include_str!("../README.md")]
//! UI-independent text capture. Use one Client per database, from a Tokio runtime.
pub mod auth;
mod http;
pub mod library;
pub mod spines;
pub mod telemetry;
mod timeline;
pub mod voice;
pub use timeline::{Loading, Page, PageItem};
mod afterthoughts;
pub use afterthoughts::Afterthought;
mod cleanup;
mod drafts;
pub use drafts::{Drafts, SavedDraft};
mod mutations;
pub use mutations::{SyncState, WriteKind, WriteStatus};
mod store;
mod sync;

pub use http::{Credentials, HttpRemote, set_voice_backflow_enabled, voice_backflow_enabled};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, task};
pub use uuid::Uuid;

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("empty text")]
    Empty,
    #[error("session changed")]
    SessionChanged,
    #[error("local storage unavailable")]
    Storage,
    #[error("invalid account or API origin")]
    Configuration,
    #[error("record cannot be retried")]
    NotRetryable,
    #[error("a page is already being fetched")]
    Busy,
    #[error("sign in required")]
    Guest,
    #[error("page request failed: {0:?}")]
    Page(UploadError),
    #[error("invalid timeline page")]
    InvalidPage,
    #[error("library request failed: {0:?}")]
    Library(UploadError),
    #[error("invalid library input")]
    InvalidInput,
    #[error("invalid library response")]
    InvalidResponse,
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccountId(Uuid);

impl AccountId {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let id = Uuid::parse_str(value).map_err(|_| Error::Configuration)?;
        if id.get_version_num() != 7
            || id.get_variant() != uuid::Variant::RFC4122
            || id.to_string() != value
        {
            return Err(Error::Configuration);
        }
        Ok(Self(id))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadError {
    NotFound,
    Transient,
    Unauthorized,
    Conflict,
    Rejected,
}

/// The trusted host supplies a remote bound to one verified account.
/// Never fall back to a different active account while refreshing credentials.
#[async_trait::async_trait]
pub trait Remote: Send + Sync + 'static {
    fn account(&self) -> AccountId;
    async fn library(&self, _request: &library::Request) -> Result<serde_json::Value, UploadError> {
        Err(UploadError::Rejected)
    }
    async fn stream_voice(&self, _input: voice::StreamInput) -> Option<String> {
        None
    }
    async fn save_transcript(&self, _key: Uuid, _text: &str) -> Result<PageItem, UploadError> {
        Err(UploadError::Rejected)
    }
    async fn upload_voice(&self, key: Uuid, wav: &[u8]) -> Result<PageItem, UploadError>;
    async fn list(&self, cursor: Option<&str>) -> Result<Page, UploadError>;
    async fn create(&self, key: Uuid, text: &str) -> Result<Fragment, UploadError>;
    async fn create_with_voice(
        &self,
        key: Uuid,
        text: &str,
        input_type: &str,
        _voice_session_ids: &[String],
    ) -> Result<Fragment, UploadError> {
        if input_type == "voice" {
            self.save_transcript(key, text)
                .await
                .map(|item| item.fragment)
        } else {
            self.create(key, text).await
        }
    }
    async fn upload_image(
        &self,
        _bytes: Vec<u8>,
        _filename: &str,
        _mime_type: &str,
        _width: Option<u32>,
        _height: Option<u32>,
    ) -> Result<UploadedMedia, UploadError> {
        Err(UploadError::Rejected)
    }
    async fn create_with_attachments(
        &self,
        key: Uuid,
        text: &str,
        input_type: &str,
        voice_session_ids: &[String],
        media_ids: &[String],
    ) -> Result<Fragment, UploadError> {
        if !media_ids.is_empty() {
            return Err(UploadError::Rejected);
        }
        self.create_with_voice(key, text, input_type, voice_session_ids)
            .await
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaAttachment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalImage {
    pub local_path: String,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// One local submission. Voice session IDs link the edited text to ASR utterances.
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureDraft {
    pub text: String,
    pub voice_session_ids: Vec<String>,
    pub images: Vec<LocalImage>,
}

impl CaptureDraft {
    pub const MAX_IMAGES: usize = 9;

    fn input_type(&self) -> &'static str {
        if !self.text.is_empty() && !self.voice_session_ids.is_empty() {
            "voice"
        } else if !self.images.is_empty() {
            "image"
        } else {
            "text"
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct UploadedMedia {
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Enrichment {
    Pending,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fragment {
    /// Snapshot order, including non-text changes. Zero marks pre-v8 data.
    #[serde(default)]
    pub revision: i64,
    /// Absent in cached records written before conditional edits.
    #[serde(default)]
    pub content_version: Option<i64>,
    pub id: String,
    pub title: String,
    pub tags: Vec<String>,
    #[serde(default = "participates_by_default")]
    pub spine_analysis_enabled: bool,
    pub thread_id: Option<String>,
    pub enrichment_status: Enrichment,
    #[serde(default)]
    pub media: Vec<MediaAttachment>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Delivery {
    Pending { attempts: u32, due_ms: u64 },
    Synced(Fragment),
    Conflict,
    Rejected,
}

impl Delivery {
    fn ready() -> Self {
        Self::Pending {
            attempts: 0,
            due_ms: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditConflict {
    pub text: String,
    pub content_version: i64,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Operation state, independent of server metadata and AI analysis.
    pub sync: SyncState,
    /// The remote row disappeared while a local edit was outstanding.
    pub remote_deleted: bool,
    /// Server text retained alongside the local draft until explicitly resolved.
    pub conflict: Option<EditConflict>,
    pub local_id: Uuid,
    pub text: String,
    pub created_ms: i64,
    pub input_type: String,
    pub delivery: Delivery,
    pub media: Vec<MediaAttachment>,
}

#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub writes: WriteStatus,
    pub generation: u64,
    pub revision: u64,
    pub entries: Arc<Vec<Arc<Entry>>>,
    pub loading: Option<Loading>,
    pub page_error: Option<Error>,
    pub has_more: bool,
    /// False for a freshly opened cache, even before the first page is requested.
    pub history_complete: bool,
    pub needs_login: bool,
    pub storage_error: bool,
    pub closed: bool,
}

fn participates_by_default() -> bool {
    true
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

struct State {
    db: rusqlite::Connection,
    owner: String,
    generation: u64,
    updates: watch::Sender<Arc<Timeline>>,
    worker: Option<task::JoinHandle<()>>,
    readers: Vec<tokio::sync::mpsc::UnboundedSender<String>>,
    mic: Arc<tokio::sync::Semaphore>,
    telemetry: Option<telemetry::TelemetryClient>,
}

impl State {
    // Each in-flight cache read only needs the IDs changed after it began.
    // Registration and receipt application share the SQLite lock.
    fn observe_cache(&mut self) -> tokio::sync::mpsc::UnboundedReceiver<String> {
        self.readers.retain(|reader| !reader.is_closed());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.readers.push(tx);
        rx
    }

    fn cache_changed(&mut self, id: &str) {
        self.readers
            .retain(|reader| reader.send(id.to_owned()).is_ok());
    }

    fn revoke(&mut self) {
        self.readers.clear();
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
        self.updates.send_replace(Arc::new(Timeline {
            generation: self.generation,
            closed: true,
            ..Default::default()
        }));
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.revoke();
    }
}

/// Clones share the same SQLite connection, worker and session generation.
#[derive(Clone)]
pub struct Client(Arc<Mutex<State>>);

#[derive(Clone)]
pub struct Session {
    display_name: Option<Arc<str>>,
    remote: Option<Weak<dyn Remote>>,
    account: Option<AccountId>,
    library: tokio::sync::mpsc::Sender<library::Job>,
    reads: Arc<tokio::sync::Semaphore>,
    pages: timeline::Requests,
    voice: tokio::sync::mpsc::Sender<voice::Upload>,
    mic: Arc<tokio::sync::Semaphore>,
    state: Weak<Mutex<State>>,
    generation: u64,
    updates: watch::Receiver<Arc<Timeline>>,
}

impl Client {
    pub async fn open(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        let db = task::spawn_blocking(move || store::open(path))
            .await
            .map_err(|_| Error::Storage)??;
        Ok(Self(Arc::new(Mutex::new(State {
            db,
            owner: String::new(),
            generation: 0,
            updates: watch::channel(Arc::default()).0,
            worker: None,
            readers: Vec::new(),
            mic: Arc::new(tokio::sync::Semaphore::new(1)),
            telemetry: None,
        }))))
    }

    /// Attach a telemetry client so background sync workers can report real network upload metrics.
    pub fn set_telemetry(&self, telemetry: telemetry::TelemetryClient) {
        if let Ok(mut s) = self.0.lock() {
            s.telemetry = Some(telemetry);
        }
    }

    pub async fn guest(&self) -> Result<Session, Error> {
        self.switch(None).await
    }

    /// Previews guest notes only. Account notes become visible through a verified session.
    pub async fn cached_entries(&self) -> Result<Vec<Entry>, Error> {
        let state = self.0.clone();
        task::spawn_blocking(move || {
            let s = state.lock().map_err(|_| Error::Storage)?;
            store::cached_preview(&s.db)
        })
        .await
        .map_err(|_| Error::Storage)?
    }

    /// Call only after the host has verified the login. Claims unbound guest rows atomically.
    pub async fn sign_in(&self, remote: Arc<dyn Remote>) -> Result<Session, Error> {
        self.switch(Some(remote)).await
    }

    async fn switch(&self, remote: Option<Arc<dyn Remote>>) -> Result<Session, Error> {
        let state = self.0.clone();
        task::spawn_blocking(move || {
            let mut s = state.lock().map_err(|_| Error::Storage)?;
            s.revoke();
            s.generation += 1;
            let account = remote.as_ref().map(|r| r.account());
            let owner = account.map(|id| id.0.to_string()).unwrap_or_default();
            let (entries, writes) = store::bind(&mut s.db, &owner)?;
            s.owner = owner;
            let (tx, updates) = watch::channel(Arc::new(Timeline {
                generation: s.generation,
                entries: Arc::new(entries),
                writes,
                ..Default::default()
            }));
            s.updates = tx;
            let (pages, requests) = timeline::channel();
            let (voice, uploads) = tokio::sync::mpsc::channel(1);
            let (library, jobs) = tokio::sync::mpsc::channel(16);
            let session = Session {
                display_name: None,
                remote: remote.as_ref().map(Arc::downgrade),
                library,
                voice,
                mic: s.mic.clone(),
                reads: Arc::new(tokio::sync::Semaphore::new(4)),
                pages,
                account,
                state: Arc::downgrade(&state),
                generation: s.generation,
                updates,
            };
            if let Some(remote) = remote {
                let telemetry = s.telemetry.clone();
                s.worker = Some(tokio::spawn(sync::run(
                    session.clone(),
                    remote,
                    telemetry,
                    uploads,
                    requests,
                    jobs,
                )));
            }
            Ok(session)
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}

/// Read-only subscription. Never hold a watch borrow across a write.
pub struct Subscription(watch::Receiver<Arc<Timeline>>);
impl Subscription {
    pub fn snapshot(&mut self) -> Arc<Timeline> {
        self.0.borrow_and_update().clone()
    }
    pub async fn changed(&mut self) -> Option<Arc<Timeline>> {
        self.0.changed().await.ok()?;
        Some(self.snapshot())
    }
}

impl Session {
    /// Identity bound to this handle, never a credential. None denotes a guest.
    pub fn account_id(&self) -> Option<AccountId> {
        self.account
    }

    /// Optional presentation metadata from the verified ID token, never an ownership key.
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    pub fn watch_timeline(&self) -> Subscription {
        Subscription(self.updates.clone())
    }

    async fn update<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut State) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let state = self.state.upgrade().ok_or(Error::SessionChanged)?;
        let generation = self.generation;
        task::spawn_blocking(move || {
            let mut s = state.lock().map_err(|_| Error::Storage)?;
            if generation != s.generation {
                return Err(Error::SessionChanged);
            }
            f(&mut s)
        })
        .await
        .map_err(|_| Error::Storage)?
    }

    pub async fn capture_text(&self, text: String) -> Result<Uuid, Error> {
        self.capture(CaptureDraft {
            text,
            ..Default::default()
        })
        .await
    }

    /// Returns the stable local ID only after the entire draft commits.
    pub async fn capture(&self, mut draft: CaptureDraft) -> Result<Uuid, Error> {
        draft.text = draft.text.trim().to_owned();
        if draft.text.is_empty() && draft.images.is_empty() {
            return Err(Error::Empty);
        }
        if draft.images.len() > CaptureDraft::MAX_IMAGES {
            return Err(Error::InvalidInput);
        }
        let id = Uuid::new_v4();
        self.update(move |s| {
            s.write(|tx, owner| {
                store::insert_draft(tx, owner, id, &draft)?;
                // Never clear text typed while this submission was being saved.
                if let Some(saved) = drafts::composer(tx, owner)?
                    && saved.text.trim() == draft.text
                    && saved.images == draft.images
                    && saved.voice_session_ids == draft.voice_session_ids
                {
                    tx.execute(
                        "DELETE FROM editor_drafts WHERE owner=? AND slot=''",
                        [owner],
                    )?;
                }
                Ok(())
            })
        })
        .await?;
        Ok(id)
    }
}
