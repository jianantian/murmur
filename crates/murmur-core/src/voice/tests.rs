use super::*;
use crate::{AccountId, Client, Credentials, HttpRemote};
use axum::{
    Json, Router,
    extract::ws::{Message, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde_json::{Value, json};

struct Tokens;
#[async_trait::async_trait]
impl Credentials for Tokens {
    async fn token(&self, _: AccountId, _: bool) -> Result<String, UploadError> {
        Ok("test".into())
    }
}

fn remote(origin: &str, suffix: u8) -> Arc<HttpRemote> {
    let account =
        AccountId::parse(&format!("0198a4c0-15e7-7000-8000-00000000000{suffix}")).unwrap();
    Arc::new(HttpRemote::development(origin, account, Arc::new(Tokens)).unwrap())
}

#[tokio::test]
async fn streaming_opt_in_is_local_to_the_account_and_persistent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("voice.db");
    let origin = "http://127.0.0.1:1";
    {
        let client = Client::open(&path).await.unwrap();
        let a = client.sign_in(remote(origin, 1)).await.unwrap();
        assert_eq!(
            a.recognition_mode().await.unwrap(),
            RecognitionMode::Streaming
        );
        a.set_recognition_mode(RecognitionMode::Batch)
            .await
            .unwrap();
        let b = client.sign_in(remote(origin, 2)).await.unwrap();
        assert_eq!(
            b.recognition_mode().await.unwrap(),
            RecognitionMode::Streaming
        );
        assert_eq!(
            a.set_recognition_mode(RecognitionMode::Streaming).await,
            Err(Error::SessionChanged)
        );
    }
    let client = Client::open(&path).await.unwrap();
    let a = client.sign_in(remote(origin, 1)).await.unwrap();
    assert_eq!(a.recognition_mode().await.unwrap(), RecognitionMode::Batch);
    a.set_recognition_mode(RecognitionMode::Streaming)
        .await
        .unwrap();
    assert_eq!(
        a.recognition_mode().await.unwrap(),
        RecognitionMode::Streaming
    );
}

#[tokio::test]
async fn stream_preview_cancel_commit_retry_and_batch_fallback() {
    let (tx, mut posted) = mpsc::unbounded_channel();
    let batch = tx.clone();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let item = || {
        Json(
            json!({"id":"v1","title":"","tags":[],"enrichment_status":"done","content":"完整","input_type":"voice","created_at":"2026-12-21T12:00:00Z"}),
        )
    };
    let app = Router::new()
        .route(
            "/api/v1/fragments/voice/stream",
            get(|headers: HeaderMap, ws: WebSocketUpgrade| async move {
                assert_eq!(headers["authorization"], "Bearer test");
                ws.on_upgrade(|mut socket| async move {
                    let Some(Ok(Message::Binary(frame))) = socket.recv().await else {
                        return;
                    };
                    if frame[0] == 0 {
                        return;
                    }
                    assert_eq!(frame.as_ref(), &[1, 0, 2, 0]);
                    socket
                        .send(Message::Text(json!({"preview":"完"}).to_string().into()))
                        .await
                        .unwrap();
                    if let Some(Ok(Message::Text(command))) = socket.recv().await {
                        assert_eq!(command, "finish");
                        socket
                            .send(Message::Text(json!({"final":"完整"}).to_string().into()))
                            .await
                            .unwrap();
                    }
                })
            }),
        )
        .route(
            "/api/v1/fragments",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let n = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tx.send((headers["idempotency-key"].clone(), body)).unwrap();
                async move {
                    (
                        if n == 0 {
                            StatusCode::SERVICE_UNAVAILABLE
                        } else {
                            StatusCode::CREATED
                        },
                        item(),
                    )
                }
            }),
        )
        .route(
            "/api/v1/fragments/voice",
            post(move |h: HeaderMap| {
                batch
                    .send((h["idempotency-key"].clone(), json!("batch")))
                    .unwrap();
                async move { (StatusCode::CREATED, item()) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Client::open(":memory:").await.unwrap();
    let session = client.sign_in(remote(&origin, 1)).await.unwrap();
    for scenario in ["cancel", "save", "disconnect", "revoke"] {
        let (live, mut tap) = Live::start(session.clone());
        let mut preview = live.preview.clone();
        tap(if scenario == "disconnect" {
            &[0, 0]
        } else {
            &[1, 2]
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), preview.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(posted.try_recv().is_err());
        if scenario == "revoke" {
            client.guest().await.unwrap();
            assert!(live.finish().await.is_none());
            assert!(posted.try_recv().is_err());
            continue;
        }
        if scenario == "cancel" {
            assert_eq!(*preview.borrow(), Preview::Text("完".into()));
            drop(live);
            drop(tap);
            continue;
        }
        drop(tap);
        let mut clip = session.voice_from_pcm(vec![1; 1600], 16000).await.unwrap();
        clip.live = Some(live);
        if scenario == "save" {
            assert_eq!(
                clip.upload().await,
                Err(VoiceError::Upload(UploadError::Transient))
            );
            let first = posted.try_recv().unwrap();
            assert_eq!(first.1, json!({"input_type":"voice","content":"完整"}));
            assert_eq!(clip.upload().await.unwrap(), "v1");
            assert_eq!(posted.try_recv().unwrap(), first);
        } else {
            assert_eq!(*preview.borrow(), Preview::BatchFallback);
            assert_eq!(clip.upload().await.unwrap(), "v1");
            assert_eq!(posted.try_recv().unwrap().1, "batch");
        }
        assert_eq!(session.watch_timeline().snapshot().entries[0].text, "完整");
    }
    server.abort();
}

#[tokio::test]
async fn overflow_discards_the_live_result() {
    let client = Client::open(":memory:").await.unwrap();
    let session = client
        .sign_in(remote("http://127.0.0.1:1", 1))
        .await
        .unwrap();
    let (live, mut tap) = Live::start(session);
    // On the current-thread runtime the consumer cannot run until we yield.
    for _ in 0..129 {
        tap(&[1, 2]);
    }
    let preview = live.preview.clone();
    assert!(live.finish().await.is_none());
    assert_eq!(*preview.borrow(), Preview::BatchFallback);
}
