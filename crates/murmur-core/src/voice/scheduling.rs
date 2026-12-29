use super::{Live, Preview, StreamInput};
use crate::*;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

#[derive(Default)]
struct Api {
    image: Notify,
    release: Notify,
    query: Notify,
    cancelled: Notify,
}

fn item(id: &str) -> PageItem {
    serde_json::from_value(json!({
        "id":id,"content":id,"created_at":"2026-01-01T00:00:00Z",
        "input_type":"voice","title":id,"tags":[],"enrichment_status":"done"
    }))
    .unwrap()
}

#[async_trait::async_trait]
impl Remote for Api {
    fn account(&self) -> AccountId {
        AccountId::parse("0198a4c0-15e7-7000-8000-000000000001").unwrap()
    }
    async fn upload_image(
        &self,
        bytes: Vec<u8>,
        _: &str,
        _: &str,
        _: Option<u32>,
        _: Option<u32>,
    ) -> Result<UploadedMedia, UploadError> {
        assert_eq!(bytes, b"photo");
        self.image.notify_one();
        self.release.notified().await;
        Ok(serde_json::from_value(json!({"id":"picture"})).unwrap())
    }
    async fn create(&self, _: Uuid, _: &str) -> Result<Fragment, UploadError> {
        unreachable!()
    }
    async fn create_with_attachments(
        &self,
        _: Uuid,
        _: &str,
        _: &str,
        _: &[String],
        media: &[String],
    ) -> Result<Fragment, UploadError> {
        assert_eq!(media, ["picture"]);
        Ok(item("saved").fragment)
    }
    async fn list(&self, _: Option<&str>) -> Result<Page, UploadError> {
        Ok(Page {
            items: vec![item("page")],
            has_more: false,
            next_cursor: None,
        })
    }
    async fn upload_voice(&self, _: Uuid, wav: &[u8]) -> Result<PageItem, UploadError> {
        assert!(wav.starts_with(b"RIFF"));
        Ok(item("voice"))
    }
    async fn library(&self, req: &library::Request) -> Result<Value, UploadError> {
        let id = &req.path()[1];
        if id == "blocked" {
            struct InFlight<'a>(&'a Notify);
            impl Drop for InFlight<'_> {
                fn drop(&mut self) {
                    self.0.notify_one();
                }
            }
            let _request = InFlight(&self.cancelled);
            self.query.notify_one();
            std::future::pending::<()>().await;
        }
        sleep(Duration::from_millis(20)).await;
        Ok(json!({
            "id":id,"type":"daily","content":"summary","created_at":"today",
            "date_range_start":"today","date_range_end":"today","fragment_count":1
        }))
    }
    async fn stream_voice(&self, mut input: StreamInput) -> Option<String> {
        assert_eq!(input.frames.recv().await.unwrap().len(), 1920);
        sleep(Duration::from_millis(40)).await;
        input.preview.send_replace(Preview::Text("first".into()));
        Some("first".into())
    }
}

async fn stall(s: &Session, api: &Api) {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"photo").unwrap();
    s.capture(CaptureDraft {
        images: vec![LocalImage {
            local_path: file.path().to_str().unwrap().into(),
            mime_type: "image/png".into(),
            width: None,
            height: None,
        }],
        ..Default::default()
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(3), api.image.notified())
        .await
        .unwrap();
}

async fn preview(s: &Session) -> Duration {
    let start = Instant::now();
    let (mut live, mut tap) = Live::start(s.clone());
    tap(&[1; 960]);
    live.preview.changed().await.unwrap();
    assert_eq!(*live.preview.borrow(), Preview::Text("first".into()));
    start.elapsed()
}

async fn summary(s: &Session) -> Duration {
    let start = Instant::now();
    assert_eq!(s.summary("today").await.unwrap().content, "summary");
    start.elapsed()
}

#[tokio::test]
async fn image_does_not_block_reads_or_voice() {
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(Api::default());
    let s = client.sign_in(api.clone()).await.unwrap();
    stall(&s, &api).await;
    let mut clip = s.voice_from_pcm(vec![1000; 4410], 44100).await.unwrap();
    timeout(Duration::from_secs(2), async {
        let (_, _, page) = tokio::join!(summary(&s), preview(&s), s.refresh());
        page.unwrap();
        assert!(
            s.watch_timeline()
                .snapshot()
                .entries
                .iter()
                .any(|e| e.text == "page")
        );
        assert_eq!(clip.upload().await.unwrap(), "voice");
    })
    .await
    .expect("reads and voice must finish before releasing the image upload");
    let mut timeline = s.watch_timeline();
    assert_eq!(timeline.snapshot().pending_count(), 1);
    api.release.notify_one();
    timeout(Duration::from_secs(2), async {
        while timeline.snapshot().pending_count() > 0 {
            timeline.changed().await.unwrap();
        }
    })
    .await
    .expect("upload did not resume");
    let state = timeline.snapshot();
    assert_eq!(state.entries.len(), 3);
    for id in ["page", "voice", "saved"] {
        assert!(
            state
                .entries
                .iter()
                .any(|e| matches!(&e.delivery,Delivery::Synced(f) if f.id==id))
        );
    }
}

#[tokio::test]
async fn sign_out_cancels_active_query_and_revokes_its_result() {
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(Api::default());
    let s = client.sign_in(api.clone()).await.unwrap();
    let query = tokio::spawn(async move { s.summary("blocked").await });
    timeout(Duration::from_secs(2), async {
        api.query.notified().await;
        let guest = client.guest().await.unwrap();
        assert_eq!(query.await.unwrap(), Err(Error::SessionChanged));
        api.cancelled.notified().await;
        assert!(guest.watch_timeline().snapshot().entries.is_empty());
    })
    .await
    .expect("old account request did not cancel");
}

#[tokio::test]
async fn closing_a_page_cancels_its_read_and_does_not_block_the_next_page() {
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(Api::default());
    let session = client.sign_in(api.clone()).await.unwrap();
    let page = session.clone();
    let read = tokio::spawn(async move { page.summary("blocked").await });
    timeout(Duration::from_secs(2), async {
        api.query.notified().await;
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        api.cancelled.notified().await;
        summary(&session).await;
    })
    .await
    .expect("the abandoned page still owns a request");
}

// Controlled scheduling probe. A 20 ms read and a 40 ms simulated recognition
// run together. Compare median P95 across five paired runs, investigate >10%.
#[tokio::test]
#[ignore = "manual scheduling latency comparison"]
async fn backlog_latency() {
    for round in 1..=5 {
        for backlog in [false, true] {
            let client = Client::open(":memory:").await.unwrap();
            let api = Arc::new(Api::default());
            let s = client.sign_in(api.clone()).await.unwrap();
            if backlog {
                stall(&s, &api).await;
            }
            let mut reads = Vec::new();
            let mut previews = Vec::new();
            for i in 0..=20 {
                let (read, first) = timeout(Duration::from_secs(2), async {
                    tokio::join!(summary(&s), preview(&s))
                })
                .await
                .expect("probe stalled");
                if i > 0 {
                    reads.push(read.as_micros());
                    previews.push(first.as_micros());
                }
            }
            assert_eq!(
                s.watch_timeline().snapshot().pending_count(),
                usize::from(backlog)
            );
            reads.sort_unstable();
            previews.sort_unstable();
            println!(
                "round={round} backlog={backlog} read_p95_us={} preview_p95_us={}",
                reads[18], previews[18]
            );
        }
    }
}
