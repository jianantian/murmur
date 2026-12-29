//! Release probe. Run each case in its own process with scripts/verify-scale.sh.
use murmur_core::*;
use rusqlite::params;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const ACCOUNT: &str = "0198a4c0-15e7-7000-8000-000000000001";
const PAGE: usize = 20;

struct History {
    size: usize,
    images: bool,
    changed: AtomicBool,
}

impl History {
    fn item(&self, i: usize) -> PageItem {
        let id = Uuid::from_u128((4 << 76) | (2 << 62) | i as u128).to_string();
        let mut v = serde_json::json!({
            "id":id,"content_version":1,"revision":2,"input_type":"text",
            "content":format!("散步笔记 {i}。沿着河岸走到桥边，记下今天想继续观察的问题。"),
            "title":format!("记录 {i}"),"tags":["观察","散步"],"enrichment_status":"done",
            "created_at":chrono::DateTime::from_timestamp(1700000000-i as i64,0).unwrap()
        });
        if self.images && i.is_multiple_of(5) {
            v["input_type"] = "image".into();
            v["media"] = serde_json::json!([{"id":id,"url":format!("https://example.invalid/{id}"),"mime_type":"image/jpeg","width":1200,"height":900}]);
        }
        if self.changed.load(Ordering::Relaxed) {
            v["revision"] = 3.into();
            v["title"] = format!("新版 {i}").into();
        }
        serde_json::from_value(v).unwrap()
    }

    fn seed(&self, path: &std::path::Path) {
        let mut db = rusqlite::Connection::open(path).unwrap();
        let tx = db.transaction().unwrap();
        for i in 0..self.size {
            let item = self.item(i);
            let id = &item.fragment.id;
            tx.prepare_cached(
                "INSERT INTO captures(local_id,owner,content,created_ms,created_us,input_type,delivery,server_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?1)",
            ).unwrap().execute(params![
                id, ACCOUNT, item.content, item.created_at.timestamp_millis(),
                item.created_at.timestamp_micros(), item.input_type,
                serde_json::to_string(&Delivery::Synced(item.fragment.clone())).unwrap()
            ]).unwrap();
            if !item.fragment.media.is_empty() {
                tx.prepare_cached(
                    "INSERT INTO capture_media(local_id,sort_order,local_path,mime_type,remote_id)
                     VALUES(?1,0,?2,'image/jpeg',?1)",
                )
                .unwrap()
                .execute(params![id, format!("media/{id}.jpg")])
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }
}

#[async_trait::async_trait]
impl Remote for History {
    fn account(&self) -> AccountId {
        AccountId::parse(ACCOUNT).unwrap()
    }
    async fn list(&self, cursor: Option<&str>) -> Result<Page, UploadError> {
        let start = cursor.map_or(0, |s| s.parse().unwrap());
        let end = (start + PAGE).min(self.size);
        Ok(Page {
            items: (start..end).map(|i| self.item(i)).collect(),
            has_more: end < self.size,
            next_cursor: (end < self.size).then(|| end.to_string()),
        })
    }
    async fn library(&self, _: &library::Request) -> Result<serde_json::Value, UploadError> {
        // Measure the local commit independently of network or ACK latency.
        std::future::pending().await
    }
    async fn create(&self, _: Uuid, _: &str) -> Result<Fragment, UploadError> {
        unreachable!()
    }
    async fn upload_voice(&self, _: Uuid, _: &[u8]) -> Result<PageItem, UploadError> {
        unreachable!()
    }
}

fn p95(mut samples: Vec<u128>) -> u128 {
    samples.sort_unstable();
    samples[(samples.len() * 95).div_ceil(100) - 1]
}

#[tokio::test]
#[ignore = "manual history scale probe"]
async fn history_scale() {
    let size = std::env::var("MURMUR_ROWS").unwrap().parse().unwrap();
    let images = std::env::var("MURMUR_IMAGES").unwrap() == "1";
    let history = Arc::new(History {
        size,
        images,
        changed: AtomicBool::new(false),
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite");
    drop(Client::open(&path).await.unwrap());
    history.seed(&path);
    let mut opens = vec![];
    for _ in 0..20 {
        let start = Instant::now();
        let client = Client::open(&path).await.unwrap();
        let s = client.sign_in(history.clone()).await.unwrap();
        let view = s.watch_timeline().snapshot();
        opens.push(start.elapsed().as_micros());
        assert_eq!(view.entries.len(), size);
        assert_eq!(view.entries[0].media.len(), usize::from(images));
    }
    let client = Client::open(&path).await.unwrap();
    let s = client.sign_in(history.clone()).await.unwrap();
    let mut w = s.watch_timeline();
    let mut pages = vec![];
    let start = Instant::now();
    s.refresh().await.unwrap();
    let first = start.elapsed().as_micros();
    for _ in 0..20 {
        let start = Instant::now();
        s.load_more().await.unwrap();
        pages.push(start.elapsed().as_micros());
        assert_eq!(w.snapshot().entries.len(), size);
    }
    if std::env::var_os("MURMUR_FULL_HISTORY").is_some() {
        let start = Instant::now();
        s.sync_all().await.unwrap();
        println!("full_cached_ms={}", start.elapsed().as_millis());
        let complete = w.snapshot();
        assert_eq!(complete.entries.len(), size);
        assert!(!complete.has_more);
        assert_eq!(
            complete.entries.last().unwrap().text,
            history.item(size - 1).content
        );
    }
    if std::env::var_os("MURMUR_CHANGED_PAGES").is_some() {
        history.changed.store(true, Ordering::Relaxed);
        s.refresh().await.unwrap();
        let mut changed = Vec::new();
        for page in 1..=20 {
            let start = Instant::now();
            s.load_more().await.unwrap();
            changed.push(start.elapsed().as_micros());
            let view = w.snapshot();
            let Delivery::Synced(f) = &view.entries[page * PAGE].delivery else {
                panic!()
            };
            assert_eq!(f.revision, 3);
        }
        println!("changed_page_p95_us={}", p95(changed));
    }
    let id = w.snapshot().entries[0].local_id;
    let mut edits = vec![];
    for i in 0..20 {
        let text = format!("修改 {i}");
        let start = Instant::now();
        s.update_record(id, &text).await.unwrap();
        edits.push(start.elapsed().as_micros());
        assert_eq!(w.snapshot().entries[0].text, text);
    }
    assert_eq!(w.snapshot().pending_count(), 1);
    println!(
        "rows={size} images={images} open_p95_us={} first_us={first} page_p95_us={} edit_p95_us={}",
        p95(opens),
        p95(pages),
        p95(edits)
    );
}
