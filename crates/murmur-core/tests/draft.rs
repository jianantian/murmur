use murmur_core::{CaptureDraft, Client, Error, LocalImage};

fn images(count: usize) -> Vec<LocalImage> {
    (0..count)
        .map(|i| LocalImage {
            local_path: format!("image-{i}.png"),
            mime_type: "image/png".into(),
            width: None,
            height: None,
        })
        .collect()
}

#[tokio::test]
async fn mixed_and_image_only_notes_keep_type_and_order_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("draft.db");
    let mixed;
    {
        let client = Client::open(&db).await.unwrap();
        let s = client.guest().await.unwrap();
        mixed = s
            .capture(CaptureDraft {
                text: "  note  ".into(),
                voice_session_ids: vec!["clip".into()],
                images: images(2),
            })
            .await
            .unwrap();
        s.capture(CaptureDraft {
            text: "  ".into(),
            voice_session_ids: vec![],
            images: images(9),
        })
        .await
        .unwrap();
    }
    let client = Client::open(&db).await.unwrap();
    let view = client.guest().await.unwrap().watch_timeline().snapshot();
    assert_eq!(view.entries.len(), 2);
    let note = view.entries.iter().find(|e| e.local_id == mixed).unwrap();
    assert_eq!(note.text, "note");
    assert_eq!(note.input_type, "voice");
    assert_eq!(note.media.len(), 2);
    let photo = view.entries.iter().find(|e| e.local_id != mixed).unwrap();
    assert_eq!(photo.input_type, "image");
    assert_eq!(photo.media.len(), 9);
    for (i, image) in photo.media.iter().enumerate() {
        assert_eq!(
            image.local_path.as_deref(),
            Some(format!("image-{i}.png").as_str())
        );
    }
}

#[tokio::test]
async fn too_many_images_rejects_the_whole_note() {
    let client = Client::open(":memory:").await.unwrap();
    let s = client.guest().await.unwrap();
    assert_eq!(
        s.capture(CaptureDraft {
            text: "note".into(),
            voice_session_ids: vec![],
            images: images(10)
        })
        .await,
        Err(Error::InvalidInput)
    );
    assert!(s.watch_timeline().snapshot().entries.is_empty());
}
