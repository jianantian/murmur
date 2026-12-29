use murmur_core::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

struct Request {
    action: String,
    body: Value,
    reply: oneshot::Sender<Result<Value, UploadError>>,
}

impl Request {
    fn respond(self, value: Value) {
        self.reply.send(Ok(value)).unwrap();
    }
}

struct Api(AccountId, mpsc::UnboundedSender<Request>);

impl Api {
    async fn call(&self, action: String, body: Value) -> Result<Value, UploadError> {
        let (reply, rx) = oneshot::channel();
        self.1
            .send(Request {
                action,
                body,
                reply,
            })
            .unwrap();
        rx.await.unwrap()
    }
}

#[async_trait::async_trait]
impl Remote for Api {
    fn account(&self) -> AccountId {
        self.0
    }

    async fn upload_voice(&self, _: Uuid, _: &[u8]) -> Result<PageItem, UploadError> {
        unreachable!()
    }

    async fn list(&self, _: Option<&str>) -> Result<Page, UploadError> {
        let items = self.call("GET fragments".into(), Value::Null).await?;
        Ok(Page {
            items: serde_json::from_value(items).unwrap(),
            has_more: false,
            next_cursor: None,
        })
    }

    async fn create(&self, key: Uuid, text: &str) -> Result<Fragment, UploadError> {
        let response = self
            .call("POST fragments".into(), json!({"key":key,"text":text}))
            .await?;
        Ok(serde_json::from_value(response).unwrap())
    }

    async fn upload_image(
        &self,
        bytes: Vec<u8>,
        _: &str,
        _: &str,
        _: Option<u32>,
        _: Option<u32>,
    ) -> Result<UploadedMedia, UploadError> {
        let value = self.call("upload".into(), json!(bytes)).await?;
        Ok(serde_json::from_value(value).unwrap())
    }
    async fn create_with_attachments(
        &self,
        key: Uuid,
        text: &str,
        _: &str,
        _: &[String],
        media: &[String],
    ) -> Result<Fragment, UploadError> {
        if media.is_empty() {
            return self.create(key, text).await;
        }
        let value = self
            .call(
                "POST fragments".into(),
                json!({"key":key,"text":text,"media":media}),
            )
            .await?;
        Ok(serde_json::from_value(value).unwrap())
    }

    async fn library(&self, req: &library::Request) -> Result<Value, UploadError> {
        if req.method() == reqwest::Method::DELETE {
            assert_eq!(req.parameters().len(), 1);
            assert_eq!(req.parameters()[0].0, "expected_version");
            assert!(req.parameters()[0].1.parse::<i64>().unwrap() > 0);
        }
        self.call(
            format!("{} {}", req.method(), req.path().join("/")),
            req.body().cloned().unwrap_or_default(),
        )
        .await
    }
}

fn row(id: &str, content: &str) -> Value {
    json!({"id":id, "content_version":1, "content":content, "created_at":"2026-12-18T10:00:00Z",
        "input_type":"text", "title":id, "tags":[], "enrichment_status":"done"})
}

fn versioned(text: &str, version: i64) -> Value {
    let mut item = row("a", text);
    item["content_version"] = json!(version);
    item
}

type Requests = mpsc::UnboundedReceiver<Request>;

async fn login(client: &Client, n: u8) -> (Session, Requests) {
    let (tx, rx) = mpsc::unbounded_channel();
    let account = AccountId::parse(&format!("0198a4c0-15e7-7000-8000-00000000000{n}")).unwrap();
    (
        client.sign_in(Arc::new(Api(account, tx))).await.unwrap(),
        rx,
    )
}

async fn next(rx: &mut Requests) -> Request {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

async fn refresh(s: &Session, rx: &mut Requests, page: Value) {
    let (result, ()) = tokio::join!(s.refresh(), async {
        let get = next(rx).await;
        assert_eq!(get.action, "GET fragments");
        get.respond(page);
    });
    result.unwrap();
}

fn assert_edited(s: &Session, id: Uuid) {
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries.len(), 1);
    assert_eq!(view.entries[0].local_id, id);
    assert_eq!(view.entries[0].text, "edited");
}

#[tokio::test]
async fn local_changes_survive_stale_page_account_switch_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let original = json!([row("a", "old"), row("b", "delete me")]);
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, original.clone()).await;
    let view = s.watch_timeline().snapshot();
    let id = |text: &str| {
        view.entries
            .iter()
            .find(|e| e.text == text)
            .unwrap()
            .local_id
    };
    let a = id("old");
    let b = id("delete me");

    let (result, ()) = tokio::join!(s.refresh(), async {
        let stale = next(&mut rx).await;
        assert_eq!(stale.action, "GET fragments");
        s.update_record(a, "edited").await.unwrap();
        s.delete_record(b).await.unwrap();
        assert_edited(&s, a);
        stale.respond(original);
    });
    result.unwrap();
    assert_edited(&s, a);
    assert_eq!(s.watch_timeline().snapshot().pending_count(), 2);
    let mut changes = s.watch_timeline();
    let auth_failure = next(&mut rx).await;
    auth_failure
        .reply
        .send(Err(UploadError::Unauthorized))
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while !changes.snapshot().needs_login {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_edited(&s, a);
    let (other, mut other_requests) = login(&client, 2).await;
    assert!(other.watch_timeline().snapshot().entries.is_empty());
    refresh(&other, &mut other_requests, json!([])).await;
    assert_eq!(
        other.update_record(a, "wrong account").await,
        Err(Error::InvalidInput)
    );
    assert_eq!(other.delete_record(a).await, Err(Error::InvalidInput));
    assert_eq!(
        s.update_record(a, "expired").await,
        Err(Error::SessionChanged)
    );
    drop(client);

    let client = Client::open(path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    assert_edited(&s, a);
    let mut actions = Vec::new();
    for _ in 0..2 {
        let request = next(&mut rx).await;
        let response = match request.action.as_str() {
            "PATCH fragments/a" => {
                assert_eq!(request.body["content"], "edited");
                row("a", "edited")
            }
            "DELETE fragments/b" => Value::Null,
            other => panic!("unexpected request {other}"),
        };
        actions.push(request.action.clone());
        request.respond(response);
    }
    actions.sort();
    assert_eq!(actions, ["DELETE fragments/b", "PATCH fragments/a"]);
    refresh(&s, &mut rx, json!([row("a", "edited")])).await;
    assert_edited(&s, a);
    assert_eq!(s.watch_timeline().snapshot().pending_count(), 0);
}

#[tokio::test]
async fn lost_create_receipt_replays_original_before_follow_up() {
    for delete in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let client = Client::open(&path).await.unwrap();
        let (s, mut rx) = login(&client, 1).await;
        let id = s.capture_text("original".into()).await.unwrap();
        let first = next(&mut rx).await;
        assert_eq!(first.action, "POST fragments");
        assert_eq!(first.body["text"], "original");
        if delete {
            s.delete_record(id).await.unwrap();
        } else {
            s.update_record(id, "edited").await.unwrap();
        }
        drop(client);

        let client = Client::open(path).await.unwrap();
        let (s, mut rx) = login(&client, 1).await;
        let replay = next(&mut rx).await;
        assert_eq!(replay.action, first.action);
        assert_eq!(replay.body, first.body);
        replay.respond(row("created", "original"));
        let follow_up = next(&mut rx).await;
        if delete {
            assert!(s.watch_timeline().snapshot().entries.is_empty());
            assert_eq!(follow_up.action, "DELETE fragments/created");
            follow_up.respond(Value::Null);
        } else {
            assert_edited(&s, id);
            assert_eq!(follow_up.action, "PATCH fragments/created");
            assert_eq!(follow_up.body["content"], "edited");
            follow_up.respond(row("created", "edited"));
        }
    }
}

#[tokio::test]
async fn guest_edits_fold_into_creation_and_deleted_drafts_do_not_upload() {
    let client = Client::open(":memory:").await.unwrap();
    let guest = client.guest().await.unwrap();
    let discard = guest.capture_text("discard".into()).await.unwrap();
    let keep = guest.capture_text("old".into()).await.unwrap();
    guest.update_record(keep, "edited").await.unwrap();
    guest.delete_record(discard).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let create = next(&mut rx).await;
    assert_eq!(create.action, "POST fragments");
    assert_eq!(create.body, json!({"key": keep,"text":"edited"}));
    create.respond(row("kept", "edited"));
    refresh(&s, &mut rx, json!([row("kept", "edited")])).await;
    assert_edited(&s, keep);
}

#[tokio::test]
async fn acknowledgement_of_first_edit_cannot_replace_later_edit() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([row("a", "old")])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record(id, "first").await.unwrap();
    let first = next(&mut rx).await;
    assert_eq!(first.action, "PATCH fragments/a");
    assert!(
        matches!(&s.watch_timeline().snapshot().entries[0].delivery, Delivery::Synced(f)
        if f.title.is_empty() && f.enrichment_status == Enrichment::Pending)
    );
    assert_eq!(first.body["content"], "first");
    s.update_record(id, "edited").await.unwrap();
    assert_eq!(first.body["expected_version"], 1);
    first.respond(versioned("first", 2));
    let second = next(&mut rx).await;
    assert_edited(&s, id);
    assert_eq!(second.action, "PATCH fragments/a");
    assert_eq!(second.body["content"], "edited");
    assert_eq!(second.body["expected_version"], 2);
    second.respond(versioned("edited", 3));
}

#[tokio::test]
async fn failed_image_receipt_stops_creation_and_restart_preserves_media() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let file = dir.path().join("pic.png");
    std::fs::write(&file, [5, 6]).unwrap();
    let client = Client::open(&path).await.unwrap();
    let guest = client.guest().await.unwrap();
    let id = guest
        .capture(CaptureDraft {
            text: "original".into(),
            images: vec![LocalImage {
                local_path: file.to_str().unwrap().into(),
                mime_type: "image/png".into(),
                width: None,
                height: None,
            }],
            ..Default::default()
        })
        .await
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE OF remote_id ON capture_media BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let mut view = s.watch_timeline();
    let upload = next(&mut rx).await;
    assert_eq!(upload.action, "upload");
    upload.respond(json!({"id":"lost"}));
    timeout(Duration::from_secs(3), async {
        while !view.snapshot().storage_error {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(rx.try_recv().is_err());
    drop(client);
    db.execute_batch("DROP TRIGGER fail").unwrap();
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let upload = next(&mut rx).await;
    assert_eq!(upload.action, "upload");
    upload.respond(json!({"id":"saved"}));
    let post = next(&mut rx).await;
    assert_eq!(
        post.body,
        json!({"key":id,"text":"original","media":["saved"]})
    );
    s.update_record(id, "edited").await.unwrap();
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (_, mut rx) = login(&client, 1).await;
    let replay = next(&mut rx).await;
    assert_eq!(replay.body, post.body);
}

#[tokio::test]
async fn conflict_preserves_local_edit_and_missing_delete_is_success() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let page = json!([row("a", "old")]);
    refresh(&s, &mut rx, page.clone()).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record(id, "edited").await.unwrap();
    next(&mut rx)
        .await
        .reply
        .send(Err(UploadError::Conflict))
        .unwrap();
    let fetch = next(&mut rx).await;
    assert_eq!(fetch.action, "GET fragments/a");
    fetch.respond(versioned("theirs", 2));
    refresh(&s, &mut rx, page).await;
    assert_edited(&s, id);
    assert!(s.watch_timeline().snapshot().has_mutation_errors());
    s.delete_record(id).await.unwrap();
    let delete = next(&mut rx).await;
    assert_eq!(delete.action, "DELETE fragments/a");
    delete.reply.send(Err(UploadError::NotFound)).unwrap();
    refresh(&s, &mut rx, json!([])).await;
    let view = s.watch_timeline().snapshot();
    assert!(view.entries.is_empty() && !view.has_mutation_errors());
    assert_eq!(view.pending_count(), 0);
}

#[tokio::test]
async fn rejected_create_can_be_corrected_or_discarded() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s.capture_text("old".into()).await.unwrap();
    next(&mut rx)
        .await
        .reply
        .send(Err(UploadError::Rejected))
        .unwrap();
    refresh(&s, &mut rx, json!([])).await;
    assert!(s.watch_timeline().snapshot().has_mutation_errors());
    s.update_record(id, "edited").await.unwrap();
    let retry = next(&mut rx).await;
    assert_eq!(retry.body["text"], "edited");
    s.delete_record(id).await.unwrap();
    retry.reply.send(Err(UploadError::Rejected)).unwrap();
    refresh(&s, &mut rx, json!([])).await;
    let view = s.watch_timeline().snapshot();
    assert!(view.entries.is_empty() && !view.has_mutation_errors());
}

#[tokio::test]
async fn both_versions_survive_conflict_restart_and_an_explicit_merge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("shared", 3)])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record_at(id, Some(3), "first").await.unwrap();
    let patch = next(&mut rx).await;
    assert_eq!(patch.body["expected_version"], 3);
    s.update_record(id, "edited").await.unwrap();
    patch.reply.send(Err(UploadError::Conflict)).unwrap();
    let fetch = next(&mut rx).await;
    assert_eq!(fetch.action, "GET fragments/a");
    fetch.respond(versioned("their edit", 4));
    refresh(&s, &mut rx, json!([versioned("shared", 3)])).await;
    drop(client);

    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    assert_edited(&s, id);
    let view = s.watch_timeline().snapshot();
    let conflict = view.entries[0].conflict.as_ref().unwrap();
    assert_eq!(conflict.text, "their edit");
    assert_eq!(conflict.content_version, 4);
    assert_eq!(
        s.resolve_edit(id, 3, "stale").await,
        Err(Error::InvalidInput)
    );
    s.resolve_edit(id, 4, "merged").await.unwrap();
    let patch = next(&mut rx).await;
    assert_eq!(patch.body, json!({"content":"merged","expected_version":4}));
    let mut accepted = versioned("merged", 5);
    accepted["enrichment_status"] = json!("pending");
    patch.respond(accepted);
    refresh(&s, &mut rx, json!([versioned("shared", 3)])).await;
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries[0].text, "merged");
    assert!(view.entries[0].conflict.is_none());
    assert!(!view.has_mutation_errors());
    assert!(
        matches!(&view.entries[0].delivery,Delivery::Synced(f) if f.enrichment_status==Enrichment::Pending)
    );
    refresh(&s, &mut rx, json!([versioned("merged", 5)])).await;
    assert!(
        matches!(&s.watch_timeline().snapshot().entries[0].delivery,Delivery::Synced(f) if f.enrichment_status==Enrichment::Done)
    );
}

#[tokio::test]
async fn legacy_unversioned_record_is_read_before_any_patch() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let mut legacy = row("a", "cached");
    legacy.as_object_mut().unwrap().remove("content_version");
    refresh(&s, &mut rx, json!([legacy])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record_at(id, None, "edited").await.unwrap();
    let fetch = next(&mut rx).await;
    assert_eq!(fetch.action, "GET fragments/a");
    fetch.respond(versioned("latest", 2));
    refresh(&s, &mut rx, json!([])).await;
    assert_edited(&s, id);
    s.resolve_edit(id, 2, "latest").await.unwrap();
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries[0].text, "latest");
    assert!(matches!(&view.entries[0].delivery,Delivery::Synced(f)
        if f.title=="a" && f.enrichment_status == Enrichment::Done));
    assert_eq!(view.pending_count(), 0);
    assert!(view.entries[0].conflict.is_none());
}

#[tokio::test]
async fn editor_open_during_refresh_keeps_both_versions() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("first", 1)])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    refresh(&s, &mut rx, json!([versioned("", 2)])).await;
    s.update_record_at(id, Some(1), "edited").await.unwrap();
    assert_edited(&s, id);
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries[0].conflict.as_ref().unwrap().text, "");
    assert_eq!(view.pending_count(), 0);
    s.resolve_edit(id, 2, "").await.unwrap();
    assert_eq!(s.watch_timeline().snapshot().entries[0].text, "");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn replayed_create_cannot_adopt_another_devices_edit_as_the_base() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s.capture_text("original".into()).await.unwrap();
    let post = next(&mut rx).await;
    s.update_record(id, "edited").await.unwrap();
    post.respond(versioned("theirs", 2));
    let fetch = next(&mut rx).await;
    assert_eq!(fetch.action, "GET fragments/a");
    fetch.respond(versioned("theirs", 2));
    refresh(&s, &mut rx, json!([])).await;
    assert_edited(&s, id);
    assert_eq!(
        s.watch_timeline().snapshot().entries[0]
            .conflict
            .as_ref()
            .unwrap()
            .text,
        "theirs"
    );
}

#[tokio::test]
async fn upgrade_reconciles_unversioned_edit_blocked_by_new_server() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let mut legacy = row("a", "cached");
    legacy.as_object_mut().unwrap().remove("content_version");
    refresh(&s, &mut rx, json!([legacy])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    drop(client);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE captures DROP COLUMN remote_deleted; ALTER TABLE captures DROP COLUMN conflict_text;
        UPDATE captures SET content='edited', mutation='edit', mutation_due=NULL;
        PRAGMA user_version=3;",
    )
    .unwrap();
    drop(db);
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let fetch = next(&mut rx).await;
    assert_eq!(fetch.action, "GET fragments/a");
    fetch.respond(versioned("latest", 2));
    refresh(&s, &mut rx, json!([])).await;
    assert_edited(&s, id);
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries[0].conflict.as_ref().unwrap().text, "latest");
}

#[tokio::test]
async fn delayed_page_and_detail_cannot_revive_an_acknowledged_delete() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let note = row("a", "remove me");
    refresh(&s, &mut rx, json!([note])).await;
    let mut changes = s.watch_timeline();
    let id = changes.snapshot().entries[0].local_id;
    let page = tokio::spawn({
        let s = s.clone();
        async move { s.refresh().await }
    });
    let old_page = next(&mut rx).await;
    assert_eq!(old_page.action, "GET fragments");
    let detail = tokio::spawn({
        let s = s.clone();
        async move { s.refresh_fragment("a").await }
    });
    let old_detail = next(&mut rx).await;
    assert_eq!(old_detail.action, "GET fragments/a");
    s.delete_record(id).await.unwrap();
    let deletion = next(&mut rx).await;
    assert_eq!(deletion.action, "DELETE fragments/a");
    deletion.respond(Value::Null);
    timeout(Duration::from_secs(3), async {
        while changes.snapshot().pending_count() > 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    old_page.respond(json!([note]));
    page.await.unwrap().unwrap();
    assert!(changes.snapshot().entries.is_empty());
    old_detail.respond(note);
    detail.await.unwrap().unwrap();
    assert!(changes.snapshot().entries.is_empty());
}

#[tokio::test]
async fn stale_delete_requires_confirmation_against_newer_cloud_text() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("old", 1)])).await;
    let mut changes = s.watch_timeline();
    let id = changes.snapshot().entries[0].local_id;
    s.delete_record(id).await.unwrap();
    let delete = next(&mut rx).await;
    assert_eq!(delete.action, "DELETE fragments/a");
    delete.respond(versioned("new", 2));
    timeout(Duration::from_secs(2), async {
        while changes.snapshot().pending_count() != 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let snapshot = changes.snapshot();
    assert_eq!(snapshot.entries.len(), 1);
    let row = &snapshot.entries[0];
    assert_eq!(row.text, "old");
    assert_eq!(row.conflict.as_ref().unwrap().text, "new");
    s.resolve_edit(id, 2, "new").await.unwrap();
    assert_eq!(changes.snapshot().entries[0].text, "new");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn missing_edit_preserves_newer_draft_across_restart_and_acceptance_fences_old_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("original", 1)])).await;
    let mut view = s.watch_timeline();
    let id = view.snapshot().entries[0].local_id;
    s.update_record(id, "first").await.unwrap();
    let patch = next(&mut rx).await;
    s.update_record(id, "newer").await.unwrap();
    patch.reply.send(Err(UploadError::NotFound)).unwrap();
    timeout(Duration::from_secs(2), async {
        while !view.snapshot().entries[0].remote_deleted {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(view.snapshot().entries[0].text, "newer");
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([])).await;
    let mut view = s.watch_timeline();
    assert!(view.snapshot().entries[0].remote_deleted);
    // A stale quick action cannot discard the last remaining copy.
    let text = view.snapshot().entries[0].text.clone();
    assert!(s.archive_record(id, Some(1)).await.is_err());
    assert_eq!(view.snapshot().entries[0].text, text);
    s.update_record(id, "latest").await.unwrap();
    assert_eq!(view.snapshot().pending_count(), 0);
    let page = tokio::spawn({
        let s = s.clone();
        async move { s.refresh().await }
    });
    let old = next(&mut rx).await;
    assert_eq!(old.action, "GET fragments");
    s.delete_record(id).await.unwrap();
    old.respond(json!([versioned("original", 1)]));
    page.await.unwrap().unwrap();
    assert!(view.snapshot().entries.is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn save_as_new_is_atomic_and_uploads_local_images_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let media = dir.path().join("media");
    std::fs::create_dir(&media).unwrap();
    let image = media.join("photo.png");
    std::fs::write(&image, [1, 2, 3]).unwrap();
    let client = Client::open(&db).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let mut view = s.watch_timeline();
    let id = s
        .capture(CaptureDraft {
            text: "old".into(),
            images: vec![LocalImage {
                local_path: image.to_str().unwrap().into(),
                mime_type: "image/png".into(),
                width: None,
                height: None,
            }],
            ..Default::default()
        })
        .await
        .unwrap();
    next(&mut rx).await.respond(json!({"id":"old-image"}));
    next(&mut rx).await.respond(versioned("old", 1));
    timeout(Duration::from_secs(2), async {
        while view.snapshot().pending_count() != 0 {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(s.save_as_new(id, "invalid").await, Err(Error::InvalidInput));
    s.update_record(id, "mine").await.unwrap();
    next(&mut rx)
        .await
        .reply
        .send(Err(UploadError::NotFound))
        .unwrap();
    timeout(Duration::from_secs(2), async {
        while !view.snapshot().entries[0].remote_deleted {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let sqlite = rusqlite::Connection::open(&db).unwrap();
    sqlite
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON captures BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert_eq!(s.save_as_new(id, "copy").await, Err(Error::Storage));
    assert!(view.snapshot().entries[0].remote_deleted && image.exists());
    sqlite.execute_batch("DROP TRIGGER fail").unwrap();
    let copy = s.save_as_new(id, "copy").await.unwrap();
    assert_ne!(id, copy);
    assert_eq!(s.save_as_new(id, "again").await, Err(Error::InvalidInput));
    let upload = next(&mut rx).await;
    assert_eq!(upload.action, "upload");
    upload.respond(json!({"id":"new-image"}));
    let post = next(&mut rx).await;
    assert_eq!(
        post.body,
        json!({"key":copy,"text":"copy","media":["new-image"]})
    );
    post.respond(row("new", "copy"));
    assert!(image.exists());
}

#[tokio::test]
async fn open_delete_prompt_cannot_silently_adopt_a_refresh() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("old", 1)])).await;
    let mut view = s.watch_timeline();
    let id = view.snapshot().entries[0].local_id;
    refresh(&s, &mut rx, json!([versioned("updated", 2)])).await;
    s.delete_record_at(id, Some(1)).await.unwrap();
    assert_eq!(
        view.snapshot().entries[0]
            .conflict
            .as_ref()
            .unwrap()
            .content_version,
        2
    );
    assert_eq!(view.snapshot().pending_count(), 0);
    assert!(rx.try_recv().is_err());
    s.delete_record_at(id, Some(2)).await.unwrap();
    let req = next(&mut rx).await;
    assert_eq!(req.action, "DELETE fragments/a");
    req.respond(Value::Null);
}

#[tokio::test]
async fn v4_blocked_delete_checks_the_server_without_replaying_the_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([versioned("old", 1)])).await;
    drop(client);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE captures DROP COLUMN remote_deleted;
        UPDATE captures SET mutation='delete',mutation_due=NULL;
        PRAGMA user_version=4;",
    )
    .unwrap();
    drop(db);
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let read = next(&mut rx).await;
    assert_eq!(read.action, "GET fragments/a");
    read.respond(versioned("new", 2));
    let mut changes = s.watch_timeline();
    timeout(Duration::from_secs(2), async {
        while changes.snapshot().pending_count() > 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let state = changes.snapshot();
    assert_eq!(state.entries[0].conflict.as_ref().unwrap().text, "new");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn page_before_create_receipt_keeps_one_identity_and_the_latest_edit() {
    for lost in [false, true] {
        let client = Client::open(":memory:").await.unwrap();
        let (s, mut rx) = login(&client, 1).await;
        let id = s.capture_text("original".into()).await.unwrap();
        let post = next(&mut rx).await;
        s.update_record(id, "first").await.unwrap();
        let item = row(&id.to_string(), "original");
        refresh(&s, &mut rx, json!([item])).await;
        let view = s.watch_timeline().snapshot();
        assert_eq!(view.entries.len(), 1);
        assert_eq!(view.entries[0].local_id, id);
        assert_eq!(view.entries[0].text, "first");
        s.update_record(id, "last").await.unwrap();
        if lost {
            post.reply.send(Err(UploadError::Transient)).unwrap();
        } else {
            post.respond(item);
        }
        let patch = next(&mut rx).await;
        assert_eq!(patch.action, format!("PATCH fragments/{id}"));
        assert_eq!(patch.body["content"], "last");
        assert_eq!(patch.body["expected_version"], 1);
    }
}

#[tokio::test]
async fn overlapping_metadata_reads_use_revision_even_when_text_is_unchanged() {
    for page_first in [true, false] {
        for newest_first in [true, false] {
            let client = Client::open(":memory:").await.unwrap();
            let (s, mut rx) = login(&client, 1).await;
            let snapshot = |new: bool| {
                let mut data = row("a", "same");
                data["revision"] = json!(if new { 3 } else { 2 });
                data["spine_analysis_enabled"] = json!(!new);
                data["enrichment_status"] = json!(if new { "done" } else { "pending" });
                data
            };
            let read = |page: bool| {
                let s = s.clone();
                tokio::spawn(async move {
                    if page {
                        s.refresh().await
                    } else {
                        s.refresh_fragment("a").await
                    }
                })
            };
            let a = read(page_first);
            let first = next(&mut rx).await;
            let b = read(!page_first);
            let second = next(&mut rx).await;
            let respond = |req: Request, page: bool, new: bool| {
                let item = snapshot(new);
                req.respond(if page { json!([item]) } else { item });
            };
            respond(first, page_first, newest_first);
            a.await.unwrap().unwrap();
            respond(second, !page_first, !newest_first);
            b.await.unwrap().unwrap();
            let view = s.watch_timeline().snapshot();
            let Delivery::Synced(f) = &view.entries[0].delivery else {
                panic!()
            };
            assert!(!f.spine_analysis_enabled);
            assert_eq!(f.enrichment_status, Enrichment::Done);
        }
    }
}

#[tokio::test]
async fn detail_before_receipt_preserves_a_pending_delete_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s.capture_text("original".into()).await.unwrap();
    let _post = next(&mut rx).await;
    s.delete_record(id).await.unwrap();
    let remote = id.to_string();
    let (read, ()) = tokio::join!(s.refresh_fragment(&remote), async {
        next(&mut rx).await.respond(row(&remote, "original"));
    });
    read.unwrap();
    assert!(s.watch_timeline().snapshot().entries.is_empty());
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let delete = next(&mut rx).await;
    assert_eq!(delete.action, format!("DELETE fragments/{id}"));
    assert!(s.watch_timeline().snapshot().entries.is_empty());
    delete.respond(Value::Null);
}

#[tokio::test]
async fn equal_remote_ids_in_two_accounts_never_share_a_local_handle() {
    let client = Client::open(":memory:").await.unwrap();
    let remote = Uuid::new_v4();
    let (a, mut rx) = login(&client, 1).await;
    refresh(&a, &mut rx, json!([row(&remote.to_string(), "first")])).await;
    assert_eq!(a.watch_timeline().snapshot().entries[0].local_id, remote);
    let (b, mut rx) = login(&client, 2).await;
    refresh(&b, &mut rx, json!([row(&remote.to_string(), "second")])).await;
    let view = b.watch_timeline().snapshot();
    assert_eq!(view.entries.len(), 1);
    assert_ne!(view.entries[0].local_id, remote);
    assert_eq!(view.entries[0].text, "second");
    let (a, _rx) = login(&client, 1).await;
    assert_eq!(a.watch_timeline().snapshot().entries[0].text, "first");
}

#[tokio::test]
async fn early_analysis_survives_a_late_pending_create_receipt() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s.capture_text("original".into()).await.unwrap();
    let post = next(&mut rx).await;
    let mut item = row(&id.to_string(), "original");
    item["revision"] = json!(2);
    item["title"] = json!("analysis");
    refresh(&s, &mut rx, json!([item])).await;
    item["revision"] = json!(1);
    item["title"] = json!("");
    item["enrichment_status"] = json!("pending");
    post.respond(item);
    // A second POST is a barrier for the serialized write lane.
    s.capture_text("barrier".into()).await.unwrap();
    let _next = next(&mut rx).await;
    let v = s.watch_timeline().snapshot();
    let entry = v.entries.iter().find(|e| e.local_id == id).unwrap();
    let Delivery::Synced(f) = &entry.delivery else {
        panic!()
    };
    assert_eq!(f.revision, 2);
    assert_eq!(f.title, "analysis");
}

async fn wait_blocked(s: &Session) {
    let mut w = s.watch_timeline();
    timeout(Duration::from_secs(3), async {
        while !w.snapshot().has_mutation_errors() {
            w.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_delete_is_visible_after_refresh_and_restart_and_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let page = json!([row("a", "original")]);
    refresh(&s, &mut rx, page.clone()).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.delete_record(id).await.unwrap();
    let delete = next(&mut rx).await;
    assert!(s.watch_timeline().snapshot().entries.is_empty());
    delete.reply.send(Err(UploadError::Rejected)).unwrap();
    wait_blocked(&s).await;
    refresh(&s, &mut rx, page).await;
    let view = s.watch_timeline().snapshot();
    assert_eq!(view.entries.len(), 1);
    assert_eq!(view.pending_count(), 0);
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (other, _) = login(&client, 2).await;
    assert_eq!(other.retry(id).await, Err(Error::NotRetryable));
    let (s, mut rx) = login(&client, 1).await;
    assert_eq!(s.watch_timeline().snapshot().entries[0].text, "original");
    s.retry(id).await.unwrap();
    let retry = next(&mut rx).await;
    assert_eq!(retry.action, "DELETE fragments/a");
    assert_eq!(s.retry(id).await, Err(Error::NotRetryable));
    retry.respond(Value::Null);
    let mut w = s.watch_timeline();
    timeout(Duration::from_secs(3), async {
        while w.snapshot().pending_count() > 0 {
            w.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(!w.snapshot().has_mutation_errors());
    assert!(w.snapshot().entries.is_empty());
}

#[tokio::test]
async fn archive_includes_failed_local_edit_and_undo_survives_lost_receipt() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([row("a", "original")])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record(id, "latest local edit").await.unwrap();
    next(&mut rx)
        .await
        .reply
        .send(Err(UploadError::Rejected))
        .unwrap();
    wait_blocked(&s).await;
    let token = s.archive_record(id, Some(1)).await.unwrap().unwrap();
    let del = next(&mut rx).await;
    assert_eq!(del.action, "POST afterthoughts/a/move");
    assert_eq!(del.body["content"], "latest local edit");
    // Undo must not queue behind the in-flight request.
    timeout(Duration::from_secs(2), s.recover(token))
        .await
        .unwrap()
        .unwrap();
    let visible = s.watch_timeline().snapshot();
    assert_eq!(visible.entries[0].local_id, id);
    assert_eq!(visible.entries[0].text, "latest local edit");
    assert!(s.local_afterthoughts().await.unwrap().is_empty());
    del.reply.send(Err(UploadError::Transient)).unwrap();
    let read = next(&mut rx).await;
    assert_eq!(read.action, "GET fragments/a");
    read.reply.send(Err(UploadError::NotFound)).unwrap();
    let restore = next(&mut rx).await;
    assert_eq!(restore.action, format!("POST afterthoughts/{token}"));
    restore.respond(versioned("latest local edit", 2));
    let mut view = s.watch_timeline();
    timeout(Duration::from_secs(3), async {
        while view.snapshot().pending_count() > 0 {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(view.snapshot().entries[0].sync, SyncState::Synced);
    assert_eq!(view.snapshot().entries[0].text, "latest local edit");
}

#[tokio::test]
async fn undo_during_backoff_checks_cloud_before_making_another_write() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([row("a", "before")])).await;
    let mut view = s.watch_timeline();
    let id = view.snapshot().entries[0].local_id;
    let token = s.archive_record(id, Some(1)).await.unwrap().unwrap();
    let delete = next(&mut rx).await;
    let revision = view.snapshot().revision;
    delete.reply.send(Err(UploadError::Transient)).unwrap();
    timeout(Duration::from_secs(2), async {
        while view.snapshot().revision == revision {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    s.recover(token).await.unwrap();
    assert_eq!(view.snapshot().entries[0].text, "before");
    let get = next(&mut rx).await;
    assert_eq!(get.action, "GET fragments/a");
    get.respond(versioned("another device", 2));
    wait_blocked(&s).await;
    assert_eq!(view.snapshot().entries[0].sync, SyncState::EditConflict);
    assert_eq!(view.snapshot().entries[0].text, "before");
}

#[tokio::test]
async fn cancel_delete_reconciles_unsent_edits_without_writing_over_another_device() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([row("a", "original")])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    s.update_record(id, "draft").await.unwrap();
    let edit = next(&mut rx).await;
    s.delete_record(id).await.unwrap();
    edit.reply.send(Err(UploadError::Rejected)).unwrap();
    let delete = next(&mut rx).await;
    assert_eq!(delete.action, "DELETE fragments/a");
    assert_eq!(s.cancel_delete(id).await, Err(Error::NotRetryable));
    delete.reply.send(Err(UploadError::Rejected)).unwrap();
    wait_blocked(&s).await;
    assert_eq!(
        s.watch_timeline().snapshot().entries[0].sync,
        SyncState::Failed(WriteKind::Delete)
    );
    s.cancel_delete(id).await.unwrap();
    assert_eq!(s.cancel_delete(id).await, Err(Error::NotRetryable));
    let read = next(&mut rx).await;
    assert_eq!(read.action, "GET fragments/a");
    read.reply.send(Err(UploadError::Rejected)).unwrap();
    wait_blocked(&s).await;
    assert_eq!(
        s.watch_timeline().snapshot().entries[0].sync,
        SyncState::Failed(WriteKind::Reconcile)
    );
    assert_eq!(
        s.retry_if(id, SyncState::Failed(WriteKind::Delete)).await,
        Err(Error::NotRetryable)
    );
    s.retry(id).await.unwrap();
    let read = next(&mut rx).await;
    assert_eq!(read.action, "GET fragments/a");
    read.respond(versioned("theirs", 2));
    wait_blocked(&s).await;
    let v = s.watch_timeline().snapshot();
    assert_eq!(v.entries[0].text, "draft");
    assert_eq!(v.entries[0].sync, SyncState::EditConflict);
    assert_eq!(v.entries[0].conflict.as_ref().unwrap().text, "theirs");
    assert_eq!(s.retry(id).await, Err(Error::NotRetryable));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn rejected_create_and_edit_retry_exact_intent_across_login() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s.capture_text("draft".into()).await.unwrap();
    let post = next(&mut rx).await;
    post.reply.send(Err(UploadError::Rejected)).unwrap();
    wait_blocked(&s).await;
    assert_eq!(
        s.watch_timeline().snapshot().entries[0].sync,
        SyncState::Failed(WriteKind::Create)
    );
    s.retry(id).await.unwrap();
    let retry = next(&mut rx).await;
    assert_eq!(retry.body, post.body);
    retry.respond(row("a", "draft"));
    s.update_record(id, "edited").await.unwrap();
    let edit = next(&mut rx).await;
    edit.reply.send(Err(UploadError::Rejected)).unwrap();
    wait_blocked(&s).await;
    let (other, _) = login(&client, 2).await;
    assert!(!other.watch_timeline().snapshot().has_mutation_errors());
    let (s, mut rx) = login(&client, 1).await;
    assert_eq!(
        s.watch_timeline().snapshot().entries[0].sync,
        SyncState::Failed(WriteKind::Edit)
    );
    s.retry(id).await.unwrap();
    let retry = next(&mut rx).await;
    assert_eq!(retry.action, "PATCH fragments/a");
    assert_eq!(retry.body, edit.body);
    retry.respond(versioned("edited", 2));
    let mut w = s.watch_timeline();
    timeout(Duration::from_secs(3), async {
        while w.snapshot().entries[0].sync != SyncState::Synced {
            w.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(!w.snapshot().has_mutation_errors());
}

#[tokio::test]
async fn conflicting_create_can_fork_or_discard_without_replaying_the_old_key() {
    for discard in [false, true] {
        let client = Client::open(":memory:").await.unwrap();
        let (s, mut rx) = login(&client, 1).await;
        let id = s.capture_text("draft".into()).await.unwrap();
        let post = next(&mut rx).await;
        if discard {
            s.delete_record(id).await.unwrap();
        }
        post.reply.send(Err(UploadError::Conflict)).unwrap();
        wait_blocked(&s).await;
        assert_eq!(
            s.watch_timeline().snapshot().entries[0].sync,
            SyncState::CreateConflict
        );
        assert_eq!(s.retry(id).await, Err(Error::NotRetryable));
        if discard {
            s.delete_record(id).await.unwrap();
            assert!(s.watch_timeline().snapshot().entries.is_empty());
            assert!(rx.try_recv().is_err());
        } else {
            let new = s.save_as_new(id, "copy").await.unwrap();
            let create = next(&mut rx).await;
            assert_ne!(id, new);
            assert_eq!(create.body, json!({"key":new,"text":"copy"}));
        }
        assert!(!s.watch_timeline().snapshot().has_mutation_errors());
    }
}

#[tokio::test]
async fn missing_image_can_be_restored_and_retried_before_posting() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let id = s
        .capture(CaptureDraft {
            images: vec![LocalImage {
                local_path: file.to_str().unwrap().into(),
                mime_type: "image/png".into(),
                width: None,
                height: None,
            }],
            ..Default::default()
        })
        .await
        .unwrap();
    wait_blocked(&s).await;
    assert_eq!(
        s.watch_timeline().snapshot().entries[0].sync,
        SyncState::Failed(WriteKind::UploadImage)
    );
    assert!(rx.try_recv().is_err());
    std::fs::write(file, [1, 2, 3]).unwrap();
    s.retry(id).await.unwrap();
    let upload = next(&mut rx).await;
    assert_eq!(upload.action, "upload");
    upload.respond(json!({"id":"photo"}));
    let post = next(&mut rx).await;
    assert_eq!(post.body["media"], json!(["photo"]));
    assert_eq!(post.body["key"], json!(id));
}

#[tokio::test]
async fn single_edit_preserves_old_view_and_does_not_drop_other_writes_or_polls() {
    let client = Client::open(":memory:").await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    let mut pending = row("c", "analyzing");
    pending["enrichment_status"] = json!("pending");
    refresh(
        &s,
        &mut rx,
        json!([row("a", "first"), row("b", "second"), pending]),
    )
    .await;
    let before = s.watch_timeline().snapshot();
    let index = |text: &str| before.entries.iter().position(|e| e.text == text).unwrap();
    let a = index("first");
    let b = index("second");
    s.update_record_at(before.entries[a].local_id, Some(1), "first edited")
        .await
        .unwrap();
    let request = next(&mut rx).await;
    assert_eq!(request.action, "PATCH fragments/a");
    let middle = s.watch_timeline().snapshot();
    assert_eq!(before.entries[a].text, "first");
    assert_eq!(middle.entries[a].text, "first edited");
    assert!(Arc::ptr_eq(&before.entries[b], &middle.entries[b]));
    let poll = next(&mut rx).await;
    assert_eq!(poll.action, "GET fragments/c");
    poll.respond(row("c", "analyzing"));
    s.update_record(before.entries[b].local_id, "second edited")
        .await
        .unwrap();
    assert_eq!(s.watch_timeline().snapshot().pending_count(), 2);
    request.respond(versioned("first edited", 2));
    let other = next(&mut rx).await;
    assert_eq!(other.action, "PATCH fragments/b");
    assert_eq!(other.body["content"], "second edited");
}

#[tokio::test]
async fn undo_reconciliation_survives_restart_and_is_account_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("undo.db");
    let client = Client::open(&path).await.unwrap();
    let (s, mut rx) = login(&client, 1).await;
    refresh(&s, &mut rx, json!([row("a", "keep me")])).await;
    let id = s.watch_timeline().snapshot().entries[0].local_id;
    let token = s.archive_record(id, Some(1)).await.unwrap().unwrap();
    let move_request = next(&mut rx).await;
    s.recover(token).await.unwrap();
    move_request.respond(Value::Null);
    let pending = next(&mut rx).await;
    assert_eq!(pending.action, "GET fragments/a");
    drop(client);
    let client = Client::open(&path).await.unwrap();
    let (other, _) = login(&client, 2).await;
    assert!(other.watch_timeline().snapshot().entries.is_empty());
    assert_eq!(other.watch_timeline().snapshot().pending_count(), 0);
    let (s, mut rx) = login(&client, 1).await;
    let mut view = s.watch_timeline();
    assert_eq!(view.snapshot().entries[0].local_id, id);
    let check = next(&mut rx).await;
    assert_eq!(check.action, "GET fragments/a");
    check.reply.send(Err(UploadError::NotFound)).unwrap();
    let restore = next(&mut rx).await;
    assert_eq!(restore.action, format!("POST afterthoughts/{token}"));
    restore.respond(versioned("keep me", 2));
    timeout(Duration::from_secs(3), async {
        while view.snapshot().pending_count() > 0 {
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(view.snapshot().entries[0].sync, SyncState::Synced);
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM pending_restores", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
