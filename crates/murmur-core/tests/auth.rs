use axum::{
    Form, Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use murmur_core::{Client, Delivery, Error, auth::*};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[derive(Default, Clone)]
struct Vault(Arc<Mutex<Option<Zeroizing<Vec<u8>>>>>);
impl DeviceVault for Vault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, NativeError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn replace(&self, record: Option<&[u8]>) -> Result<(), NativeError> {
        *self.0.lock().unwrap() = record.map(|s| Zeroizing::new(s.to_vec()));
        Ok(())
    }
}

#[derive(Default)]
struct Issuer {
    params: Mutex<HashMap<String, String>>,
    generation: AtomicUsize,
    uploads: AtomicUsize,
    revoked: AtomicUsize,
    bearer: Mutex<String>,
}

type Fields = HashMap<String, String>;
fn router(origin: &str, issuer: Arc<Issuer>, key: RsaPrivateKey) -> Router {
    let discovery = json!({"issuer":origin, "authorization_endpoint":format!("{origin}/authorize"),
        "token_endpoint":format!("{origin}/token"), "jwks_uri":format!("{origin}/keys"),
        "revocation_endpoint":format!("{origin}/revoke"),"code_challenge_methods_supported":["S256"]});
    let keys = json!({"keys":[{"kty":"RSA","alg":"RS256","kid":"fixture",
        "n":URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(key.e().to_bytes_be())}]});
    let signing = EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes());
    let origin = origin.to_owned();
    let tokens = issuer.clone();
    let api = issuer.clone();
    Router::new()
    .route("/.well-known/openid-configuration",get(move || async move {Json(discovery)}))
    .route("/keys",get(move || async move {Json(keys)}))
    .route("/token",post(move |Form(form):Form<Fields>| {
        let issuer=tokens.clone();
        let origin=origin.clone();
        let signing=signing.clone();
        async move {
            let params=issuer.params.lock().unwrap();
            let n=issuer.generation.fetch_add(1,Ordering::SeqCst);
            assert_eq!(form["client_id"],"murmur-mobile");
            if form["grant_type"]=="authorization_code" {
                assert_eq!(form["redirect_uri"],"com.murmur.app:/oauth/callback");
                assert_eq!(params["code_challenge"],URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())));
            } else {
                assert_eq!(form["grant_type"],"refresh_token");
                assert_eq!(form["refresh_token"],format!("refresh-{n}"));
            }
            let mut header=Header::new(Algorithm::RS256);
            header.kid=Some("fixture".into());
            let sign=|aud:&str| encode(&header,&json!({"iss":origin,"sub":"0198a4c0-15e7-7000-8000-000000000001",
                "name":if aud=="murmur-mobile" {" 林小雨 "} else {"Not an ID token"},"aud":aud,"exp":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+900,
                "nonce":params["nonce"],"scope":"openid profile offline_access murmur:read murmur:write","generation":n}),&signing).unwrap();
            let access=sign("murmur-api");
            *issuer.bearer.lock().unwrap()=format!("Bearer {access}");
            let audience=if form.get("code").is_some_and(|c|c=="wrong") {"another-app"} else {"murmur-mobile"};
            Json(json!({"access_token":access,"id_token":sign(audience),"refresh_token":format!("refresh-{}",n+1),"token_type":"Bearer","expires_in":900}))
        }
    }))
    .route("/api/v1/fragments",post(move |headers:HeaderMap, Json(body):Json<Value>| {
        let api=api.clone();
        async move {
            assert!(headers["authorization"]==api.bearer.lock().unwrap().as_str());
            assert_eq!(body["content"],"guest text");
            if api.uploads.fetch_add(1,Ordering::SeqCst)==0 {return (StatusCode::UNAUTHORIZED,Json(Value::Null));}
            (StatusCode::CREATED,Json(json!({"id":"server","title":"title","tags":[],"enrichment_status":"done"})))
        }
    }).get(|| async {Json(json!({
        "items":[{"id":"server","content":"guest text","input_type":"text",
        "created_at":"2026-12-01T08:00:00Z","title":"title","tags":[],"enrichment_status":"done"}],
        "has_more":false,"next_cursor":null
    }))}))
    .route("/revoke",post(move |Form(form):Form<Fields>| {
        let issuer=issuer.clone();
        async move {
            assert_eq!(form["token"],"refresh-3");
            issuer.revoked.fetch_add(1,Ordering::SeqCst);
            StatusCode::OK
        }
    }))
}

#[tokio::test]
async fn sdk_login_upload_refresh_restart_revoke_and_reject_wrong_audience() {
    let key = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let issuer = Arc::new(Issuer::default());
    let app = router(&origin, issuer.clone(), key);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let vault = Vault::default();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let connect = || async {
        Auth::connect(
            Client::open(&path).await.unwrap(),
            Settings::development(&origin, &origin).unwrap(),
            Box::new(vault.clone()),
        )
        .await
        .unwrap()
    };
    let mut auth = connect().await;
    let guest = auth.restore().await.unwrap();
    let id = guest.capture_text("guest text".into()).await.unwrap();
    let abandoned = auth.begin_login().await.unwrap();
    auth.abandon_pending_login().unwrap();
    let cancelled = auth.begin_login().await.unwrap();
    assert!(!auth.cancel_login(&abandoned).unwrap());
    assert!(auth.cancel_login(&cancelled).unwrap());
    let start = auth.begin_login().await.unwrap();
    assert!(!auth.cancel_login(&cancelled).unwrap());
    let params: Fields = start.query_pairs().into_owned().collect();
    assert_eq!(params["audience"], "murmur-api");
    assert_eq!(params["code_challenge_method"], "S256");
    let callback = format!(
        "com.murmur.app:/oauth/callback?code=ok&state={}",
        params["state"]
    );
    *issuer.params.lock().unwrap() = params;
    assert!(
        auth.complete_login(&callback.replace("oauth", "other"))
            .await
            .is_err()
    );
    assert!(
        auth.complete_login("com.murmur.app:/oauth/callback?code=ok&state=bad")
            .await
            .is_err()
    );
    assert_eq!(issuer.generation.load(Ordering::SeqCst), 0);
    // The OS may restart the application while the browser is open.
    drop(auth);
    let mut auth = connect().await;
    let a = auth.complete_login(&callback).await.unwrap();
    assert!(auth.abandon_pending_login().is_err());
    assert_eq!(a.display_name(), Some("林小雨"));
    assert!(auth.complete_login(&callback).await.is_err());
    assert_eq!(
        guest.capture_text("late".into()).await,
        Err(Error::SessionChanged)
    );
    let mut stream = a.watch_timeline();
    tokio::time::timeout(Duration::from_secs(5), async {
        while stream.snapshot().entries[0].created_ms != 1796112000000 {
            stream.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(issuer.uploads.load(Ordering::SeqCst), 2);
    let stored = vault.read().unwrap().unwrap();
    let data = std::str::from_utf8(&stored).unwrap();
    assert!(data.contains("refresh-2"));
    let saved: Value = serde_json::from_str(data).unwrap();
    assert!(saved["value"]["value"]["access"] == "");
    assert!(saved["value"]["value"]["id"].is_null());
    assert!(a.account_id().is_some());
    assert!(guest.account_id().is_none());
    drop(auth);
    let mut auth = connect().await;
    let restored = auth.restore().await.unwrap();
    assert_eq!(issuer.generation.load(Ordering::SeqCst), 3);
    assert_eq!(restored.display_name(), Some("林小雨"));
    let view = restored.watch_timeline().snapshot();
    assert_eq!(view.entries[0].local_id, id);
    assert!(matches!(view.entries[0].delivery, Delivery::Synced(_)));
    let (guest, outcome) = auth.logout().await.unwrap();
    assert_eq!(guest.display_name(), None);
    assert!(outcome.refresh_revoked);
    assert_eq!(issuer.revoked.load(Ordering::SeqCst), 1);
    assert!(vault.read().unwrap().is_none());
    assert!(guest.watch_timeline().snapshot().entries.is_empty());
    assert!(restored.watch_timeline().snapshot().closed);
    let params: Fields = auth
        .begin_login()
        .await
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    let wrong = format!(
        "com.murmur.app:/oauth/callback?code=wrong&state={}",
        params["state"]
    );
    *issuer.params.lock().unwrap() = params;
    assert!(auth.complete_login(&wrong).await.is_err());
    assert!(guest.watch_timeline().snapshot().entries.is_empty());
    server.abort();
}

#[test]
fn production_rejects_custom_callback() {
    assert!(
        Settings::production(
            "https://issuer.example",
            "https://api.example",
            "com.murmur.app:/oauth/callback"
        )
        .is_err()
    );
}
