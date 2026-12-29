//! Interactive staging smoke test. No access tokens, codes or account data in logs.
use super::{ONLINE_API, ONLINE_ISSUER, ONLINE_PRIMARY_CALLBACK};
use crate::{
    Client,
    auth::{Auth, DeviceVault, NativeError, Settings},
};
use axum::{
    Form, Router,
    http::{HeaderMap, StatusCode},
    response::{Html, Redirect},
    routing::{get, post},
};
use serde::Deserialize;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Default)]
struct MemoryVault(Mutex<Option<Zeroizing<Vec<u8>>>>);
impl DeviceVault for MemoryVault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, NativeError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn replace(&self, record: Option<&[u8]>) -> Result<(), NativeError> {
        *self.0.lock().unwrap() = record.map(|s| Zeroizing::new(s.to_vec()));
        Ok(())
    }
}
#[derive(Deserialize)]
struct Callback {
    callback: String,
}

#[tokio::test]
#[ignore = "interactive Emblem staging login with a real user"]
async fn sign_in_and_read_timeline() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings::production(ONLINE_ISSUER, ONLINE_API, ONLINE_PRIMARY_CALLBACK)?;
    let client = Client::open(":memory:").await?;
    let mut auth = Auth::connect(client, settings, Box::<MemoryVault>::default()).await?;
    let login = auth.begin_login().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let origin = format!("http://{host}");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(tx)));
    println!("Open {origin}/ in your local browser.");
    let router = Router::new()
        .route("/", get(start_page))
        .route(
            "/start",
            get(move || async move { Redirect::temporary(login.as_str()) }),
        )
        .route(
            "/finish",
            post(
                move |headers: HeaderMap, Form(form): Form<Callback>| async move {
                    let url = Zeroizing::new(form.callback);
                    if headers.get("origin").and_then(|h| h.to_str().ok()) != Some(&origin)
                        || headers.get("host").and_then(|h| h.to_str().ok()) != Some(&host)
                        || url.split_once('?').map(|v| v.0) != Some(ONLINE_PRIMARY_CALLBACK)
                    {
                        return StatusCode::BAD_REQUEST;
                    }
                    if let Some(tx) = sender.lock().unwrap().take() {
                        let _ = tx.send(url);
                    }
                    StatusCode::ACCEPTED
                },
            ),
        );
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let callback = tokio::time::timeout(Duration::from_secs(480), rx).await??;
    let session = auth.complete_login(&callback).await?;
    drop(callback);
    task.abort();
    assert!(session.account_id().is_some());
    println!("Emblem PKCE and verified identity OK");
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        read_timeline(&session).await?;
        let before = auth.sdk.session_snapshot()?;
        let after = auth
            .sdk
            .refresh_generation(before.session_revision, before.generation)
            .await?;
        if before.account_id != after.account_id
            || before.session_revision != after.session_revision
            || after.generation != before.generation + 1
        {
            return Err("unexpected account or generation after refresh".into());
        }
        println!("Token rotated for the same account and session");
        read_timeline(&session).await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await;
    let (guest, outcome) = auth.logout().await?;
    assert!(guest.account_id().is_none() && outcome.local_session_cleared);
    assert!(auth.restore().await?.account_id().is_none());
    assert!(
        outcome.refresh_revoked && !outcome.remote_logout_failed,
        "temporary grant revocation failed"
    );
    result??;
    println!("Murmur API timeline read and temporary session revocation OK");
    Ok(())
}

async fn read_timeline(session: &crate::Session) -> Result<(), crate::Error> {
    loop {
        match session.refresh().await {
            Err(crate::Error::Busy) => tokio::time::sleep(Duration::from_millis(50)).await,
            other => return other.map(|_| ()),
        }
    }
}

async fn start_page() -> impl axum::response::IntoResponse {
    (
        [
            ("cache-control", "no-store"),
            (
                "content-security-policy",
                "default-src 'none'; form-action 'self'; frame-ancestors 'none'",
            ),
            ("referrer-policy", "same-origin"),
        ],
        Html(
            r#"<!doctype html><meta charset="utf-8"><title>Murmur PKCE</title>
<h1>Murmur · Emblem</h1><a href="/start" target="_blank" rel="noopener noreferrer">登录 Emblem</a>
<p>在新标签页完成登录后，将 Murmur 的 HTTPS 回调地址粘贴到下方。仅在本机验证，请勿分享。</p>
<form method="post" action="/finish" autocomplete="off"><label>HTTPS 回调地址<input type="password" name="callback" autocomplete="off" required></label><button>验证授权</button></form>"#,
        ),
    )
}
