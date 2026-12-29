use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use murmur_core::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const A: &str = "0198a4c0-15e7-7000-8000-000000000001";
struct Tokens;

#[async_trait::async_trait]
impl Credentials for Tokens {
    async fn token(&self, account: AccountId, refresh: bool) -> Result<String, UploadError> {
        assert_eq!(account, AccountId::parse(A).unwrap());
        Ok(if refresh { "new" } else { "old" }.into())
    }
}

#[tokio::test]
async fn posts_the_same_key_and_body_on_refresh_and_replay() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let calls = seen.clone();
    let router = Router::new().route(
        "/api/v1/fragments",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let calls = calls.clone();
            async move {
                calls
                    .lock()
                    .unwrap()
                    .push((headers["idempotency-key"].clone(), body));
                if headers["authorization"] == "Bearer old" {
                    return (StatusCode::UNAUTHORIZED, Json(Value::Null));
                }
                assert_eq!(headers["authorization"], "Bearer new");
                (
                    StatusCode::CREATED,
                    Json(json!({
                        "id":"remote", "title":"今日", "tags":["日记"], "content":"一条记录",
                        "thread_id":null, "enrichment_status":"done", "entities":[]
                    })),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let remote =
        HttpRemote::development(&origin, AccountId::parse(A).unwrap(), Arc::new(Tokens)).unwrap();
    let key = Uuid::new_v4();
    for _ in 0..2 {
        let got = remote.create(key, "一条记录").await.unwrap();
        assert_eq!(got.enrichment_status, Enrichment::Done);
        assert_eq!(got.title, "今日");
    }
    server.abort();
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for (header, body) in requests.iter() {
        assert_eq!(header, key.to_string().as_str());
        assert_eq!(body, &json!({"content":"一条记录","input_type":"text"}));
    }
}

#[test]
fn rejects_untrusted_configuration() {
    let account = AccountId::parse(A).unwrap();
    assert!(AccountId::parse(&Uuid::new_v4().to_string()).is_err());
    assert!(AccountId::parse(&A.to_uppercase()).is_err());
    assert!(HttpRemote::new("http://localhost", account, Arc::new(Tokens)).is_err());
    for origin in [
        "http://example.com",
        "https://user@example.com",
        "https://example.com/path",
    ] {
        assert!(HttpRemote::development(origin, account, Arc::new(Tokens)).is_err());
    }
}

#[tokio::test]
async fn get_refreshes_once_and_preserves_opaque_cursor() {
    use axum::{extract::Query, routing::get};
    use std::collections::HashMap;
    let cursor = "2026-10-01T00:00:00.000024+00:00|fragment";
    let router=Router::new().route("/api/v1/fragments",get(move |headers:HeaderMap, Query(args):Query<HashMap<String,String>>|async move {
        assert_eq!(args["limit"], "20");
        assert_eq!(args["cursor"],cursor);
        if headers["authorization"]=="Bearer old"{return (StatusCode::UNAUTHORIZED,Json(Value::Null));}
        assert_eq!(headers["authorization"],"Bearer new");
        (StatusCode::OK,Json(json!({"items":[{"content":"note","input_type":"text","id":"one","created_at":"2026-10-01T00:00:00.000024Z","tags":[],"title":"Title","enrichment_status":"pending"}],"next_cursor":null,"has_more":false})))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let remote =
        HttpRemote::development(&origin, AccountId::parse(A).unwrap(), Arc::new(Tokens)).unwrap();
    let page = remote.list(Some(cursor)).await.unwrap();
    assert_eq!(
        page.items[0].fragment.enrichment_status,
        Enrichment::Pending
    );
    assert_eq!(page.items[0].content, "note");
    server.abort();
}

#[tokio::test]
async fn library_preserves_cursor_on_failure_and_stops_on_expired_login() {
    use axum::{extract::Query, routing::get};
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let router=Router::new().route("/api/v1/threads",get(move |Query(params):Query<HashMap<String,String>>|{
        let n=count.fetch_add(1,Ordering::SeqCst);
        async move {
            let item=json!({"id":"one","title":format!("title-{n}"),"summary":"","created_at":"t","updated_at":"t","fragment_count":1});
            if (1..=3).contains(&n){assert_eq!(params["cursor"],"a+b|c");}
            match n {
                0|2=>(StatusCode::OK,Json(json!({"items":[item],"next_cursor":"a+b|c","has_more":true}))),
                1=>(StatusCode::SERVICE_UNAVAILABLE,Json(Value::Null)),
                3=>(StatusCode::OK,Json(json!({"items":[item],"has_more":false}))),
                _=>(StatusCode::UNAUTHORIZED,Json(Value::Null))
            }
        }
    })).route("/api/v1/spines/review",post(||async {StatusCode::CONFLICT}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let remote =
        HttpRemote::development(&origin, AccountId::parse(A).unwrap(), Arc::new(Tokens)).unwrap();
    let client = Client::open(":memory:").await.unwrap();
    let s = client.sign_in(Arc::new(remote)).await.unwrap();
    assert!(matches!(
        s.thread("../threads").await,
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        s.message_spine("one", " ").await,
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        s.review_spines().await,
        Err(Error::Library(UploadError::Conflict))
    ));
    let mut list = s.threads();
    list.refresh().await.unwrap();
    assert_eq!(
        list.load_more().await,
        Err(Error::Library(UploadError::Transient))
    );
    assert_eq!(list.load_more().await, Err(Error::InvalidPage));
    assert_eq!(list.items()[0].title, "title-0");
    list.load_more().await.unwrap();
    assert_eq!(list.items().len(), 1);
    assert_eq!(list.items()[0].title, "title-3");
    assert!(!list.has_more());
    for _ in 0..2 {
        assert_eq!(
            list.refresh().await,
            Err(Error::Library(UploadError::Unauthorized))
        );
    }
    assert!(s.watch_timeline().snapshot().needs_login);
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    server.abort();
}

#[tokio::test]
async fn patch_conflict_preserves_both_texts_without_a_second_fetch() {
    use axum::routing::{get, patch};
    let original = json!({"id":"a","content":"original","content_version":1,"title":"","tags":[],
        "created_at":"2026-12-18T10:00:00Z","input_type":"text","enrichment_status":"done"});
    let mut current = original.clone();
    current["content"] = json!("remote");
    current["content_version"] = json!(2);
    let router = Router::new()
        .route(
            "/api/v1/fragments",
            get(move || async move {
                Json(json!({"items":[original],"has_more":false,"next_cursor":null}))
            }),
        )
        .route(
            "/api/v1/fragments/a",
            patch(move |Json(body): Json<Value>| async move {
                assert_eq!(body, json!({"expected_version":1,"content":"local"}));
                (
                    StatusCode::CONFLICT,
                    Json(json!({"code":"content_version_conflict","current":current})),
                )
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let remote =
        HttpRemote::development(&origin, AccountId::parse(A).unwrap(), Arc::new(Tokens)).unwrap();
    let client = Client::open(":memory:").await.unwrap();
    let s = client.sign_in(Arc::new(remote)).await.unwrap();
    s.refresh().await.unwrap();
    let mut timeline = s.watch_timeline();
    let id = timeline.snapshot().entries[0].local_id;
    s.update_record_at(id, Some(1), "local").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !timeline.snapshot().has_mutation_errors() {
            timeline.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let snapshot = timeline.snapshot();
    let entry = &snapshot.entries[0];
    assert_eq!(entry.text, "local");
    let conflict = entry.conflict.as_ref().unwrap();
    assert_eq!(conflict.text, "remote");
    assert_eq!(conflict.content_version, 2);
    server.abort();
}
