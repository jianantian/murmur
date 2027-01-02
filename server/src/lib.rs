use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use chrono::{SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::{collections::HashMap, sync::Arc, time::Duration};
use uuid::Uuid;
mod afterthoughts;
mod auth;
mod db;
mod fragments;
mod library;
mod memory;
mod model;
mod spines;
use db::*;
use model::*;

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}
fn number(key: &str, default: usize) -> usize {
    env(key, &default.to_string())
        .parse()
        .unwrap_or_else(|_| panic!("invalid {key}"))
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false)
}
fn id() -> String {
    Uuid::new_v4().to_string()
}
fn hash(x: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(x))
}
fn canonical(s: &str, version: usize) -> bool {
    Uuid::parse_str(s).is_ok_and(|u| {
        u.get_version_num() == version
            && u.get_variant() == uuid::Variant::RFC4122
            && u.to_string() == s
    })
}
#[derive(Debug)]
struct Error(u16, V);
type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<V>>;
fn detail(code: u16, msg: &str) -> Error {
    Error(code, json!({"detail":msg}))
}
fn invalid() -> Error {
    Error(
        422,
        json!({"detail":[{"loc":["body"],"msg":"Invalid input","type":"value_error"}]}),
    )
}
fn ai(msg: &str) -> Error {
    Error(502, json!({"error":msg,"code":"AI_PROCESSING_ERROR"}))
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "postgres_error");
        Error(
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"}),
        )
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut r = (StatusCode::from_u16(self.0).unwrap(), Json(self.1)).into_response();
        if self.0 == 401 {
            r.headers_mut()
                .insert(header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
        }
        r
    }
}
mod asr_log;
mod logging;
mod media;
mod orchest_metrics;
mod storage;
mod telemetry;
mod validation;
mod voice_stream;

pub fn init_logging() {
    logging::init();
}
use validation::*;
#[derive(Clone)]
struct App(Arc<Inner>);
struct Inner {
    db: sqlx::PgPool,
    auth: auth::Verifier,
    model: Model,
    storage: Option<storage::MediaStorage>,
    image_cache: media::ImageBase64Cache,
    asr_cache: asr_log::PersonalizationCache,
    telemetry_limiter: telemetry::RateLimiter,
    zone: chrono_tz::Tz,
    voice_max: usize,
}
impl std::ops::Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
#[derive(Clone)]
struct Account(String);
type User = Extension<Account>;
type Params = Query<HashMap<String, String>>;

fn routes(app: App) -> Router {
    use tower_http::cors::CorsLayer;
    let origins = env("CORS_ALLOWED_ORIGINS", "")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().expect("CORS origin"))
        .collect::<Vec<axum::http::HeaderValue>>();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::HeaderName::from_static("idempotency-key"),
        ]);
    let api = Router::new()
        .route(voice_stream::PATH, get(voice_stream::open))
        .merge(media::routes())
        .merge(fragments::routes())
        .merge(afterthoughts::routes())
        .merge(library::routes())
        .merge(spines::routes())
        .route_layer(middleware::from_fn_with_state(app.clone(), auth::require));
    let public_api = telemetry::routes();
    Router::new()
        .nest("/api/v1", api.merge(public_api))
        .route(
            "/",
            get(|| async { Json(json!({"message":"Murmur API","version":"0.1.0"})) }),
        )
        .route("/health", get(|| async { Json(json!({"status":"ok"})) }))
        .route(
            "/openapi.json",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    include_str!("openapi.json"),
                )
            }),
        )
        .route(
            "/docs",
            get(|| async { Html(include_str!("swagger.html")) }),
        )
        .route(
            "/docs/oauth2-redirect",
            get(|| async { Html(include_str!("redirect.html")) }),
        )
        .route("/redoc", get(|| async { Html(include_str!("redoc.html")) }))
        .fallback(|| async { detail(404, "Not Found") })
        .layer(DefaultBodyLimit::disable())
        .layer(cors)
        .layer(middleware::from_fn(
            |req: Request, next: middleware::Next| async move {
                use tracing::Instrument;
                let start = std::time::Instant::now();
                let path = req.uri().path().to_owned();
                let method = req.method().as_str().to_owned();
                let request_id = req
                    .headers()
                    .get("x-request-id")
                    .and_then(|v| v.to_str().ok())
                    .filter(|s| !s.is_empty() && s.len() <= 64)
                    .map(str::to_owned)
                    .unwrap_or_else(id);
                let span = tracing::info_span!(
                    "http",
                    request_id = %request_id,
                    method = %method,
                    path = %path,
                );
                let mut response = next.run(req).instrument(span.clone()).await;
                if let Ok(val) = axum::http::HeaderValue::from_str(&request_id) {
                    response.headers_mut().insert("x-request-id", val);
                }
                let status = response.status().as_u16();
                let latency_ms = start.elapsed().as_millis() as u64;
                span.in_scope(|| {
                    if status >= 500 {
                        tracing::error!(status, latency_ms, "http_request");
                    } else if status >= 400 {
                        tracing::warn!(status, latency_ms, "http_request");
                    } else if path != "/health" {
                        tracing::info!(status, latency_ms, "http_request");
                    }
                });
                response
            },
        ))
        .with_state(app)
}
pub async fn check_emblem() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let verifier = auth::Verifier::new();
    if !verifier.check_discovery().await {
        return Err("Emblem discovery or RS256 JWKS validation failed".into());
    }
    println!(
        "Emblem discovery and RS256 JWKS verified for {}",
        verifier.issuer
    );
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = terminate.recv() => (),
            _ = tokio::signal::ctrl_c() => (),
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

pub async fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let app = App(Arc::new(Inner {
        auth: auth::Verifier::new(),
        zone: env("TIMEZONE", "Asia/Shanghai").parse()?,
        db: db::open(
            &std::env::var("DATABASE_URL").map_err(|_| "Set DATABASE_URL to a PostgreSQL URL")?,
        )
        .await?,
        model: Model::new(),
        storage: storage::MediaStorage::from_env()?,
        image_cache: media::ImageBase64Cache::default(),
        asr_cache: asr_log::PersonalizationCache::default(),
        telemetry_limiter: telemetry::RateLimiter::default(),
        voice_max: number("MAX_VOICE_UPLOAD_BYTES", 25 << 20).min(7 << 20),
    }));
    let listener = tokio::net::TcpListener::bind((
        env("HOST", "127.0.0.1"),
        u16::try_from(number("PORT", 9000))?,
    ))
    .await?;
    let addr = listener.local_addr()?;
    tracing::info!(%addr, storage_enabled = app.storage.is_some(), "murmur_server_listening");
    if let Some(storage) = app.storage.clone() {
        tokio::spawn(media::cleanup_loop(app.db.clone(), storage));
    }
    tokio::spawn(afterthoughts::expire(app.db.clone()));
    tokio::spawn(fragments::worker(app.clone()));
    // Unified Agentic Memory & Reflection worker: event-driven debounce, no rigid cron.
    tokio::spawn(memory::worker(app.clone()));
    let metrics_publisher = app.model.metrics().start_publisher();
    axum::serve(listener, routes(app))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    if let Some(publisher) = metrics_publisher
        && let Err(err) = publisher.close()
    {
        tracing::warn!(
            target: "murmur_server::orchest_metrics",
            error_kind = ?err.kind(),
            "orchest_metrics_publisher_close_failed"
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests;
