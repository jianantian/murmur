use super::*;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use std::time::Instant;

struct Keys {
    loaded: Instant,
    keys: HashMap<String, DecodingKey>,
}
pub struct Verifier {
    pub(super) issuer: String,
    audience: String,
    debug: bool,
    client: reqwest::Client,
    limit: usize,
    ttl: Duration,
    cache: tokio::sync::Mutex<Option<Keys>>,
}
fn unauthorized() -> Error {
    Error(401, json!({"detail":{"code":"invalid_token"}}))
}
fn forbidden() -> Error {
    Error(403, json!({"detail":{"code":"insufficient_scope"}}))
}
fn endpoint(url: &str, debug: bool) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && (u.scheme() == "https"
                || debug
                    && u.scheme() == "http"
                    && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    })
}
impl Verifier {
    pub fn new() -> Self {
        let issuer = env("EMBLEM_ISSUER", "http://127.0.0.1:4444");
        let debug = match env("DEBUG", "true").to_lowercase().as_str() {
            "true" | "1" | "on" | "yes" => true,
            "false" | "0" | "no" | "off" => false,
            _ => panic!("Invalid DEBUG"),
        };
        let audience = env("EMBLEM_AUDIENCE", "murmur-api");
        assert!(
            endpoint(&issuer, debug)
                && !issuer.ends_with('/')
                && !audience.is_empty()
                && !audience.contains(char::is_whitespace),
            "Invalid Emblem issuer or audience"
        );
        let seconds = |key, d| {
            let n = env(key, d).parse::<f64>().unwrap();
            assert!(n > 0.);
            Duration::from_secs_f64(n)
        };
        let limit = number("EMBLEM_MAX_DOCUMENT_BYTES", 1 << 20);
        assert!(limit >= 1024);
        Self {
            issuer,
            audience,
            debug,
            limit,
            ttl: seconds("EMBLEM_JWKS_TTL_SECONDS", "300"),
            cache: Default::default(),
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(seconds("EMBLEM_HTTP_TIMEOUT_SECONDS", "3"))
                .build()
                .unwrap(),
        }
    }
    async fn fetch(&self, url: &str) -> Option<V> {
        if !endpoint(url, self.debug) {
            return None;
        }
        let mut r = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .ok()?;
        if r.status() != 200 || r.content_length().is_some_and(|n| n > self.limit as u64) {
            return None;
        }
        let mut data = vec![];
        while let Some(chunk) = r.chunk().await.ok()? {
            if data.len() + chunk.len() > self.limit {
                return None;
            }
            data.extend_from_slice(&chunk)
        }
        serde_json::from_slice(&data).ok()
    }
    async fn load(&self) -> Option<Keys> {
        let discovery = self
            .fetch(&format!("{}/.well-known/openid-configuration", self.issuer))
            .await?;
        if discovery["issuer"] != self.issuer {
            return None;
        }
        let doc = self.fetch(discovery["jwks_uri"].as_str()?).await?;
        let mut keys = HashMap::new();
        for k in doc["keys"].as_array()? {
            let kid = k["kid"].as_str()?;
            if kid.is_empty()
                || k["kty"] != "RSA"
                || (!k["alg"].is_null() && k["alg"] != "RS256")
                || (!k["use"].is_null() && k["use"] != "sig")
            {
                return None;
            }
            let key = DecodingKey::from_rsa_components(k["n"].as_str()?, k["e"].as_str()?).ok()?;
            if keys.insert(kid.to_owned(), key).is_some() {
                return None;
            }
        }
        (!keys.is_empty()).then(|| Keys {
            loaded: Instant::now(),
            keys,
        })
    }
    pub(super) async fn check_discovery(&self) -> bool {
        self.load().await.is_some()
    }
    async fn key(&self, kid: &str) -> Option<DecodingKey> {
        let mut cache = self.cache.lock().await;
        if cache
            .as_ref()
            .is_none_or(|c| c.loaded.elapsed() >= self.ttl)
        {
            *cache = Some(self.load().await?)
        }
        if let Some(key) = cache.as_ref()?.keys.get(kid) {
            return Some(key.clone());
        }
        *cache = Some(self.load().await?);
        cache.as_ref()?.keys.get(kid).cloned()
    }
    async fn verify(&self, token: &str, scope: &str) -> Result<Account> {
        if token.len() > 16384 {
            return Err(unauthorized());
        }
        let h = decode_header(token).map_err(|_| unauthorized())?;
        let kid = h
            .kid
            .filter(|s| !s.is_empty() && h.alg == Algorithm::RS256)
            .ok_or_else(unauthorized)?;
        let key = self.key(&kid).await.ok_or_else(unauthorized)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.leeway = 30;
        validation.validate_nbf = true;
        // Check exact singleton audience after signature verification to distinguish 403.
        validation.validate_aud = false;
        let c = decode::<V>(token, &key, &validation)
            .map_err(|_| unauthorized())?
            .claims;
        if c["iss"] != self.issuer
            || c["iat"]
                .as_i64()
                .is_none_or(|t| t > Utc::now().timestamp() + 30)
            || c["exp"].as_i64().is_none()
            || c.get("nbf").is_some_and(|t| !t.is_i64())
            || ["aud", "sub", "actor_type", "scp"]
                .iter()
                .any(|k| c[*k].is_null())
        {
            return Err(unauthorized());
        }
        if c["actor_type"] != "user"
            || !(c["aud"] == self.audience || c["aud"] == json!([self.audience]))
        {
            return Err(forbidden());
        }
        let scopes = c["scp"]
            .as_array()
            .filter(|s| s.iter().all(V::is_string))
            .ok_or_else(unauthorized)?;
        if !scopes.iter().any(|v| v == scope) {
            return Err(forbidden());
        }
        Ok(Account(
            c["sub"]
                .as_str()
                .filter(|s| canonical(s, 7))
                .ok_or_else(unauthorized)?
                .to_owned(),
        ))
    }

    /// Best-effort extraction of the authenticated account ID when an optional
    /// Bearer token is supplied (used by client telemetry ingestion).
    pub(super) async fn optional_account(&self, headers: &HeaderMap) -> Option<String> {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))?
            .1;
        self.verify(token, "murmur:write").await.ok().map(|a| a.0)
    }
}
pub async fn require(
    State(app): State<App>,
    mut req: Request,
    next: middleware::Next,
) -> Result<Response> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .ok_or_else(unauthorized)?
        .1;
    let account = app
        .auth
        .verify(
            token,
            if matches!(*req.method(), Method::GET | Method::HEAD)
                && !req.uri().path().ends_with(voice_stream::PATH)
            {
                "murmur:read"
            } else {
                "murmur:write"
            },
        )
        .await?;
    req.extensions_mut().insert(account);
    Ok(next.run(req).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_endpoint_policy() {
        for url in [
            "http://issuer.invalid",
            "file:///keys",
            "https://user:pass@issuer.invalid",
            "https://issuer.invalid/jwks#bad",
            "https://issuer.invalid/jwks?x=1",
        ] {
            assert!(!endpoint(url, true));
        }
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            let url = format!("http://{host}:4444");
            assert!(!endpoint(&url, false));
            assert!(endpoint(&url, true));
        }
        assert!(endpoint("https://issuer.invalid/keys", false));
    }
    #[tokio::test]
    async fn discovery_rejects_redirects_and_oversize_documents() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/valid", get(|| async { Json(json!({})) }))
            .route("/oversize", get(|| async { " ".repeat(2048) + "{}" }))
            .route(
                "/redirect",
                get(|| async { axum::response::Redirect::temporary("/valid") }),
            );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut v = Verifier::new();
        v.limit = 1024;
        assert!(v.fetch(&format!("{origin}/valid")).await.is_some());
        for path in ["redirect", "oversize"] {
            assert!(v.fetch(&format!("{origin}/{path}")).await.is_none());
        }
    }
}
