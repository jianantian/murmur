use murmur_core::*;

#[tokio::test]
#[ignore = "local P95 probe, run on an idle host with --ignored --nocapture"]
async fn local_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let client = Client::open(&path).await.unwrap();
    let mut db = rusqlite::Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    for i in 0..1000 {
        tx.execute(
            "INSERT INTO captures(local_id,owner,content,created_ms,delivery) VALUES (?1,'','test',?2,?3)",
            rusqlite::params![Uuid::new_v4().to_string(), i, r#"{"Pending":{"attempts":0,"due_ms":0}}"#],
        ).unwrap();
    }
    tx.commit().unwrap();
    drop(db);
    let session = client.guest().await.unwrap();
    let mut view = session.watch_timeline();
    let id = view.snapshot().entries[0].local_id;
    let mut results = vec![];
    for i in 0..110 {
        let text = format!("edit {i}");
        let start = std::time::Instant::now();
        session.update_record(id, &text).await.unwrap();
        let dt = start.elapsed().as_micros();
        let snapshot = view.snapshot();
        assert_eq!(snapshot.entries.len(), 1000);
        assert_eq!(snapshot.entries[0].text, text);
        if i >= 10 {
            results.push(dt);
        }
    }
    results.sort();
    println!("p95_us {}", results[94]);
}
