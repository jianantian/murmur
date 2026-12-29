//! Exercise the real Axum routes with a loopback OIDC issuer.
use murmur_core::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::Arc,
};

struct FixtureToken(String);

#[async_trait::async_trait]
impl Credentials for FixtureToken {
    async fn token(&self, _: AccountId, _: bool) -> Result<String, UploadError> {
        Ok(self.0.clone())
    }
}

#[tokio::test]
#[ignore = "builds the Rust server test fixture"]
async fn server_paginates_equal_timestamps_and_filters_accounts() {
    let mut server = Command::new(env!("CARGO"))
        .current_dir("../../server")
        .args([
            "test",
            "--locked",
            "--lib",
            "tests::client_fixture",
            "--",
            "--ignored",
            "--exact",
            "--nocapture",
        ])
        .env("MURMUR_CLIENT_FIXTURE", "1")
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let line = (&mut output)
        .lines()
        .map_while(std::result::Result::ok)
        .find(|line| line.starts_with("fixture "))
        .expect("server fixture");
    let (_, rest) = line.split_once(' ').unwrap();
    let (url, token) = rest.split_once(' ').unwrap();
    let remote = Arc::new(
        HttpRemote::development(
            url,
            AccountId::parse("0198a4c0-15e7-7000-8000-000000000001").unwrap(),
            Arc::new(FixtureToken(token.into())),
        )
        .unwrap(),
    );
    // Exercise both ends of the WebSocket with the fixture ASR. The timeline below
    // must still contain only the original rows until a separate commit.
    let (tx, frames) = tokio::sync::mpsc::channel(1);
    let (preview, mut updates) = tokio::sync::watch::channel(voice::Preview::Listening);
    let capture = async move {
        tx.send(zeroize::Zeroizing::new([1, 0, 2, 0].repeat(480)))
            .await
            .unwrap();
        updates.changed().await.unwrap();
        assert_eq!(
            *updates.borrow(),
            voice::Preview::Live {
                committed: String::new(),
                draft: "记".into()
            }
        );
        drop(tx);
    };
    let stream = remote.stream_voice(voice::StreamInput {
        frames,
        preview,
        session_id: Default::default(),
    });
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(stream, capture)
    })
    .await
    .unwrap();
    assert_eq!(result.as_deref(), Some("记录"));

    let client = Client::open(":memory:").await.unwrap();
    let s = client.sign_in(remote.clone()).await.unwrap();
    s.refresh().await.unwrap();
    let mut timeline = s.watch_timeline();
    for expected in [20, 40, 43] {
        let rows = timeline.snapshot();
        assert_eq!(rows.entries.len(), expected);
        assert!(rows.entries.iter().all(|e| e.text.starts_with("note ")));
        assert_eq!(rows.has_more, expected < 43);
        if rows.has_more {
            s.load_more().await.unwrap();
        }
    }
    let first = timeline.snapshot().entries[0].local_id;
    s.sync_all().await.unwrap();
    assert_eq!(timeline.snapshot().entries.len(), 43);
    assert_eq!(timeline.snapshot().entries[0].local_id, first);
    let pcm = (0..48000)
        .map(|i| (12000.0 * (i as f32 * std::f32::consts::TAU * 440.0 / 48000.0).sin()) as i16)
        .collect();
    let mut clip = s.voice_from_pcm(pcm, 48000).await.unwrap();
    let voice_id = clip.upload().await.unwrap();
    assert_eq!(clip.upload().await.unwrap(), voice_id);
    let voice = timeline.snapshot();
    assert_eq!(voice.entries.len(), 44);
    let entry = voice
        .entries
        .iter()
        .find(|e| e.input_type == "voice")
        .unwrap();
    assert_eq!(entry.text, "合成语音联调");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !timeline.snapshot().entries.iter().any(|e| {
            matches!(&e.delivery, Delivery::Synced(f)
                if f.id == voice_id && f.enrichment_status == Enrichment::Done && f.title == "语音测试")
        }) {
            timeline.changed().await.unwrap();
        }
    })
    .await
    .expect("voice analysis did not reach the client automatically");
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        concurrent_edits(&s, entry.local_id, &voice_id, remote),
    )
    .await
    .expect("two-client conflict was not resolved");
    // The two-device exercise deletes both the original and the recovered copy.
    assert_eq!(timeline.snapshot().entries.len(), 43);
    s.refresh().await.unwrap();
    assert_eq!(timeline.snapshot().entries.len(), 43);
    check_library(&s, &client).await;
    writeln!(server.stdin.take().unwrap()).unwrap();
    assert!(server.wait().unwrap().success());
}

async fn concurrent_edits(
    first: &Session,
    local_id: Uuid,
    server_id: &str,
    remote: Arc<HttpRemote>,
) {
    let client = Client::open(":memory:").await.unwrap();
    let second = client.sign_in(remote).await.unwrap();
    second.refresh_fragment(server_id).await.unwrap();
    let mut view = second.watch_timeline();
    let other_id = view.snapshot().entries[0].local_id;
    let mut first_view = first.watch_timeline();
    first.update_record(local_id, "first device").await.unwrap();
    while first_view.snapshot().pending_count() > 0 {
        first_view.changed().await.unwrap();
    }
    second
        .update_record(other_id, "second device")
        .await
        .unwrap();
    while view.snapshot().entries[0].conflict.is_none() {
        view.changed().await.unwrap();
    }
    let snapshot = view.snapshot();
    let entry = &snapshot.entries[0];
    let current = entry.conflict.as_ref().unwrap();
    assert_eq!(entry.text, "second device");
    assert_eq!(current.text, "first device");
    assert_eq!(current.content_version, 2);
    second
        .resolve_edit(other_id, current.content_version, "merged")
        .await
        .unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    first.refresh_fragment(server_id).await.unwrap();
    let refreshed = first_view.snapshot();
    let note = refreshed
        .entries
        .iter()
        .find(|e| e.local_id == local_id)
        .unwrap();
    assert_eq!(note.text, "merged");
    assert!(matches!(&note.delivery, Delivery::Synced(f) if f.content_version==Some(3)));
    // A third edit beats the second device's stale delete.
    first
        .update_record(local_id, "changed elsewhere")
        .await
        .unwrap();
    while first_view.snapshot().pending_count() > 0 {
        first_view.changed().await.unwrap();
    }
    second.delete_record_at(other_id, Some(3)).await.unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    let stale = view.snapshot();
    let conflict = stale.entries[0].conflict.as_ref().unwrap();
    assert_eq!(conflict.content_version, 4);
    assert_eq!(conflict.text, "changed elsewhere");
    second
        .resolve_edit(other_id, 4, "changed elsewhere")
        .await
        .unwrap();

    // The first device now deletes the version it actually saw.
    first.delete_record_at(local_id, Some(4)).await.unwrap();
    while first_view.snapshot().pending_count() > 0 {
        first_view.changed().await.unwrap();
    }
    second
        .update_record(other_id, "offline draft")
        .await
        .unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    assert!(view.snapshot().entries[0].remote_deleted);
    let recovered = second.save_as_new(other_id, "offline draft").await.unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    let copy = view.snapshot();
    let Delivery::Synced(f) = &copy.entries[0].delivery else {
        panic!("missing recovered record")
    };
    assert_ne!(f.id, server_id);
    assert_eq!(f.id, recovered.to_string());
    assert!(f.revision > 0);
    assert_eq!(f.content_version, Some(1));
    first.refresh_fragment(&f.id).await.unwrap();
    assert!(
        first_view
            .snapshot()
            .entries
            .iter()
            .any(|e| e.text == "offline draft")
    );
    let token = second
        .archive_record(recovered, Some(1))
        .await
        .unwrap()
        .unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    assert!(second.local_afterthoughts().await.unwrap().is_empty());
    assert!(
        first
            .cloud_afterthoughts()
            .await
            .unwrap()
            .iter()
            .any(|a| a.token == token)
    );
    first.recover(token).await.unwrap();
    second.refresh_fragment(&f.id).await.unwrap();
    let snap = view.snapshot();
    let restored = snap
        .entries
        .iter()
        .find(|e| e.text == "offline draft")
        .unwrap();
    assert!(matches!(&restored.delivery,Delivery::Synced(f) if f.content_version==Some(2)));
    second.delete_record(restored.local_id).await.unwrap();
    while view.snapshot().pending_count() > 0 {
        view.changed().await.unwrap();
    }
    first.sync_all().await.unwrap();
}

async fn check_library(s: &Session, client: &Client) {
    use library::Period;
    use spines::Visibility;
    let mut threads = s.threads();
    threads.refresh().await.unwrap();
    assert_eq!(threads.items().len(), 20);
    threads.load_more().await.unwrap();
    assert!(!threads.has_more());
    assert_eq!(threads.items().len(), 22);
    assert!(threads.items().iter().all(|t| t.title.starts_with("topic")));
    let id = &threads.items()[0].id;
    assert_eq!(s.thread(id).await.unwrap().thread.id, *id);
    assert_eq!(s.refresh_thread(id).await.unwrap().id, *id);
    let mut summaries = s.summaries(Some(Period::Daily));
    summaries.refresh().await.unwrap();
    summaries.load_more().await.unwrap();
    assert_eq!(summaries.items().len(), 22);
    assert!(
        summaries
            .items()
            .iter()
            .all(|t| t.content == "test" && t.period == Period::Daily)
    );
    let summary = &summaries.items()[0];
    assert_eq!(s.summary(&summary.id).await.unwrap().id, summary.id);
    assert!(s.current_summary(Period::Daily).await.unwrap().is_none());
    assert_eq!(
        s.generate_summary(Period::Daily, Some("2026-02-01".parse().unwrap()), true)
            .await
            .unwrap()
            .content,
        "生成"
    );
    let view = s.review_spines().await.unwrap();
    let id = &view.spines[0].id;
    let detail = s.spine(id).await.unwrap();
    let assertion = &detail.spine.assertions[0];
    let evidence = &assertion.evidence[0];
    let mut source = s.spine_source(&evidence.source_id).await.unwrap();
    assert_eq!(source.quote(evidence), Some("🍎记录"));
    source.content_hash.clear();
    assert_eq!(source.quote(evidence), None);
    let adjusted = s.adjust_spine(id, "改名").await.unwrap();
    let proposal = &adjusted.proposals[0];
    assert_eq!(proposal.before[0].title, "记录");
    assert!(
        s.decide_proposal(&proposal.id, false)
            .await
            .unwrap()
            .proposals
            .is_empty()
    );
    assert_eq!(
        s.message_spine(id, "什么？").await.unwrap().messages.len(),
        2
    );
    assert_eq!(
        s.edit_spine(id, Some(" 我的 "), Some(Visibility::Hidden))
            .await
            .unwrap()
            .spine
            .title,
        "我的"
    );
    assert!(s.spines(false).await.unwrap().spines.is_empty());
    assert_eq!(s.spines(true).await.unwrap().spines.len(), 1);
    s.deny_assertion(id, &assertion.id).await.unwrap();
    s.set_spine_participation(&source.id, false).await.unwrap();
    assert!(s.watch_timeline().snapshot().entries.iter().any(|e|matches!(&e.delivery,Delivery::Synced(f) if f.id==source.id && !f.spine_analysis_enabled)));
    assert!(matches!(
        s.spine_source(&source.id).await,
        Err(Error::Library(UploadError::NotFound))
    ));
    let guest = client.guest().await.unwrap();
    assert!(threads.items().is_empty());
    assert_eq!(summaries.refresh().await, Err(Error::SessionChanged));
    assert_eq!(guest.threads().refresh().await, Err(Error::Guest));
}
