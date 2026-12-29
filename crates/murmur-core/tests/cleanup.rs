use murmur_core::{CaptureDraft, Client, Error, LocalImage, Session, Uuid};
use std::{fs, path::Path};

async fn save(session: &Session, file: &Path) -> Uuid {
    session
        .capture(CaptureDraft {
            text: "note".into(),
            voice_session_ids: vec!["clip".into()],
            images: vec![LocalImage {
                local_path: file.to_str().unwrap().into(),
                mime_type: "image/png".into(),
                width: None,
                height: None,
            }],
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn rollback_keeps_the_image_and_only_the_last_delete_reclaims_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("murmur.sqlite3");
    let file = dir.path().join("media/photo.png");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, b"pixels").unwrap();
    let client = Client::open(&db).await.unwrap();
    let session = client.guest().await.unwrap();
    let first = save(&session, &file).await;
    let second = save(&session, &file).await;
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_delete AFTER DELETE ON captures
        BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    )
    .unwrap();
    assert_eq!(session.delete_record(first).await, Err(Error::Storage));
    assert_eq!(session.watch_timeline().snapshot().entries.len(), 2);
    assert_eq!(fs::read(&file).unwrap(), b"pixels");
    conn.execute_batch("DROP TRIGGER reject_delete").unwrap();
    session.delete_record(first).await.unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"pixels");
    session.delete_record(second).await.unwrap();
    assert!(!file.exists());
    for table in ["capture_media", "capture_voice_sessions"] {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[tokio::test]
async fn failed_unlink_retries_on_reopen_without_touching_external_files() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("murmur.sqlite3");
    let file = dir.path().join("media/busy.png");
    fs::create_dir_all(&file).unwrap();
    let external = dir.path().join("media/../outside.png");
    fs::write(&external, b"keep").unwrap();
    {
        let client = Client::open(&db).await.unwrap();
        let session = client.guest().await.unwrap();
        for path in [&file, &external] {
            session
                .delete_record(save(&session, path).await)
                .await
                .unwrap();
        }
        assert!(session.watch_timeline().snapshot().entries.is_empty());
        assert!(file.is_dir());
    }
    fs::remove_dir(&file).unwrap();
    fs::write(&file, b"now removable").unwrap();
    let _client = Client::open(db).await.unwrap();
    assert!(!file.exists());
    assert_eq!(fs::read(external).unwrap(), b"keep");
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_media_directory_cannot_redirect_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(external.path(), dir.path().join("media")).unwrap();
    let file = dir.path().join("media/photo.png");
    fs::write(&file, b"keep").unwrap();
    let client = Client::open(dir.path().join("murmur.sqlite3"))
        .await
        .unwrap();
    let session = client.guest().await.unwrap();
    session
        .delete_record(save(&session, &file).await)
        .await
        .unwrap();
    assert_eq!(fs::read(file).unwrap(), b"keep");
}

#[tokio::test]
async fn afterthoughts_restore_on_restart_or_release_media_on_expiry_and_purge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("murmur.sqlite3");
    let image = dir.path().join("media/photo.png");
    fs::create_dir(image.parent().unwrap()).unwrap();
    for expire in [false, true] {
        fs::write(&image, b"pixels").unwrap();
        let client = Client::open(&path).await.unwrap();
        let s = client.guest().await.unwrap();
        let id = save(&s, &image).await;
        let token = s.archive_record(id, None).await.unwrap().unwrap();
        assert!(s.watch_timeline().snapshot().entries.is_empty());
        assert!(image.exists());
        drop(client);
        let client = Client::open(&path).await.unwrap();
        let s = client.guest().await.unwrap();
        assert_eq!(s.local_afterthoughts().await.unwrap()[0].images, 1);
        s.recover(token).await.unwrap();
        let snap = s.watch_timeline().snapshot();
        assert_eq!(snap.entries[0].local_id, id);
        assert_eq!(snap.entries[0].media.len(), 1);
        assert!(s.recover(token).await.is_err());
        let token = s.archive_record(id, None).await.unwrap().unwrap();
        if expire {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute("UPDATE afterthoughts SET deleted_ms=0", [])
                .unwrap();
        } else {
            s.purge(token).await.unwrap();
        }
        assert!(s.local_afterthoughts().await.unwrap().is_empty());
        assert!(!image.exists());
    }
}
