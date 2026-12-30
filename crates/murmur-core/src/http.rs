use super::*;
use galac_voice::transport;
use reqwest::{Url, redirect::Policy};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static VOICE_BACKFLOW_ENABLED: AtomicBool = AtomicBool::new(true);

/// Controls whether voice recognition requests opt into server-side audio/transcript backflow.
/// Anonymous client telemetry is unaffected.
pub fn set_voice_backflow_enabled(enabled: bool) {
    VOICE_BACKFLOW_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn voice_backflow_enabled() -> bool {
    VOICE_BACKFLOW_ENABLED.load(Ordering::Relaxed)
}

fn backflow_header_value() -> &'static str {
    if voice_backflow_enabled() { "1" } else { "0" }
}

fn client_platform_header_value() -> &'static str {
    if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "unknown"
    }
}

/// Host integration point. Return a token only for the requested verified account.
/// Fail closed if the session has changed, including during a refresh.
#[async_trait::async_trait]
pub trait Credentials: Send + Sync + 'static {
    async fn token(&self, account: AccountId, refresh: bool) -> Result<String, UploadError>;
}

pub struct HttpRemote {
    client: reqwest::Client,
    endpoint: Url,
    account: AccountId,
    credentials: Arc<dyn Credentials>,
}

impl HttpRemote {
    pub fn new(
        origin: &str,
        account: AccountId,
        credentials: Arc<dyn Credentials>,
    ) -> Result<Self, Error> {
        Self::build(origin, account, credentials, false)
    }

    pub fn development(
        origin: &str,
        account: AccountId,
        credentials: Arc<dyn Credentials>,
    ) -> Result<Self, Error> {
        Self::build(origin, account, credentials, true)
    }

    pub(crate) fn endpoint(origin: &str, development: bool) -> Result<Url, Error> {
        let mut endpoint = Url::parse(origin).map_err(|_| Error::Configuration)?;
        let local = development
            && endpoint.scheme() == "http"
            && matches!(
                endpoint.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            );
        if (!local && endpoint.scheme() != "https")
            || !endpoint.has_host()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(Error::Configuration);
        }
        endpoint.set_path("/api/v1/fragments");
        Ok(endpoint)
    }

    fn build(
        origin: &str,
        account: AccountId,
        credentials: Arc<dyn Credentials>,
        development: bool,
    ) -> Result<Self, Error> {
        let endpoint = Self::endpoint(origin, development)?;
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| Error::Configuration)?;
        Ok(Self {
            client,
            endpoint,
            account,
            credentials,
        })
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        status: u16,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<T, UploadError> {
        for refresh in [false, true] {
            let token = self.credentials.token(self.account, refresh).await?;
            let request = request()
                .bearer_auth(token)
                .build()
                .map_err(|_| UploadError::Rejected)?;
            let conditional = matches!(
                *request.method(),
                reqwest::Method::PATCH | reqwest::Method::DELETE
            ) && request.url().path().starts_with("/api/v1/fragments/");
            let response = self
                .client
                .execute(request)
                .await
                .map_err(|_| UploadError::Transient)?;
            return match response.status().as_u16() {
                204 if status == 204 => serde_json::from_value(serde_json::Value::Null)
                    .map_err(|_| UploadError::Transient),
                code if code == status => response.json().await.map_err(|_| UploadError::Transient),
                401 => continue,
                404 => Err(UploadError::NotFound),
                // For a conditional write the returned current row is the
                // authoritative snapshot. Core compares it to the sent text.
                409 if conditional => {
                    let mut body: serde_json::Value =
                        response.json().await.map_err(|_| UploadError::Conflict)?;
                    if body["code"] != "content_version_conflict" {
                        return Err(UploadError::Conflict);
                    }
                    serde_json::from_value(body["current"].take())
                        .map_err(|_| UploadError::Conflict)
                }
                409 => Err(UploadError::Conflict),
                408 | 429 | 500..=599 => Err(UploadError::Transient),
                _ => Err(UploadError::Rejected),
            };
        }
        Err(UploadError::Unauthorized)
    }
}

#[async_trait::async_trait]
impl Remote for HttpRemote {
    fn account(&self) -> AccountId {
        self.account
    }

    async fn library(&self, request: &library::Request) -> Result<serde_json::Value, UploadError> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| UploadError::Rejected)?
            .pop()
            .extend(&request.path);
        let expected = if request.method == reqwest::Method::DELETE {
            204
        } else {
            200
        };
        self.send(expected, || {
            let builder = self
                .client
                .request(request.method.clone(), url.clone())
                .query(&request.query);
            match &request.body {
                Some(body) => builder.json(body),
                None => builder,
            }
        })
        .await
    }

    async fn stream_voice(&self, input: voice::StreamInput) -> Option<String> {
        stream(self, input).await
    }

    async fn save_transcript(&self, key: Uuid, text: &str) -> Result<PageItem, UploadError> {
        self.send(201, || {
            self.client
                .post(self.endpoint.clone())
                .header("Idempotency-Key", key.to_string())
                .json(&serde_json::json!({"content":text,"input_type":"voice"}))
        })
        .await
    }

    async fn upload_voice(&self, key: Uuid, wav: &[u8]) -> Result<PageItem, UploadError> {
        let mut url = self.endpoint.clone();
        // Keep full-clip encoding off the runtime. An old server rejects the
        // dedicated route before attempting recognition.
        let source = zeroize::Zeroizing::new(wav.to_vec());
        let encoded = tokio::task::spawn_blocking(move || transport::compress_wav(&source))
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(packets) = encoded.filter(|v| v.len() < wav.len()) {
            url.set_path("/api/v1/fragments/voice/opus");
            let result = self
                .send(201, || {
                    self.client
                        .post(url.clone())
                        .header("Idempotency-Key", key.to_string())
                        .header("Content-Type", "application/octet-stream")
                        .header("X-Murmur-Backflow", backflow_header_value())
                        .header("X-Murmur-Platform", client_platform_header_value())
                        .body(packets.to_vec())
                })
                .await;
            if !matches!(result, Err(UploadError::NotFound)) {
                return result;
            }
        }
        url.set_path("/api/v1/fragments/voice");
        self.send(201, || {
            let part = reqwest::multipart::Part::bytes(wav.to_vec())
                .file_name("recording.wav")
                .mime_str("audio/wav")
                .expect("static MIME type");
            self.client
                .post(url.clone())
                .header("Idempotency-Key", key.to_string())
                .header("X-Murmur-Backflow", backflow_header_value())
                .header("X-Murmur-Platform", client_platform_header_value())
                .multipart(reqwest::multipart::Form::new().part("file", part))
        })
        .await
    }

    async fn list(&self, cursor: Option<&str>) -> Result<Page, UploadError> {
        let mut url = self.endpoint.clone();
        url.query_pairs_mut().append_pair("limit", "20");
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        self.send(200, || self.client.get(url.clone())).await
    }

    async fn create(&self, key: Uuid, text: &str) -> Result<Fragment, UploadError> {
        self.send(201, || {
            self.client
                .post(self.endpoint.clone())
                .header("Idempotency-Key", key.to_string())
                .json(&serde_json::json!({"content": text, "input_type": "text"}))
        })
        .await
    }

    async fn upload_image(
        &self,
        bytes: Vec<u8>,
        filename: &str,
        mime_type: &str,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<UploadedMedia, UploadError> {
        let mut url = self.endpoint.clone();
        url.set_path("/api/v1/media/images");
        let name = filename.to_owned();
        let mime = mime_type.to_owned();
        self.send(201, || {
            let part = reqwest::multipart::Part::bytes(bytes.clone())
                .file_name(name.clone())
                .mime_str(&mime)
                .unwrap_or_else(|_| {
                    reqwest::multipart::Part::bytes(bytes.clone()).file_name(name.clone())
                });
            let mut form = reqwest::multipart::Form::new().part("file", part);
            if let Some(w) = width {
                form = form.text("width", w.to_string());
            }
            if let Some(h) = height {
                form = form.text("height", h.to_string());
            }
            self.client.post(url.clone()).multipart(form)
        })
        .await
    }

    async fn create_with_attachments(
        &self,
        key: Uuid,
        text: &str,
        input_type: &str,
        voice_session_ids: &[String],
        media_ids: &[String],
    ) -> Result<Fragment, UploadError> {
        let mut body = serde_json::json!({"content": text, "input_type": input_type});
        if !voice_session_ids.is_empty() {
            body["voice_session_ids"] = serde_json::json!(voice_session_ids);
        }
        if !media_ids.is_empty() {
            body["media_ids"] = serde_json::json!(media_ids);
        }
        self.send(201, || {
            self.client
                .post(self.endpoint.clone())
                .header("Idempotency-Key", key.to_string())
                .json(&body)
        })
        .await
    }

    async fn create_with_voice(
        &self,
        key: Uuid,
        text: &str,
        input_type: &str,
        voice_session_ids: &[String],
    ) -> Result<Fragment, UploadError> {
        self.create_with_attachments(key, text, input_type, voice_session_ids, &[])
            .await
    }
}

async fn stream(remote: &HttpRemote, mut input: voice::StreamInput) -> Option<String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        connect_async_with_config,
        tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
    };
    let mut url = remote.endpoint.clone();
    url.set_path("/api/v1/fragments/voice/stream");
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .ok()?;
    let mut request = url.as_str().into_client_request().ok()?;
    let token = remote.credentials.token(remote.account, false).await.ok()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().ok()?);
    request
        .headers_mut()
        .insert("x-murmur-audio", transport::CODEC.parse().ok()?);
    request
        .headers_mut()
        .insert("x-murmur-backflow", backflow_header_value().parse().ok()?);
    request.headers_mut().insert(
        "x-murmur-platform",
        client_platform_header_value().parse().ok()?,
    );
    let config = WebSocketConfig::default()
        .max_message_size(Some(64 * 1024))
        .max_frame_size(Some(64 * 1024));
    let (mut ws, response) = tokio::time::timeout(
        Duration::from_secs(6),
        connect_async_with_config(request, Some(config), true),
    )
    .await
    .ok()?
    .ok()?;
    let mut encoder = match response.headers().get("x-murmur-audio") {
        Some(codec) if codec == transport::CODEC => Some(transport::Encoder::new().ok()?),
        None => None,
        _ => return None,
    };
    let mut finished = false;
    loop {
        tokio::select! {
            frame = input.frames.recv(), if !finished => {
                let packets = match frame {
                    Some(data) => match &mut encoder {
                        Some(codec) => codec.push(&data).ok()?,
                        None => vec![data.to_vec()],
                    },
                    None => {
                        finished = true;
                        match encoder.take() {
                            Some(codec) => codec.finish().ok()?,
                            None => Vec::new(),
                        }
                    }
                };
                for packet in packets {
                    ws.send(Message::Binary(packet.into())).await.ok()?;
                }
                if finished { ws.send(Message::Text("finish".into())).await.ok()?; }
            }
            msg = ws.next() => match msg?.ok()? {
                Message::Text(data) => {
                    let event: serde_json::Value = serde_json::from_str(&data).ok()?;
                    if let (Some(committed), Some(draft)) = (
                        event.get("committed").and_then(|v| v.as_str()),
                        event.get("draft").and_then(|v| v.as_str()),
                    ) {
                        input.preview.send_replace(voice::Preview::Live {
                            committed: committed.to_owned(),
                            draft: draft.to_owned(),
                        });
                    } else if let Some(text) = event.get("preview").and_then(|v| v.as_str()) {
                        input
                            .preview
                            .send_replace(voice::Preview::Text(text.to_owned()));
                    } else if finished {
                        let final_text = event.get("final")?.as_str()?.to_owned();
                        if let Some(sid) = event
                            .get("voice_session_id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            && let Ok(mut slot) = input.session_id.lock()
                        {
                            *slot = Some(sid.to_owned());
                        }
                        input
                            .preview
                            .send_replace(voice::Preview::Final(final_text.clone()));
                        return Some(final_text);
                    } else {
                        return None;
                    }
                }
                Message::Ping(_) | Message::Pong(_) => (),
                _ => return None,
            }
        }
    }
}
