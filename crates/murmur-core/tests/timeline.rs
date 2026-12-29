use murmur_core::*;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

struct Fetch {
    cursor: Option<String>,
    result: oneshot::Sender<Result<Page, UploadError>>,
}
struct Api(AccountId, mpsc::UnboundedSender<Fetch>);

fn fragment(id: &str) -> Fragment {
    Fragment {
        revision: 0,
        content_version: Some(1),
        id: id.into(),
        title: id.into(),
        tags: vec![],
        spine_analysis_enabled: true,
        thread_id: None,
        enrichment_status: Enrichment::Done,
        media: vec![],
    }
}

fn page(ids: &[&str], cursor: Option<&str>) -> Page {
    Page {
        items: ids
            .iter()
            .map(|id| PageItem {
                fragment: fragment(id),
                content: format!("entry {id}"),
                input_type: "voice".into(),
                created_at: "2026-12-18T12:00:00.000123+08:00".parse().unwrap(),
            })
            .collect(),
        next_cursor: cursor.map(str::to_owned),
        has_more: cursor.is_some(),
    }
}

#[async_trait::async_trait]
impl Remote for Api {
    fn account(&self) -> AccountId {
        self.0
    }
    async fn create(&self, _: Uuid, text: &str) -> Result<Fragment, UploadError> {
        if text == "rejected" {
            return Err(UploadError::Rejected);
        }
        Ok(fragment("mine"))
    }
    async fn upload_voice(&self, _: Uuid, _: &[u8]) -> Result<PageItem, UploadError> {
        panic!("unexpected voice upload")
    }
    async fn library(&self, req: &library::Request) -> Result<serde_json::Value, UploadError> {
        assert_eq!(req.path(), ["fragments", "a"]);
        let mut response = self.list(None).await?;
        let item = response.items.pop().unwrap();
        let mut value = serde_json::to_value(item.fragment).unwrap();
        value["content"] = item.content.into();
        value["input_type"] = item.input_type.into();
        value["created_at"] = item.created_at.to_rfc3339().into();
        Ok(value)
    }
    async fn list(&self, cursor: Option<&str>) -> Result<Page, UploadError> {
        let (result, rx) = oneshot::channel();
        self.1
            .send(Fetch {
                cursor: cursor.map(str::to_owned),
                result,
            })
            .unwrap();
        rx.await.unwrap()
    }
}

type Calls = mpsc::UnboundedReceiver<Fetch>;
async fn login(client: &Client, n: u8) -> (Session, Calls) {
    let (tx, rx) = mpsc::unbounded_channel();
    let account = AccountId::parse(&format!("0198a4c0-15e7-7000-8000-00000000000{n}")).unwrap();
    (
        client.sign_in(Arc::new(Api(account, tx))).await.unwrap(),
        rx,
    )
}
async fn fetch(calls: &mut Calls) -> Fetch {
    timeout(Duration::from_secs(3), calls.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn answer(
    s: &Session,
    calls: &mut Calls,
    cursor: Option<&str>,
    result: Result<Page, UploadError>,
) -> Result<(), Error> {
    let (out, ()) = tokio::join!(
        async {
            if cursor.is_some() {
                s.load_more().await
            } else {
                s.refresh().await
            }
        },
        async {
            let call = fetch(calls).await;
            assert_eq!(call.cursor.as_deref(), cursor);
            call.result.send(result).unwrap();
        }
    );
    out
}
fn view(s: &Session) -> Arc<Timeline> {
    s.watch_timeline().snapshot()
}

#[tokio::test]
async fn overlap_retry_and_complete_traversal_reconcile_cached_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("timeline.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    answer(&s, &mut calls, None, Ok(page(&["c", "b"], Some("next"))))
        .await
        .unwrap();
    let before = view(&s);
    let b = before.entries[1].local_id;
    assert!(before.has_more);
    assert!(!before.history_complete);
    assert_eq!(
        answer(&s, &mut calls, Some("next"), Err(UploadError::Transient)).await,
        Err(Error::Page(UploadError::Transient))
    );
    assert_eq!(view(&s).entries.len(), 2);
    assert!(view(&s).page_error.is_some());
    assert_eq!(
        answer(&s, &mut calls, Some("next"), Ok(page(&["x"], Some("next")))).await,
        Err(Error::InvalidPage)
    );
    let mut more = page(&["b", "a"], None);
    more.items[0].content = "updated".into();
    answer(&s, &mut calls, Some("next"), Ok(more))
        .await
        .unwrap();
    let after = view(&s);
    assert!(!after.has_more);
    assert!(after.page_error.is_none());
    assert_eq!(after.entries.len(), 3);
    assert_eq!(after.entries[1].text, "updated");
    assert_eq!(after.entries[1].local_id, b);
    assert_eq!(after.entries[1].input_type, "voice");
    s.load_more().await.unwrap();
    assert!(calls.is_empty());
    drop(client);

    let client = Client::open(&path).await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    assert_eq!(view(&s).entries.len(), 3);
    assert!(!view(&s).history_complete);
    answer(&s, &mut calls, None, Err(UploadError::Transient))
        .await
        .unwrap_err();
    assert_eq!(view(&s).entries[1].local_id, b);
    answer(&s, &mut calls, None, Ok(page(&["d", "c"], Some("p2"))))
        .await
        .unwrap();
    assert_eq!(view(&s).entries.len(), 4);
    let mut changes = s.watch_timeline();
    s.capture_text("rejected".into()).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while changes.snapshot().pending_count() != 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    answer(&s, &mut calls, Some("p2"), Ok(page(&["b"], None)))
        .await
        .unwrap();
    let latest = view(&s);
    assert!(latest.history_complete);
    assert_eq!(latest.entries.len(), 4);
    assert!(
        latest
            .entries
            .iter()
            .any(|e| e.delivery == Delivery::Rejected)
    );
    assert!(latest.entries.iter().all(|e| e.text != "entry a"));
    assert!(latest.entries.iter().any(|e| e.local_id == b));
}

#[tokio::test]
async fn capture_during_refresh_survives_empty_page_and_keeps_local_id() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    let task = tokio::spawn({
        let s = s.clone();
        async move { s.refresh().await }
    });
    let call = fetch(&mut calls).await;
    assert_eq!(view(&s).loading, Some(Loading::Refresh));
    assert_eq!(s.load_more().await, Err(Error::Busy));
    let id = s.capture_text("offline".into()).await.unwrap();
    // The create may finish before the page captured prior to this save.
    let mut updates = s.watch_timeline();
    timeout(Duration::from_secs(3), async {
        while updates.snapshot().pending_count() != 0 {
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    call.result.send(Ok(page(&[], None))).unwrap();
    task.await.unwrap().unwrap();
    answer(&s, &mut calls, None, Ok(page(&["mine"], None)))
        .await
        .unwrap();
    let timeline = view(&s);
    assert_eq!(timeline.entries.len(), 1);
    assert_eq!(timeline.entries[0].local_id, id);
    assert_eq!(timeline.entries[0].text, "entry mine");
}

#[tokio::test]
async fn old_page_cannot_cross_accounts_and_unauthorized_stops_requests() {
    let client = Client::open(":memory:").await.unwrap();
    let guest = client.guest().await.unwrap();
    assert_eq!(guest.refresh().await, Err(Error::Guest));
    let (a, mut calls) = login(&client, 1).await;
    let task = tokio::spawn({
        let s = a.clone();
        async move { s.refresh().await }
    });
    let pending = fetch(&mut calls).await;
    let (b, mut calls) = login(&client, 2).await;
    let _ = pending.result.send(Ok(page(&["private"], None)));
    assert_eq!(task.await.unwrap(), Err(Error::SessionChanged));
    assert!(view(&a).closed);
    assert!(view(&b).entries.is_empty());
    let denied = Error::Page(UploadError::Unauthorized);
    assert_eq!(
        answer(&b, &mut calls, None, Err(UploadError::Unauthorized)).await,
        Err(denied.clone())
    );
    assert!(view(&b).needs_login);
    assert_eq!(b.refresh().await, Err(denied));
    assert!(calls.is_empty());
}

#[tokio::test]
async fn sync_all_resumes_after_partial_failure_and_never_discards_local_work() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    answer(&s, &mut calls, None, Ok(page(&["old"], None)))
        .await
        .unwrap();
    let sync = tokio::spawn({
        let s = s.clone();
        async move { s.sync_all().await }
    });
    let first = fetch(&mut calls).await;
    assert_eq!(view(&s).loading, Some(Loading::SyncAll));
    first.result.send(Ok(page(&["new"], Some("p2")))).unwrap();
    let second = fetch(&mut calls).await;
    assert_eq!(second.cursor.as_deref(), Some("p2"));
    second.result.send(Err(UploadError::Transient)).unwrap();
    assert_eq!(
        sync.await.unwrap(),
        Err(Error::Page(UploadError::Transient))
    );
    assert_eq!(view(&s).entries.len(), 2);
    assert!(view(&s).loading.is_none());
    answer(&s, &mut calls, Some("p2"), Ok(page(&[], None)))
        .await
        .unwrap();
    assert_eq!(view(&s).entries.len(), 1);
    assert_eq!(view(&s).entries[0].text, "entry new");
}

#[tokio::test]
async fn migrates_v1_without_losing_offline_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v1.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE captures(local_id TEXT PRIMARY KEY, owner TEXT, content TEXT,
        created_ms INTEGER, delivery TEXT, server_id TEXT, UNIQUE(owner,server_id)); PRAGMA user_version=1;").unwrap();
    let id = Uuid::new_v4();
    db.execute(
        "INSERT INTO captures VALUES(?,'','older',123,?,NULL)",
        [
            id.to_string(),
            r#"{"Pending":{"attempts":0,"due_ms":0}}"#.to_string(),
        ],
    )
    .unwrap();
    drop(db);
    let client = Client::open(&path).await.unwrap();
    let guest = client.guest().await.unwrap();
    let timeline = view(&guest);
    assert_eq!(timeline.entries[0].local_id, id);
    assert_eq!(timeline.entries[0].input_type, "text");
    assert_eq!(timeline.pending_count(), 1);
}

#[tokio::test]
async fn replay_merges_the_cached_server_copy_into_the_original_local_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("timeline.db");
    let client = Client::open(&path).await.unwrap();
    let guest = client.guest().await.unwrap();
    let id = guest.capture_text("entry mine".into()).await.unwrap();
    drop(client);

    // Simulate a restart after the POST succeeded but the receipt was lost.
    let db = rusqlite::Connection::open(&path).unwrap();
    let waiting = Delivery::Pending {
        attempts: 1,
        due_ms: u64::MAX,
    };
    db.execute(
        "UPDATE captures SET delivery=? WHERE local_id=?",
        [serde_json::to_string(&waiting).unwrap(), id.to_string()],
    )
    .unwrap();
    drop(db);
    let client = Client::open(&path).await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    answer(&s, &mut calls, None, Ok(page(&["mine"], None)))
        .await
        .unwrap();
    let mut changes = s.watch_timeline();
    assert_eq!(changes.snapshot().pending_count(), 1);
    s.retry(id).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while changes.snapshot().pending_count() != 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let entries = view(&s);
    assert_eq!(entries.entries.len(), 1);
    assert_eq!(entries.entries[0].local_id, id);
    assert!(matches!(entries.entries[0].delivery, Delivery::Synced(_)));
}

#[tokio::test]
async fn cancelling_traversal_releases_page_gate_and_preserves_cursor() {
    let client = Client::open(":memory:").await.unwrap();
    let (session, mut calls) = login(&client, 1).await;
    let sync = tokio::spawn({
        let session = session.clone();
        async move { session.sync_all().await }
    });
    fetch(&mut calls)
        .await
        .result
        .send(Ok(page(&["first"], Some("next"))))
        .unwrap();
    let mut blocked = fetch(&mut calls).await;
    sync.abort();
    assert!(sync.await.unwrap_err().is_cancelled());
    timeout(Duration::from_secs(2), blocked.result.closed())
        .await
        .unwrap();
    let mut changes = session.watch_timeline();
    timeout(Duration::from_secs(2), async {
        while changes.snapshot().loading.is_some() {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    answer(
        &session,
        &mut calls,
        Some("next"),
        Ok(page(&["second"], None)),
    )
    .await
    .unwrap();
    assert_eq!(view(&session).entries.len(), 2);
}

#[tokio::test]
async fn overlapping_reads_keep_the_highest_content_version() {
    for (first_page, second_page) in [(false, false), (true, false), (false, true)] {
        for (first_version, second_version) in [(1, 2), (2, 1)] {
            let client = Client::open(":memory:").await.unwrap();
            let (session, mut calls) = login(&client, 1).await;
            answer(&session, &mut calls, None, Ok(page(&["a"], None)))
                .await
                .unwrap();
            let local_id = view(&session).entries[0].local_id;
            let read = |is_page: bool| {
                let s = session.clone();
                tokio::spawn(async move {
                    if is_page {
                        s.refresh().await
                    } else {
                        s.refresh_fragment("a").await
                    }
                })
            };
            let first = read(first_page);
            let a = fetch(&mut calls).await;
            let second = read(second_page);
            let b = fetch(&mut calls).await;
            let respond = |call: Fetch, version| {
                let mut data = page(&["a"], None);
                data.items[0].content = format!("text {version}");
                data.items[0].fragment.content_version = Some(version);
                call.result.send(Ok(data)).unwrap();
            };
            respond(a, first_version);
            first.await.unwrap().unwrap();
            respond(b, second_version);
            second.await.unwrap().unwrap();
            let state = view(&session);
            assert_eq!(state.entries.len(), 1);
            assert_eq!(state.entries[0].local_id, local_id);
            assert_eq!(
                state.entries[0].text, "text 2",
                "pages {first_page}/{second_page}, versions {first_version}/{second_version}"
            );
        }
    }
}

#[tokio::test]
async fn unchanged_pages_preserve_snapshots_but_final_cleanup_still_evicts() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    answer(&s, &mut calls, None, Ok(page(&["b", "a"], None)))
        .await
        .unwrap();
    let old = view(&s);
    answer(&s, &mut calls, None, Ok(page(&["b"], Some("next"))))
        .await
        .unwrap();
    assert!(view(&s).has_more);
    assert!(Arc::ptr_eq(&old.entries, &view(&s).entries));
    answer(&s, &mut calls, Some("next"), Ok(page(&[], None)))
        .await
        .unwrap();
    let latest = view(&s);
    assert_eq!(latest.entries.len(), 1);
    assert_eq!(latest.entries[0].text, "entry b");
    assert_eq!(old.entries.len(), 2);
    let mut changed = page(&["b"], None);
    changed.items[0].fragment.title = "new title".into();
    answer(&s, &mut calls, None, Ok(changed)).await.unwrap();
    assert!(matches!(&view(&s).entries[0].delivery,Delivery::Synced(f) if f.title=="new title"));
}

#[tokio::test]
async fn changed_page_replaces_only_affected_rows_and_reschedules_analysis() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut calls) = login(&client, 1).await;
    answer(&s, &mut calls, None, Ok(page(&["b", "a"], None)))
        .await
        .unwrap();
    let old = view(&s);
    let mut updated = page(&["b", "a"], None);
    updated.items[1].fragment.enrichment_status = Enrichment::Pending;
    updated.items[1].fragment.revision = 2;
    answer(&s, &mut calls, None, Ok(updated)).await.unwrap();
    let latest = view(&s);
    assert!(Arc::ptr_eq(&old.entries[0], &latest.entries[0]));
    assert!(
        matches!(&old.entries[1].delivery,Delivery::Synced(f) if f.enrichment_status==Enrichment::Done)
    );
    assert!(
        matches!(&latest.entries[1].delivery,Delivery::Synced(f) if f.enrichment_status==Enrichment::Pending)
    );
    let poll = fetch(&mut calls).await;
    let mut finished = page(&["a"], None);
    finished.items[0].fragment.revision = 3;
    poll.result.send(Ok(finished)).unwrap();
}

fn observe_performance(client: &Client, dir: &tempfile::TempDir) -> rusqlite::Connection {
    let path = dir.path().join("metrics.db");
    client.set_telemetry(
        telemetry::TelemetryClient::open(
            path.clone(),
            "http://localhost",
            telemetry::DeviceMeta {
                platform: "test".into(),
                app_version: "1".into(),
                os_version: "1".into(),
                locale: "en".into(),
            },
        )
        .unwrap(),
    );
    rusqlite::Connection::open(path).unwrap()
}

async fn metric(db: &rusqlite::Connection, name: &str) -> serde_json::Value {
    timeout(Duration::from_secs(3), async {
        loop {
            let mut query = db.prepare("SELECT payload FROM telemetry_queue").unwrap();
            for row in query.query_map([], |row| row.get::<_, String>(0)).unwrap() {
                let raw = row.unwrap();
                assert!(!raw.contains("private"));
                let event: serde_json::Value = serde_json::from_str(&raw).unwrap();
                if event["event"] == name {
                    return event["props"].clone();
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn full_read_reports_committed_progress_on_failure_without_content() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::open(":memory:").await.unwrap();
    let db = observe_performance(&client, &dir);
    let (s, mut calls) = login(&client, 1).await;
    let sync = tokio::spawn(async move { s.sync_all().await });
    fetch(&mut calls)
        .await
        .result
        .send(Ok(page(&["private1", "private2"], Some("private_cursor"))))
        .unwrap();
    fetch(&mut calls)
        .await
        .result
        .send(Err(UploadError::Transient))
        .unwrap();
    assert_eq!(
        sync.await.unwrap(),
        Err(Error::Page(UploadError::Transient))
    );
    let props = metric(&db, "timeline_read_end").await;
    assert_eq!(props["how"], "sync_all");
    assert_eq!(props["initial_rows"], 0);
    assert_eq!(props["final_rows"], 2);
    assert_eq!(props["pages"], 1);
    assert_eq!(props["items"], 2);
    assert_eq!(props["ok"], false);
    assert_eq!(props["error_code"], "transient");
    for key in ["network_ms", "apply_ms", "latency_ms"] {
        assert!(props[key].is_u64());
    }
}

#[tokio::test]
async fn recovery_reports_blocked_writes_even_when_pending_reaches_zero() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::open(":memory:").await.unwrap();
    let db = observe_performance(&client, &dir);
    let guest = client.guest().await.unwrap();
    guest.capture_text("private".into()).await.unwrap();
    guest.capture_text("rejected".into()).await.unwrap();
    let (_session, _calls) = login(&client, 1).await;
    let props = metric(&db, "write_recovery_end").await;
    assert_eq!(props["initial_pending"], 2);
    assert_eq!(props["attempts"], 2);
    assert_eq!(props["outcome"], "blocked");
}
