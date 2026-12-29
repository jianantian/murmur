use murmur_core::*;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

fn account(n: u8) -> AccountId {
    AccountId::parse(&format!("0198a4c0-15e7-7000-8000-00000000000{n}")).unwrap()
}

struct Call {
    key: Uuid,
    text: String,
    reply: oneshot::Sender<Result<Fragment, UploadError>>,
}
struct Fake(AccountId, mpsc::UnboundedSender<Call>);

#[async_trait::async_trait]
impl Remote for Fake {
    fn account(&self) -> AccountId {
        self.0
    }
    async fn upload_voice(&self, _: Uuid, _: &[u8]) -> Result<PageItem, UploadError> {
        panic!("unexpected voice upload")
    }
    async fn list(&self, _: Option<&str>) -> Result<Page, UploadError> {
        panic!("unexpected page request")
    }
    async fn create(&self, key: Uuid, text: &str) -> Result<Fragment, UploadError> {
        let (reply, result) = oneshot::channel();
        self.1
            .send(Call {
                key,
                text: text.into(),
                reply,
            })
            .unwrap();
        result.await.unwrap()
    }
}

async fn login(client: &Client, n: u8) -> (Session, mpsc::UnboundedReceiver<Call>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        client
            .sign_in(Arc::new(Fake(account(n), tx)))
            .await
            .unwrap(),
        rx,
    )
}

async fn receive(rx: &mut mpsc::UnboundedReceiver<Call>) -> Call {
    timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

async fn wait(session: &Session, check: impl Fn(&Timeline) -> bool) -> Arc<Timeline> {
    timeout(Duration::from_secs(3), async {
        let mut stream = session.watch_timeline();
        let mut view = stream.snapshot();
        while !check(&view) {
            view = stream.changed().await.unwrap();
        }
        view
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn guest_commit_restart_and_replay_lost_response() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.db");
    let client = Client::open(&path).await.unwrap();
    let guest = client.guest().await.unwrap();
    let mut stream = guest.watch_timeline();
    assert_eq!(guest.capture_text("  ".into()).await, Err(Error::Empty));
    let id = guest.capture_text("  念头一  ".into()).await.unwrap();
    assert_eq!(id.get_version_num(), 4);
    assert_eq!(stream.changed().await.unwrap().pending_count(), 1);
    drop(client);
    assert!(stream.snapshot().closed);
    let client = Client::open(&path).await.unwrap();
    assert_eq!(
        client
            .guest()
            .await
            .unwrap()
            .watch_timeline()
            .snapshot()
            .entries[0]
            .local_id,
        id
    );
    let (a, mut calls) = login(&client, 1).await;
    let first = receive(&mut calls).await;
    assert_eq!(first.key, id);
    assert_eq!(first.text, "念头一");
    first.reply.send(Err(UploadError::Transient)).unwrap();
    wait(&a, |v| {
        matches!(v.entries[0].delivery, Delivery::Pending { attempts: 1, .. })
    })
    .await;
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (a, mut calls) = login(&client, 1).await;
    let replay = receive(&mut calls).await;
    assert_eq!((replay.key, replay.text), (id, first.text));
    let fragment = Fragment {
        revision: 0,
        content_version: Some(1),
        id: "remote".into(),
        title: "".into(),
        tags: vec![],
        spine_analysis_enabled: true,
        thread_id: None,
        enrichment_status: Enrichment::Failed,
        media: vec![],
    };
    replay.reply.send(Ok(fragment.clone())).unwrap();
    let view = wait(&a, |v| v.pending_count() == 0).await;
    assert_eq!(view.entries.len(), 1);
    assert_eq!(view.entries[0].delivery, Delivery::Synced(fragment));
    assert_eq!(a.retry(id).await, Err(Error::NotRetryable));
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (a, _) = login(&client, 1).await;
    assert_eq!(a.watch_timeline().snapshot().pending_count(), 0);
}

#[tokio::test]
async fn switch_during_upload_revokes_old_handles_and_keeps_owner() {
    let client = Client::open(":memory:").await.unwrap();
    let guest = client.guest().await.unwrap();
    let id = guest.capture_text("private".into()).await.unwrap();
    let (a, mut calls) = login(&client, 1).await;
    let mut old = a.watch_timeline();
    let pending = receive(&mut calls).await;
    let (b, mut b_calls) = login(&client, 2).await;
    assert!(old.snapshot().closed);
    assert!(old.snapshot().entries.is_empty());
    assert_eq!(
        a.capture_text("late".into()).await,
        Err(Error::SessionChanged)
    );
    let _ = pending.reply.send(Err(UploadError::Conflict));
    assert!(b.watch_timeline().snapshot().entries.is_empty());
    let b_id = b.capture_text("B".into()).await.unwrap();
    let _b_pending = receive(&mut b_calls).await;
    assert_eq!(_b_pending.key, b_id);
    assert!(
        client
            .guest()
            .await
            .unwrap()
            .watch_timeline()
            .snapshot()
            .entries
            .is_empty()
    );
    let (a, mut calls) = login(&client, 1).await;
    let resumed = receive(&mut calls).await;
    assert_eq!(resumed.key, id);
    resumed.reply.send(Err(UploadError::Conflict)).unwrap();
    wait(&a, |v| v.entries[0].delivery == Delivery::Conflict).await;
    assert_eq!(a.retry(id).await, Err(Error::NotRetryable));
    a.capture_text("next".into()).await.unwrap();
    let next = receive(&mut calls).await;
    assert_eq!(next.text, "next");
    next.reply.send(Err(UploadError::Unauthorized)).unwrap();
    wait(&a, |v| v.needs_login).await;
}

#[tokio::test]
async fn failed_write_never_publishes_a_phantom_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.db");
    let client = Client::open(&path).await.unwrap();
    let guest = client.guest().await.unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON captures BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    assert_eq!(
        guest.capture_text("keep draft".into()).await,
        Err(Error::Storage)
    );
    assert!(guest.watch_timeline().snapshot().entries.is_empty());
    db.execute_batch("DROP TRIGGER fail").unwrap();
    guest.capture_text("try again".into()).await.unwrap();
    assert_eq!(guest.watch_timeline().snapshot().revision, 1);
}

#[tokio::test]
async fn concurrent_submits_are_durable_and_distinct() {
    let client = Client::open(":memory:").await.unwrap();
    let guest = client.guest().await.unwrap();
    let (a, b) = tokio::join!(
        guest.capture_text("same".into()),
        guest.capture_text("same".into())
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(guest.watch_timeline().snapshot().pending_count(), 2);
}

#[tokio::test]
async fn cold_preview_only_shows_guest_notes_until_account_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.db");
    let client = Client::open(&path).await.unwrap();
    let (owner, _uploads) = login(&client, 1).await;
    let private_id = owner.capture_text("private".into()).await.unwrap();
    client.guest().await.unwrap();
    drop(client);

    let client = Client::open(&path).await.unwrap();
    assert!(client.cached_entries().await.unwrap().is_empty());
    let guest = client.guest().await.unwrap();
    let guest_id = guest.capture_text("guest".into()).await.unwrap();
    drop(client);

    let client = Client::open(&path).await.unwrap();
    let preview = client.cached_entries().await.unwrap();
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0].local_id, guest_id);
    let (restored, _uploads) = login(&client, 1).await;
    let timeline = restored.watch_timeline().snapshot();
    assert!(
        timeline
            .entries
            .iter()
            .any(|entry| entry.local_id == private_id)
    );
}
