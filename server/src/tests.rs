use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use reqwest::{Client, RequestBuilder, multipart};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use std::sync::{
    LazyLock,
    atomic::{AtomicUsize, Ordering},
};
mod revisions;

const A: &str = "0198a4c0-15e7-7000-8000-000000000001";
const B: &str = "0198a4c0-15e7-7000-8000-000000000002";
static KEY: LazyLock<RsaPrivateKey> =
    LazyLock::new(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap());

struct Server {
    _schema: TestSchema,
    url: String,
    app: App,
    client: Client,
    token: String,
    other: String,
    loads: Arc<AtomicUsize>,
}
fn token(issuer: &str, sub: &str, overrides: V, kid: &str) -> String {
    let t = Utc::now().timestamp();
    let mut claims = json!({"iss":issuer,"aud":["murmur-api"],"sub":sub,"iat":t,"exp":t+3600,"actor_type":"user","scp":["murmur:read","murmur:write"]});
    claims
        .as_object_mut()
        .unwrap()
        .extend(overrides.as_object().unwrap().clone());
    let mut h = Header::new(Algorithm::RS256);
    h.kid = Some(kid.into());
    encode(
        &h,
        &claims,
        &EncodingKey::from_rsa_der(KEY.to_pkcs1_der().unwrap().as_bytes()),
    )
    .unwrap()
}
async fn serve(router: Router, listener: tokio::net::TcpListener) -> String {
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}
async fn socket() -> tokio::net::TcpListener {
    tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap()
}
async fn server(mock: impl Fn(&str, &str) -> Result<V> + Send + Sync + 'static) -> Server {
    let mut model = Model::new();
    model.mock = Some(Box::new(mock));
    server_with_model(model, 65536).await
}

async fn server_with_model(model: Model, voice_max: usize) -> Server {
    server_with_storage(model, voice_max, None).await
}

async fn server_with_storage(
    model: Model,
    voice_max: usize,
    storage: Option<storage::MediaStorage>,
) -> Server {
    let s = idle_server(model, voice_max, storage).await;
    tokio::spawn(fragments::worker(s.app.clone()));
    s
}

async fn idle_server(
    model: Model,
    voice_max: usize,
    storage: Option<storage::MediaStorage>,
) -> Server {
    let socket1 = socket().await;
    let issuer = format!("http://{}", socket1.local_addr().unwrap());
    let discovery = json!({"issuer":issuer,"jwks_uri":format!("{issuer}/jwks")});
    let jwks = json!({"keys":[{"kid":"one","kty":"RSA","use":"sig","alg":"RS256","e":URL_SAFE_NO_PAD.encode(KEY.e().to_bytes_be()),"n":URL_SAFE_NO_PAD.encode(KEY.n().to_bytes_be())}]});
    let loads = Arc::new(AtomicUsize::new(0));
    let counter = loads.clone();
    serve(
        Router::new()
            .route(
                "/.well-known/openid-configuration",
                get(move || async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Json(discovery)
                }),
            )
            .route("/jwks", get(move || async move { Json(jwks) })),
        socket1,
    )
    .await;
    let mut auth = auth::Verifier::new();
    auth.issuer = issuer.clone();
    let schema = TestSchema::new().await;
    let app = App(Arc::new(Inner {
        auth,
        db: schema.pool.clone(),
        zone: chrono_tz::Asia::Shanghai,
        model,
        storage,
        image_cache: media::ImageBase64Cache::default(),
        asr_cache: asr_log::PersonalizationCache::default(),
        telemetry_limiter: telemetry::RateLimiter::default(),
        voice_max,
    }));
    let url = serve(routes(app.clone()), socket().await).await;
    Server {
        _schema: schema,
        url,
        app,
        client: Client::new(),
        token: token(&issuer, A, json!({}), "one"),
        other: token(&issuer, B, json!({}), "one"),
        loads,
    }
}
impl Server {
    fn req(&self, method: &str, path: &str) -> RequestBuilder {
        self.client
            .request(
                method.parse().unwrap(),
                format!("{}/api/v1/{path}", self.url),
            )
            .bearer_auth(&self.token)
    }
    async fn get(&self, path: &str) -> V {
        check(self.req("GET", path), 200).await
    }
    async fn post(&self, path: &str, b: V) -> V {
        check(self.req("POST", path).json(&b), 200).await
    }
    async fn wait_for_analysis(&self, note: &V, token: &str) -> V {
        let path = format!("{}/api/v1/fragments/{}", self.url, string(note, "id"));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let current = check(self.client.get(&path).bearer_auth(token), 200).await;
                if current["enrichment_status"] != "pending" {
                    return current;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("fragment analysis timed out")
    }
    async fn create(&self, text: &str) -> V {
        let note = check(
            self.req("POST", "fragments").json(&json!({"content":text})),
            201,
        )
        .await;
        self.wait_for_analysis(&note, &self.token).await
    }
    fn voice(&self, key: &str, data: Vec<u8>) -> RequestBuilder {
        self.req("POST", "fragments/voice")
            .header("Idempotency-Key", key)
            .multipart(multipart::Form::new().part(
                "file",
                multipart::Part::bytes(data).file_name("recording.wav"),
            ))
    }
}
async fn check(req: RequestBuilder, status: u16) -> V {
    let r = req.send().await.unwrap();
    let actual = r.status();
    let body = r.text().await.unwrap();
    assert_eq!(actual, status, "{body}");
    if body.is_empty() {
        V::Null
    } else {
        serde_json::from_str(&body).unwrap()
    }
}
fn model(prompt: &str, user: &str) -> Result<V> {
    if prompt == "asr" {
        return Ok(json!({"text":"合成语音联调"}));
    }
    if prompt == include_str!("prompts/fragment_analysis_system.txt") {
        if user.contains("合成语音联调") {
            return Ok(json!({"title":"语音测试"}));
        }
        return Ok(
            json!({"title":"语音测试","entities":[" 一个 ",{"name":"一个"},{"text":"两个"},false],"tags":["工作"],"thread_suggestion":{"action":"create","title":"topic"}}),
        );
    }
    if prompt == include_str!("prompts/thread_merge_system.txt") {
        return Ok(json!({"merges":[{"keep":"a","remove":"b"}]}));
    }
    if !user.starts_with('{') {
        return Ok(json!({"summary":"生成"}));
    }
    let p: V = serde_json::from_str(user).unwrap();
    let source = p["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| string(s, "content").contains("🍎"))
        .unwrap();
    let reference =
        json!({"source_id":source["id"],"quote":"🍎记录","stance":"asserted","attribution":"self"});
    if prompt == include_str!("prompts/extraction.txt") {
        return Ok(json!({"spans":[reference]}));
    }
    if prompt == include_str!("prompts/dialogue.txt") {
        return Ok(json!({"answer":"回答","evidence":[reference]}));
    }
    if prompt == include_str!("prompts/relations.txt") {
        return Ok(json!({"relations":[]}));
    }
    assert_eq!(prompt, include_str!("prompts/operations.txt"));
    let proof = json!([p["spans"][0]["span_id"]]);
    let op = if p["adjustment_request"].is_object() {
        json!({"op":"propose","operation":"rename","spine_ids":[p["adjustment_request"]["spine_id"]],"reason":"更明确","replacements":[{"title":"水果","summary":"吃苹果","evidence_span_ids":proof,"context_span_ids":[]}],"evidence_span_ids":proof})
    } else {
        json!({"op":"create","title":"记录","summary":"吃苹果","evidence_span_ids":proof})
    };
    Ok(json!({"operations":[op]}))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_and_every_protected_route() {
    let s = server(model).await;
    let schema: V = s
        .client
        .get(format!("{}/openapi.json", s.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut count = 0;
    for (path, methods) in schema["paths"].as_object().unwrap() {
        for m in methods.as_object().unwrap().keys() {
            count += 1;
            let r = s
                .client
                .request(
                    m.to_uppercase().parse().unwrap(),
                    format!("{}{path}", s.url),
                )
                .send()
                .await
                .unwrap();
            if path.starts_with("/api/") {
                assert_eq!(r.status(), 401, "{path}");
                assert_eq!(r.headers()["www-authenticate"], "Bearer");
                assert_eq!(
                    r.json::<V>().await.unwrap()["detail"]["code"],
                    "invalid_token"
                )
            } else {
                assert_eq!(r.status(), 200)
            }
        }
    }
    assert_eq!(count, 30);
    let path = format!("{}/api/v1/fragments", s.url);
    let (a, b) = tokio::join!(s.get("fragments"), s.get("threads"));
    assert_eq!(a, b);
    assert_eq!(s.loads.load(Ordering::SeqCst), 1);
    for (claims, status) in [
        (json!({"aud":["murmur-api","extra"]}), 403),
        (json!({"aud":"bad"}), 403),
        (json!({"actor_type":"service"}), 403),
        (json!({"sub":id()}), 401),
        (json!({"sub":A.to_uppercase()}), 401),
        (json!({"iss":"bad"}), 401),
        (json!({"iat":Utc::now().timestamp()+300}), 401),
        (json!({"nbf":Utc::now().timestamp()+300}), 401),
        (json!({"exp":0}), 401),
        (json!({"scp":["murmur:write"]}), 403),
        (json!({"scp":[2]}), 401),
        (json!({"scp":null}), 401),
    ] {
        let t = token(&s.app.auth.issuer, A, claims, "one");
        check(s.client.get(&path).bearer_auth(t), status).await;
    }
    check(
        s.client.post(&path).bearer_auth(token(
            &s.app.auth.issuer,
            A,
            json!({"scp":["murmur:read"]}),
            "one",
        )),
        403,
    )
    .await;
    check(
        s.client
            .get(&path)
            .bearer_auth(token(&s.app.auth.issuer, A, json!({}), "other")),
        401,
    )
    .await;
    assert_eq!(s.loads.load(Ordering::SeqCst), 2);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idempotency_account_boundary_and_deletion() {
    let s = server(model).await;
    let key = id();
    let req = |text: &str| {
        s.req("POST", "fragments")
            .header("idempotency-key", &key)
            .json(&json!({"content":text,"account_id":B}))
    };
    let (r1, r2) = tokio::join!(req("hello").send(), req("hello").send());
    let a = r1.unwrap();
    let b = r2.unwrap();
    assert_ne!(
        a.headers().get("idempotency-replayed"),
        b.headers().get("idempotency-replayed")
    );
    assert_eq!(a.status(), 201);
    assert_eq!(b.status(), 201);
    let (creator, replay) = if a.headers().contains_key("idempotency-replayed") {
        (b, a)
    } else {
        (a, b)
    };
    let v = creator.json::<V>().await.unwrap();
    assert_eq!(v["id"], key);
    assert_eq!(v["revision"], 1);
    assert_eq!(v["id"], replay.json::<V>().await.unwrap()["id"]);
    assert_eq!(v["enrichment_status"], "pending");
    let v = s.wait_for_analysis(&v, &s.token).await;
    assert_eq!(v["enrichment_status"], "done");
    assert!(v["revision"].as_i64().unwrap() > 1);
    assert_eq!(check(req("hello"), 201).await, v);
    assert!(v.get("account_id").is_none());
    assert_eq!(v["entities"], json!(["一个", "两个"]));
    check(req("changed"), 409).await;
    let path = format!("fragments/{}", string(&v, "id"));
    let other = |method: &str| {
        s.client
            .request(method.parse().unwrap(), format!("{}/api/v1/{path}", s.url))
            .bearer_auth(&s.other)
    };
    for method in ["GET", "DELETE"] {
        check(other(method), 404).await;
    }
    check(other("PATCH").json(&json!({"content":"hijack"})), 404).await;
    check(s.req("PATCH", &path).json(&json!({"content":"   "})), 422).await;
    let edited = check(
        s.req("PATCH", &path)
            .json(&json!({"content":"updated thought","expected_version":1})),
        200,
    )
    .await;
    assert_eq!(edited["content"], "updated thought");
    assert_eq!(edited["enrichment_status"], "pending");
    let edited = s.wait_for_analysis(&edited, &s.token).await;
    assert_eq!(edited["enrichment_status"], "done");
    let r = check(
        s.client
            .post(format!("{}/api/v1/fragments", s.url))
            .bearer_auth(&s.other)
            .header("idempotency-key", &key)
            .json(&json!({"content":"other"})),
        201,
    )
    .await;
    assert_eq!(r["id"], key);
    assert_eq!(r["content"], "other");
    assert_eq!(s.get(&path).await["content"], "updated thought");
    assert_eq!(
        s.get("fragments?tag=工作&enrichment_status=done").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(s.get("fragments?tag=other").await["items"], json!([]));
    check(
        s.req("DELETE", &path).query(&[("expected_version", 2)]),
        204,
    )
    .await;
    check(req("hello"), 409).await;
    assert_eq!(check(other("GET"), 200).await["content"], "other");
    assert_eq!(s.get("threads").await["items"], json!([]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_bounded_and_replayed_before_asr() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let s = server(move |p, u| {
        if p == "asr" {
            c.fetch_add(1, Ordering::SeqCst);
        }
        model(p, u)
    })
    .await;
    let k = id();
    check(s.voice("bad", vec![1]), 400).await;
    check(s.voice(&k, vec![]), 400).await;
    check(s.voice(&k, vec![0; 65537]), 413).await;
    let v = check(s.voice(&k, vec![1]), 201).await;
    assert_eq!(v["id"], k);
    assert_eq!(v["input_type"], "voice");
    assert_eq!(v["content"], "合成语音联调");
    assert_eq!(
        s.voice(&k, vec![1]).send().await.unwrap().headers()["idempotency-replayed"],
        "true"
    );
    check(s.voice(&k, vec![2]), 409).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let compressed = |n| {
        let wav = galac_voice::encode_pcm(zeroize::Zeroizing::new(vec![400; n]), 16000).unwrap();
        galac_voice::transport::compress_wav(&wav).unwrap().to_vec()
    };
    let opus_key = id();
    let upload = |data: Vec<u8>| {
        s.req("POST", "fragments/voice/opus")
            .header("Idempotency-Key", &opus_key)
            .body(data)
    };
    check(upload(vec![0, 0]), 400).await;
    check(upload(compressed(33000)), 413).await;
    let encoded = compressed(16000);
    check(upload(encoded.clone()), 201).await;
    assert_eq!(
        upload(encoded).send().await.unwrap().headers()["idempotency-replayed"],
        "true"
    );
    check(upload(compressed(14000)), 409).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for (name, f) in [
        ("x.MP4", "m4a"),
        ("x", "m4a"),
        ("a.ogg", "opus"),
        ("b.mp3", "mp3"),
        ("x.AAC", "aac"),
        ("x.pcm", "pcm16le"),
    ] {
        assert_eq!(audio_format(name).unwrap().name(), f)
    }
    assert!(audio_format("x.amr").is_none())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retries_and_merge() {
    let calls = AtomicUsize::new(0);
    let s = server(move |p, u| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(ai("failure"))
        } else {
            model(p, u)
        }
    })
    .await;
    let v = s.create("first").await;
    assert_eq!(v["enrichment_status"], "failed");
    let batch = s
        .post("fragments/reprocess-failed?limit=1", json!({}))
        .await;
    assert_eq!(batch["succeeded"], 1);
    let first = &batch["items"][0];
    let changed = s
        .post(
            &format!("fragments/{}/reprocess", string(first, "id")),
            json!({}),
        )
        .await;
    assert_ne!(first["thread_id"], changed["thread_id"]);
    assert_eq!(s.get("threads").await["items"].as_array().unwrap().len(), 1);
    let b = s.create("second").await;
    assert_eq!(s.get("threads/merge-suggestions").await[0]["reason"], "");
    let merged = s
        .post(
            "threads/merge",
            json!({"keep_id":changed["thread_id"],"remove_id":b["thread_id"]}),
        )
        .await;
    assert_eq!(merged["fragment_count"], 2);
    assert_eq!(merged["summary"], "生成");
    let path = format!("threads/{}", string(&merged, "id"));
    assert_eq!(s.get(&path).await["fragments"].as_array().unwrap().len(), 2);
    assert_eq!(
        s.post(&format!("{path}/refresh"), json!({})).await["fragment_count"],
        2
    );
    check(
        s.req("GET", &format!("threads/{}", string(&b, "thread_id"))),
        404,
    )
    .await;
}

// Compiled only into the test harness. The client starts this process on demand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "loopback fixture for murmur-core"]
async fn client_fixture() {
    if std::env::var_os("MURMUR_CLIENT_FIXTURE").is_none() {
        return;
    }
    let mut fixture = Model::new();
    fixture.streaming = Some(model::StreamingBackend::Mock(
        Box::<streaming::Speech>::default(),
    ));
    fixture.mock = Some(Box::new(|p, u| {
        if p == "asr" {
            let data = base64::engine::general_purpose::STANDARD
                .decode(u.strip_prefix("data:audio/wav;base64,").unwrap())
                .unwrap();
            let reader = hound::WavReader::new(std::io::Cursor::new(data)).unwrap();
            let spec = reader.spec();
            assert_eq!(
                (
                    spec.channels,
                    spec.sample_rate,
                    spec.bits_per_sample,
                    reader.duration()
                ),
                (1, 16000, 16, 16000)
            );
        }
        if p == include_str!("prompts/daily_summary_system.txt") && !u.contains("2026-02-01") {
            return Err(ai("No fixture summary"));
        }
        model(p, u)
    }));
    let s = server_with_model(fixture, 65536).await;
    s.app
        .write(A,async |db| {
            let when = "2026-02-01T00:00:00.123456+00:00".parse::<chrono::DateTime<Utc>>().unwrap();
            for n in 0..44 {
                let content = if n == 0 {
                    "note 这是🍎记录。".to_owned()
                } else {
                    format!("note {n}")
                };
                execute(db,
                    "INSERT INTO fragments(account_id, id, content, created_at, updated_at, enrichment_status) VALUES($1,
             $2, $3, $4, $5, 'done')",
                    params![if n == 43 { B } else { A }, id(), content, when, when],
                ).await?;
            }
            for n in 1..=23 {
                let a = if n == 23 { B } else { A };
                execute(db,"INSERT INTO threads(account_id,id,title,created_at,updated_at) VALUES($1,$2,$3,$4,$5)", params![a, id(), format!("topic {n}"), when, when]).await?;
                let date = format!("2026-01-{n:02}");
                execute(db,"INSERT INTO summaries(account_id, id, type, content, date_range_start,
             date_range_end, created_at) VALUES($1, $2, 'daily', 'test', $3, $4, $5)", params![a, id(), date, date, when]).await?;
            }
            execute(db,"INSERT INTO summaries(account_id, id, type, content, date_range_start,
             date_range_end, created_at) VALUES($1, $2, 'weekly', 'week', '2026-01-05',
             '2026-01-11', $3)", params![A, id(), when]).await?;
            Ok(())
        }).await
        .unwrap();
    println!("fixture {} {}", s.url, s.token);
    tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()).unwrap())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn summaries_reuse_and_invalidate_by_content() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let s = server(move |p, u| {
        if p.contains("回顾助手") {
            c.fetch_add(1, Ordering::SeqCst);
        }
        model(p, u)
    })
    .await;
    check(s.req("GET", "summaries/today"), 404).await;
    let f = s.create("今天").await;
    let first = s.get("summaries/today").await;
    assert_eq!(first["fragment_count"], 1);
    assert!(first.get("source_hash").is_none());
    let path = format!("fragments/{}", string(&f, "id"));
    s.post(&format!("{path}/reprocess"), json!({})).await;
    assert_eq!(s.get("summaries/today").await, first);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let forced = s
        .post("summaries/generate", json!({"type":"daily","force":true}))
        .await;
    assert_eq!(first["id"], forced["id"]);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let b = s.create("再来").await;
    let updated = s.get("summaries/today").await;
    assert_eq!(updated["id"], first["id"]);
    assert_eq!(updated["fragment_count"], 2);
    assert_eq!(s.get("summaries/this-week").await["type"], "weekly");
    check(
        s.client
            .get(format!(
                "{}/api/v1/summaries/{}",
                s.url,
                string(&first, "id")
            ))
            .bearer_auth(&s.other),
        404,
    )
    .await;
    check(
        s.req("DELETE", &path).query(&[("expected_version", 1)]),
        204,
    )
    .await;
    check(
        s.req("DELETE", &format!("fragments/{}", string(&b, "id")))
            .query(&[("expected_version", 1)]),
        204,
    )
    .await;
    check(s.req("GET", "summaries/today"), 404).await;
    assert_eq!(s.get("summaries?type=daily").await["items"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn summary_model_skip_leaves_period_blank_and_clears_stale_summary() {
    let skip_next = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = skip_next.clone();
    let s = server(move |p, u| {
        if p.contains("回顾助手") {
            if flag.load(Ordering::SeqCst) {
                return Ok(json!({"skip": true, "summary": ""}));
            }
            return Ok(json!({"summary": "本周有了明确的思考推进"}));
        }
        model(p, u)
    })
    .await;
    let first = s.create("测试一下").await;
    check(s.req("GET", "summaries/this-week"), 404).await;
    assert_eq!(s.get("summaries?type=weekly").await["items"], json!([]));

    // Once meaningful reflections arrive, weekly review generates normally.
    skip_next.store(false, Ordering::SeqCst);
    let second = s.create("本周认真梳理了脉络和回顾的边界").await;
    let generated = s.get("summaries/this-week").await;
    assert_eq!(generated["content"], "本周有了明确的思考推进");

    // If reflections are trimmed back down and model decides to skip, stale summary is removed.
    skip_next.store(true, Ordering::SeqCst);
    check(
        s.req("DELETE", &format!("fragments/{}", string(&second, "id")))
            .query(&[("expected_version", 1)]),
        204,
    )
    .await;
    check(s.req("GET", "summaries/this-week"), 404).await;
    assert_eq!(s.get("summaries?type=weekly").await["items"], json!([]));
    let _ = first;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agentic_memory_cycle_consolidates_surfaces_reflection_and_respects_cooldown() {
    let triage_calls = Arc::new(AtomicUsize::new(0));
    let tc = triage_calls.clone();
    let s = server(move |p, u| {
        if p == include_str!("prompts/memory_triage_system.txt") {
            tc.fetch_add(1, Ordering::SeqCst);
            return Ok(json!({
                "consolidate_spines": false,
                "surface_reflection": true,
                "trigger_reason": "shift",
                "reflection_focus": "对记忆与回顾的分工有了新认识",
                "related_spine_ids": ["sp_live", "sp_ghost"]
            }));
        }
        if p == include_str!("prompts/reflection_system.txt") {
            return Ok(json!({
                "skip": false,
                "title": "关于记忆与留白",
                "summary": "最近你开始把脉络当成活的长期记忆，而把回顾留给真正有转折的时刻。",
                "spine_ids": ["sp_live", "sp_ghost"]
            }));
        }
        model(p, u)
    })
    .await;

    // Seed an active visible spine so spine_id verification can keep sp_live and drop sp_ghost.
    let ws = json!({
        "spines": {
            "sp_live": {
                "id": "sp_live",
                "title": "个人记忆架构",
                "title_evidence": [],
                "user_named": false,
                "visibility": "visible",
                "status": "active",
                "predecessor_ids": [],
                "successor_ids": [],
                "assertions": [],
                "created_at": "2027-01-01T00:00:00Z",
                "suppression_keys": []
            }
        },
        "connections": [],
        "proposals": [],
        "rejected_proposals": [],
        "denials": [],
        "analysis_fingerprint": ""
    });
    s.app
        .write(A, async |db| {
            execute(
                db,
                "INSERT INTO spine_workspaces(account_id, revision, state) VALUES($1, 1, $2::text::json)",
                params![A, ws.to_string()],
            )
            .await?;
            Ok(())
        })
        .await
        .unwrap();

    // 1. Tiny one-off snippet skips LLM triage completely.
    s.create("测试").await;
    let first = memory::run_cycle(&s.app, A).await.unwrap();
    assert!(first.skipped_triage && !first.reflected);
    assert_eq!(triage_calls.load(Ordering::SeqCst), 0);

    // 2. Substantive thought triggers triage and surfaces a grounded reflection linked to sp_live only.
    s.create("脉络和回顾本质上都是 agentic 的个人记忆整理方式，没有固定闹钟触发。")
        .await;
    let second = memory::run_cycle(&s.app, A).await.unwrap();
    assert!(!second.skipped_triage && second.reflected);
    assert_eq!(triage_calls.load(Ordering::SeqCst), 1);

    let items = s.get("summaries?type=reflection").await["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "关于记忆与留白");
    assert_eq!(items[0]["trigger_reason"], "shift");
    assert_eq!(items[0]["spine_ids"], json!(["sp_live"]));

    // 3. Another substantive note immediately after respects the 48h reflection cooldown.
    s.create("再补充一点关于记忆留白的想法，避免频繁打扰用户。")
        .await;
    let third = memory::run_cycle(&s.app, A).await.unwrap();
    assert!(!third.skipped_triage && !third.reflected);
    assert_eq!(
        s.get("summaries?type=reflection").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_fragment_preserves_historical_created_at_and_rejects_future() {
    let s = server(model).await;
    let key = id();
    let historical = "2023-06-15T08:30:00+08:00";
    let created = check(
        s.req("POST", "fragments")
            .header("Idempotency-Key", &key)
            .json(&json!({
                "content": "从 flomo 导入的历史笔记",
                "input_type": "text",
                "created_at": historical
            })),
        201,
    )
    .await;
    assert_eq!(created["created_at"], "2023-06-15T00:30:00.000000Z");

    // Replaying with the same idempotency key and historical created_at returns the same record.
    let replayed = check(
        s.req("POST", "fragments")
            .header("Idempotency-Key", &key)
            .json(&json!({
                "content": "从 flomo 导入的历史笔记",
                "input_type": "text",
                "created_at": historical
            })),
        201,
    )
    .await;
    assert_eq!(replayed["id"], created["id"]);
    assert_eq!(replayed["created_at"], "2023-06-15T00:30:00.000000Z");

    // Invalid timestamp and future timestamp are rejected with 422.
    check(
        s.req("POST", "fragments").json(&json!({
            "content": "bad date",
            "created_at": "not-a-date"
        })),
        422,
    )
    .await;
    let future = (Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    check(
        s.req("POST", "fragments").json(&json!({
            "content": "future date",
            "created_at": future
        })),
        422,
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proposal_confirmation_chat_retry_and_withdrawal() {
    let calls = AtomicUsize::new(0);
    let s = server(move |p, u| {
        if p == include_str!("prompts/dialogue.txt") && calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(ai("interrupted"));
        }
        model(p, u)
    })
    .await;
    let f = s.create("想到🍎记录。").await;
    let view = s.post("spines/review", json!({})).await;
    assert_eq!(
        view["revision"],
        s.post("spines/review", json!({})).await["revision"]
    );
    let k = string(&view["spines"][0], "id");
    let path = format!("spines/{k}");
    check(
        s.client
            .get(format!("{}/api/v1/{path}", s.url))
            .bearer_auth(&s.other),
        404,
    )
    .await;
    let d = s.get(&path).await;
    let proof = &d["assertions"][0]["evidence"][0];
    assert_eq!(proof["start"], 2);
    assert_eq!(proof["end"], 5);
    let p = s
        .post(&format!("{path}/adjust"), json!({"text":"改名"}))
        .await;
    let proposal = &p["proposals"][0];
    assert_eq!(proposal["requires_confirmation"], true);
    assert_eq!(s.get(&path).await["title"], "记录");
    let decision = format!("spines/proposals/{}/decision", string(proposal, "id"));
    s.post(&decision, json!({"accept":true})).await;
    assert_eq!(s.get(&path).await["title"], "水果");
    let question = json!({"text":"什么？"});
    check(
        s.req("POST", &format!("{path}/messages")).json(&question),
        502,
    )
    .await;
    let chat = s.post(&format!("{path}/messages"), question).await;
    assert_eq!(chat["messages"].as_array().unwrap().len(), 2);
    let toggle = format!("fragments/{}/spine-participation", string(&f, "id"));
    for enabled in [false, true] {
        check(s.req("PUT", &toggle).json(&json!({"enabled":enabled})), 200).await;
    }
    let after = s.get(&path).await;
    assert_eq!(after["title"], "水果");
    assert_eq!(after["assertions"], json!([]));
    assert_eq!(after["messages"].as_array().unwrap().len(), 1);
    assert_eq!(after["messages"][0]["role"], "user");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn stale_review_cannot_restore_deleted_source() {
    let gate = Arc::new(std::sync::Barrier::new(2));
    let g = gate.clone();
    let s = server(move |p, u| {
        if p == include_str!("prompts/extraction.txt") {
            tokio::task::block_in_place(|| {
                g.wait();
                g.wait();
            });
        }
        model(p, u)
    })
    .await;
    let v = s.create("一个🍎记录").await;
    let req = s.req("POST", "spines/review");
    let action = tokio::spawn(check(req, 409));
    tokio::task::block_in_place(|| gate.wait());
    check(
        s.req("DELETE", &format!("fragments/{}", string(&v, "id")))
            .query(&[("expected_version", 1)]),
        204,
    )
    .await;
    tokio::task::block_in_place(|| gate.wait());
    assert_eq!(action.await.unwrap()["code"], "SPINE_CONFLICT");
    assert_eq!(s.get("spines").await["spines"], json!([]));
    let snap = s.app.model.metrics().snapshot();
    assert_eq!(snap["spine_tasks"]["review"]["requests"], 1);
    assert_eq!(snap["spine_tasks"]["review"]["validation"]["full_pass"], 1);
    assert_eq!(snap["spine_tasks"]["review"]["persistence"]["conflict"], 1);
    assert!(
        snap["spine_tasks"]["review"]["persistence"]
            .get("saved")
            .is_none()
    );
    assert_eq!(snap["spine_tasks"]["review"]["delivered"]["full"], 0);
    assert_eq!(snap["spine_tasks"]["review"]["delivered"]["partial"], 0);
    assert_eq!(snap["spine_tasks"]["review"]["delivered"]["unsaved"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spine_metrics_separate_tasks_skips_partial_rejected_and_real_sdk_stages() {
    use std::sync::atomic::AtomicUsize;

    // 1. Mock-backed flow covering skips (empty & unchanged), full pass, partial, and invented source.
    let mode = Arc::new(AtomicUsize::new(0));
    let m_flag = mode.clone();
    let s = server(move |p, u| {
        match m_flag.load(Ordering::SeqCst) {
            // Partial acceptance: inject one invalid relation alongside empty valid relations.
            1 if p == include_str!("prompts/relations.txt") => Ok(json!({
                "relations": [{"type": "connection", "evidence_span_ids": ["missing"]}]
            })),
            // Invented source rejection.
            2 if p == include_str!("prompts/extraction.txt") => Ok(json!({
                "spans": [{"source_id": "invented", "quote": "nope"}]
            })),
            // Valid no-op operations for a subsequent review on existing workspace.
            3 if p == include_str!("prompts/operations.txt") => Ok(json!({"operations": []})),
            _ => model(p, u),
        }
    })
    .await;

    // Empty sources -> skipped, 0 SDK runs, 0 delivered.
    let empty = s.post("spines/review", json!({})).await;
    assert_eq!(empty["spines"], json!([]));

    // Normal full pass -> saved and delivered.full == 1.
    let f = s.create("想到🍎记录。").await;
    let first = s.post("spines/review", json!({})).await;
    let spine_id = string(&first["spines"][0], "id").to_owned();

    // Unchanged fingerprint -> skipped, 0 additional runs, delivered.full still 1.
    let second = s.post("spines/review", json!({})).await;
    assert_eq!(second["revision"], first["revision"]);

    // Partial acceptance on adjust -> validation.partial_accept == 1, delivered.partial == 1, delivered.full == 0.
    mode.store(1, Ordering::SeqCst);
    let adjusted = s
        .post(
            &format!("spines/{spine_id}/adjust"),
            json!({"text": "改名"}),
        )
        .await;
    assert_eq!(adjusted["notice"], "部分联系还不够明确，暂未展示。");

    // Invented source -> 502, validation.source_rejected == 1, delivered.full unchanged.
    mode.store(2, Ordering::SeqCst);
    let _ = s.create("第二条🍎记录。").await;
    check(s.req("POST", "spines/review").json(&json!({})), 502).await;

    // Privacy opt-out header: request succeeds and saves without incrementing metrics.
    mode.store(3, Ordering::SeqCst);
    check(
        s.req("POST", "spines/review")
            .header("X-Murmur-Telemetry", "0")
            .json(&json!({})),
        200,
    )
    .await;

    let snap = s.app.model.metrics().snapshot();
    assert_eq!(snap["sdk_runs"], json!({}));
    assert_eq!(snap["spine_tasks"]["review"]["requests"], 4);
    assert_eq!(
        snap["spine_tasks"]["review"]["skipped"],
        json!({"empty_sources": 1, "unchanged_fingerprint": 1})
    );
    assert_eq!(
        snap["spine_tasks"]["review"]["validation"],
        json!({"full_pass": 1, "source_rejected": 1})
    );
    assert_eq!(
        snap["spine_tasks"]["review"]["persistence"],
        json!({"saved": 1})
    );
    assert_eq!(
        snap["spine_tasks"]["review"]["delivered"],
        json!({"full": 1, "partial": 0, "unsaved": 0})
    );
    assert_eq!(snap["spine_tasks"]["adjust"]["requests"], 1);
    assert_eq!(
        snap["spine_tasks"]["adjust"]["validation"],
        json!({"partial_accept": 1})
    );
    assert_eq!(
        snap["spine_tasks"]["adjust"]["delivered"],
        json!({"full": 0, "partial": 1, "unsaved": 0})
    );
    assert!(!snap.to_string().contains(string(&f, "id")));
    assert!(!snap.to_string().contains("🍎"));

    // 2. Real Orchest 0.11.0 loopback flow: 1 review task launches 3 structured SDK root runs.
    let listener = socket().await;
    let llm_url = format!("http://{}", listener.local_addr().unwrap());
    async fn loopback_chat(Json(body): Json<V>) -> Response {
        let prompt = body["messages"][0]["content"].as_str().unwrap();
        let user = body["messages"][1]["content"].as_str().unwrap();
        let reply = model(prompt, user).unwrap().to_string();
        let chunk = json!({"choices":[{"delta":{"content":reply},"finish_reason":"stop"}]});
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        )
            .into_response()
    }
    tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/v1/chat/completions", post(loopback_chat)),
        )
        .await
        .unwrap();
    });

    let mut real_model = Model::new();
    real_model.configure_loopback("loopback-key", format!("{llm_url}/v1/chat/completions"));
    let real_srv = idle_server(real_model, 65536, None).await;
    real_srv
        .app
        .write(A, async |db| {
            let stamp = Utc::now();
            execute(
                db,
                "INSERT INTO fragments(account_id,id,content,created_at,updated_at,enrichment_status) VALUES($1,$2,$3,$4,$5,'done')",
                params![A, id(), "想到🍎记录。", stamp, stamp],
            )
            .await?;
            Ok(())
        })
        .await
        .unwrap();

    let view = real_srv.post("spines/review", json!({})).await;
    assert_eq!(view["spines"].as_array().unwrap().len(), 1);
    // Repeat immediately -> skipped without launching additional SDK runs.
    let _ = real_srv.post("spines/review", json!({})).await;

    let real_snap = real_srv.app.model.metrics().snapshot();
    // 1 organized task != 3 SDK root runs: task & stage summaries stay separate.
    assert_eq!(real_snap["spine_tasks"]["review"]["requests"], 2);
    assert_eq!(
        real_snap["spine_tasks"]["review"]["skipped"]["unchanged_fingerprint"],
        1
    );
    assert_eq!(
        real_snap["spine_tasks"]["review"]["validation"]["full_pass"],
        1
    );
    assert_eq!(
        real_snap["spine_tasks"]["review"]["persistence"]["saved"],
        1
    );
    assert_eq!(real_snap["spine_tasks"]["review"]["delivered"]["full"], 1);
    assert_eq!(real_snap["sdk_runs"]["murmur-organizer"]["started"], 3);
    assert_eq!(
        real_snap["sdk_runs"]["murmur-organizer"]["outcomes"]["end_turn"]["accepted"],
        3
    );
    assert_eq!(real_snap["model_calls"]["structured"]["terminal"]["ok"], 3);
    assert_eq!(
        real_snap["model_calls"]["structured"]["json_parse"]["ok"],
        3
    );
    assert_eq!(
        real_snap["model_calls"]["structured"]["structure_check"]["ok"],
        3
    );
    assert!(!real_snap.to_string().contains("loopback-key"));
    assert!(!real_snap.to_string().contains("🍎"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_invalid_input_and_cross_account_merge() {
    let s = server(model).await;
    for path in [
        "fragments?limit=0",
        "threads?limit=101",
        "summaries?limit=x",
        "fragments?enrichment_status=bad",
        "spines?include_hidden=x",
    ] {
        check(s.req("GET", path), 422).await;
    }
    for (path, b, status) in [
        ("fragments", json!({"content":""}), 422),
        (
            "fragments",
            json!({"content":"x","input_type":"invalid"}),
            422,
        ),
        ("threads/merge", json!({"keep_id":"x","remove_id":"x"}), 400),
        (
            "summaries/generate",
            json!({"type":"weekly","date":"2026-02-30"}),
            400,
        ),
        ("summaries/generate", json!({"type":"yearly"}), 400),
        ("spines/invalid/messages", json!({"text":" "}), 422),
        ("spines/invalid/adjust", json!({"text":"a","extra":1}), 422),
    ] {
        check(s.req("POST", path).json(&b), status).await;
    }
    let x = s.create("a").await;
    let y = check(
        s.client
            .post(format!("{}/api/v1/fragments", s.url))
            .bearer_auth(&s.other)
            .json(&json!({"content":"b"})),
        201,
    )
    .await;
    let y = s.wait_for_analysis(&y, &s.other).await;
    check(
        s.req("POST", "threads/merge")
            .json(&json!({"keep_id":x["thread_id"],"remove_id":y["thread_id"]})),
        404,
    )
    .await;
    assert_eq!(s.get("threads").await["items"][0]["fragment_count"], 1);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn validation_contract_and_legacy_cursors() {
    let s = server(model).await;
    for (path, body, kind, key) in [
        ("fragments", json!({}), "missing", "content"),
        (
            "fragments",
            json!({"content":""}),
            "string_too_short",
            "content",
        ),
        (
            "fragments",
            json!({"content":"x","input_type":"bad"}),
            "string_pattern_mismatch",
            "input_type",
        ),
        ("fragments/voice", json!({}), "missing", "file"),
        (
            "spines/id/messages",
            json!({"text":"x","extra":true}),
            "extra_forbidden",
            "extra",
        ),
    ] {
        let e = check(s.req("POST", path).json(&body), 422).await;
        assert_eq!(e["detail"][0]["loc"], json!(["body", key]));
        assert_eq!(e["detail"][0]["type"], kind);
    }
    let e = check(s.req("GET", "fragments?limit=0"), 422).await;
    assert_eq!(e["detail"][0]["loc"], json!(["query", "limit"]));
    s.create("first").await;
    s.create("second").await;
    let p = s.get("fragments?limit=1").await;
    assert!(string(&p["items"][0], "created_at").ends_with('Z'));
    let cursor = string(&p, "next_cursor");
    let (t, _) = cursor.split_once('|').unwrap();
    for value in [t, cursor] {
        let r = check(s.req("GET", "fragments").query(&[("cursor", value)]), 200).await;
        assert_eq!(r["items"][0]["content"], "first");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merge_failure_rolls_back_moved_fragments() {
    let s = server(model).await;
    let f = s.create("first").await;
    let g = s.create("second").await;
    s.app
        .write(A,async |db| {
            sqlx::raw_sql("CREATE FUNCTION prevent_delete() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'prevent deletion'; END $$;
            CREATE TRIGGER fail_merge BEFORE DELETE ON threads FOR EACH ROW EXECUTE FUNCTION prevent_delete()").execute(db).await?;
            Ok(())
        }).await
        .unwrap();
    check(
        s.req("POST", "threads/merge")
            .json(&json!({"keep_id":f["thread_id"],"remove_id":g["thread_id"]})),
        500,
    )
    .await;
    for v in [f, g] {
        let thread = s.get(&format!("threads/{}", string(&v, "thread_id"))).await;
        assert_eq!(thread["fragment_count"], 1);
        assert_eq!(thread["fragments"][0]["id"], v["id"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn postgres_writers_are_serialized_per_account_only() {
    let s = server(model).await;
    let mut tx = s.app.db.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 712009))")
        .bind(A)
        .execute(&mut *tx)
        .await
        .unwrap();
    let app = s.app.clone();
    let waiter = tokio::spawn(async move { app.write(A, async |_| Ok(())).await });
    tokio::time::timeout(Duration::from_secs(5), s.app.write(B, async |_| Ok(())))
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!waiter.is_finished());
    tx.rollback().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn simultaneous_summary_generation_reuses_one_period() {
    let gate = std::sync::Barrier::new(2);
    let s = server(move |p, u| {
        if p == include_str!("prompts/daily_summary_system.txt") {
            tokio::task::block_in_place(|| gate.wait());
        }
        model(p, u)
    })
    .await;
    s.create("记下来").await;
    let (a, b) = tokio::join!(s.get("summaries/today"), s.get("summaries/today"));
    assert_eq!(a, b);
    assert_eq!(s.get("summaries").await["items"], json!([a]));
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "macOS synthetic speech probe. Set MURMUR_LIVE_ASR=1 for a billed DashScope request"]
async fn voice_smoke() {
    let live = std::env::var("MURMUR_LIVE_ASR").as_deref() == Ok("1");
    let local = if live {
        String::new()
    } else {
        async fn provider(headers: HeaderMap, Json(body): Json<V>) -> Json<V> {
            assert_eq!(headers["authorization"], "Bearer local-fixture");
            let uri = body["input"]["messages"][0]["content"][0]["input_audio"]["data"]
                .as_str()
                .unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(uri.strip_prefix("data:audio/wav;base64,").unwrap())
                .unwrap();
            let wave = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
            assert_eq!(
                (
                    wave.spec().sample_rate,
                    wave.spec().channels,
                    wave.spec().bits_per_sample
                ),
                (16000, 1, 16)
            );
            assert!(wave.duration() > 16000);
            Json(json!({"output":{"text":"去图书馆还书"}}))
        }
        serve(Router::new().route("/", post(provider)), socket().await).await
    };
    let model = Model::voice_probe(live, &local);
    let file = std::env::temp_dir().join(format!("murmur-{}.wav", id()));
    let status = std::process::Command::new("say")
        .args([
            "-v",
            "Tingting",
            "--file-format=WAVE",
            "--data-format=LEI16@16000",
            "-o",
        ])
        .arg(&file)
        .arg("今天下午三点，记得去图书馆还书。")
        .status()
        .unwrap();
    assert!(status.success(), "Chinese TTS voice Tingting unavailable");
    let mut reader = hound::WavReader::open(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    let spec = reader.spec();
    assert_eq!((spec.channels, spec.bits_per_sample), (1, 16));
    let samples = reader
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    let wav = galac_voice::encode_pcm(zeroize::Zeroizing::new(samples), spec.sample_rate).unwrap();
    let s = server_with_model(model, 7 << 20).await;
    let key = id();
    let item = check(s.voice(&key, wav.to_vec()), 201).await;
    assert_eq!(item["input_type"], "voice");
    println!(
        "Synthetic speech transcript: {:?}",
        string(&item, "content")
    );
    assert!(
        string(&item, "content").contains("图书馆"),
        "unexpected ASR transcript"
    );
    let replay = s.voice(&key, wav.to_vec()).send().await.unwrap();
    assert_eq!(replay.headers()["idempotency-replayed"], "true");
    let page = s.get("fragments?limit=20").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], item["id"]);
    assert_eq!(page["items"][0]["content"], item["content"]);
    println!(
        "voice_smoke provider={}",
        if live { "DashScope" } else { "loopback" }
    );
}

mod streaming {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use galac_voice::{
        AsrEngine, AsrError, Audio, Capabilities, Event, EventKind, Format, Location, Mode,
        StreamRequest, StreamSession,
    };
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    #[derive(Default)]
    pub(super) struct Speech(std::collections::VecDeque<EventKind>);

    #[async_trait::async_trait]
    impl AsrEngine for Speech {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                location: Location::Cloud,
                formats: &[Format::Pcm16Le],
                modes: &[Mode::Streaming],
            }
        }
        async fn recognize_batch(
            &self,
            _: Audio<'_>,
            _: &str,
        ) -> std::result::Result<String, AsrError> {
            unreachable!()
        }
        async fn start_stream(
            &self,
            request: StreamRequest<'_>,
        ) -> std::result::Result<Box<dyn StreamSession>, AsrError> {
            assert_eq!(request.language.as_str(), "zh");
            Ok(Box::new(Self::default()))
        }
    }

    #[async_trait::async_trait]
    impl StreamSession for Speech {
        async fn push(&mut self, frame: &[u8]) -> std::result::Result<(), AsrError> {
            // Raw compatibility probe or the trimmed first and last Opus frames.
            assert!(frame == [1, 0, 2, 0] || matches!(frame.len(), 1712 | 208));
            self.0.push_back(EventKind::Partial {
                segment: None,
                text: "记".into(),
            });
            Ok(())
        }
        fn finish_input(&mut self) {
            self.0.push_back(EventKind::Final {
                segment: None,
                text: "记录".into(),
            });
            self.0.push_back(EventKind::Finished);
        }
        async fn next_event(&mut self) -> Option<Event> {
            match self.0.pop_front() {
                Some(kind) => Some(Event { sequence: 1, kind }),
                None => std::future::pending().await,
            }
        }
        fn cancel(&mut self) {}
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn requires_write_scope_and_only_returns_text() {
        let mut model = Model::new();
        model.streaming = Some(model::StreamingBackend::Mock(Box::<Speech>::default()));
        let s = server_with_model(model, 4).await;
        let url = format!(
            "{}/api/v1/fragments/voice/stream",
            s.url.replacen("http://", "ws://", 1)
        );
        let request = |token: &str| {
            let mut req = url.as_str().into_client_request().unwrap();
            req.headers_mut()
                .insert("authorization", format!("Bearer {token}").parse().unwrap());
            req
        };
        let read = token(&s.app.auth.issuer, A, json!({"scp":["murmur:read"]}), "one");
        let err = connect_async(request(&read)).await.unwrap_err();
        assert!(matches!(err,tokio_tungstenite::tungstenite::Error::Http(r) if r.status()==403));
        let (mut ws, _) = connect_async(request(&s.token)).await.unwrap();
        ws.send(Message::Binary(vec![1, 0, 2, 0].into()))
            .await
            .unwrap();
        let read_event = |msg: Message| serde_json::from_str::<V>(msg.to_text().unwrap()).unwrap();
        let ev1 = read_event(ws.next().await.unwrap().unwrap());
        assert_eq!(ev1["preview"], json!("记"));
        assert_eq!(ev1["committed"], json!(""));
        assert_eq!(ev1["draft"], json!("记"));
        ws.send(Message::Text("finish".into())).await.unwrap();
        let ev2 = read_event(ws.next().await.unwrap().unwrap());
        assert_eq!(ev2["preview"], json!("记录"));
        assert_eq!(ev2["committed"], json!("记录"));
        assert_eq!(ev2["draft"], json!(""));
        let ev3 = read_event(ws.next().await.unwrap().unwrap());
        assert_eq!(ev3["final"], json!("记录"));
        assert!(
            ev3["voice_session_id"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert_eq!(s.get("fragments").await["items"], json!([]));
        let (mut oversized, _) = connect_async(request(&s.token)).await.unwrap();
        oversized
            .send(Message::Binary(vec![0; 6].into()))
            .await
            .unwrap();
        assert!(!matches!(
            oversized.next().await,
            Some(Ok(Message::Text(_)))
        ));
    }

    #[derive(Default)]
    struct DelayedSpeech {
        delay_ms: u64,
        events: std::collections::VecDeque<EventKind>,
    }

    #[async_trait::async_trait]
    impl AsrEngine for DelayedSpeech {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                location: Location::Cloud,
                modes: &[Mode::Streaming],
                formats: &[Format::Pcm16Le],
            }
        }
        async fn recognize_batch(
            &self,
            _: Audio<'_>,
            _: &str,
        ) -> std::result::Result<String, AsrError> {
            Err(AsrError::Unsupported)
        }
        async fn start_stream(
            &self,
            _: StreamRequest<'_>,
        ) -> std::result::Result<Box<dyn StreamSession>, AsrError> {
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            Ok(Box::new(Self {
                delay_ms: 0,
                events: std::collections::VecDeque::new(),
            }))
        }
    }

    #[async_trait::async_trait]
    impl StreamSession for DelayedSpeech {
        async fn push(&mut self, frame: &[u8]) -> std::result::Result<(), AsrError> {
            if !frame.is_empty() {
                self.events.push_back(EventKind::Partial {
                    segment: Some("s1".into()),
                    text: "早安".into(),
                });
            }
            Ok(())
        }
        fn finish_input(&mut self) {
            self.events.push_back(EventKind::Final {
                segment: Some("s1".into()),
                text: "早安，念念。".into(),
            });
            self.events.push_back(EventKind::Finished);
        }
        async fn next_event(&mut self) -> Option<Event> {
            match self.events.pop_front() {
                Some(kind) => Some(Event { sequence: 1, kind }),
                None => std::future::pending().await,
            }
        }
        fn cancel(&mut self) {}
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn early_frames_during_upstream_connect_and_prewarm_cache_both_succeed() {
        let mut model = Model::new();
        model.streaming = Some(model::StreamingBackend::Mock(Box::new(DelayedSpeech {
            delay_ms: 80,
            events: std::collections::VecDeque::new(),
        })));
        let s = server_with_model(model, 4096).await;
        let url = format!(
            "{}/api/v1/fragments/voice/stream",
            s.url.replacen("http://", "ws://", 1)
        );
        let mk_req = || {
            let mut req = url.as_str().into_client_request().unwrap();
            req.headers_mut().insert(
                "authorization",
                format!("Bearer {}", s.token).parse().unwrap(),
            );
            req.headers_mut()
                .insert("x-murmur-platform", "macos".parse().unwrap());
            req
        };

        // 1. Cold call: send audio + finish immediately while upstream is still connecting (80ms).
        let (mut ws, _) = connect_async(mk_req()).await.unwrap();
        ws.send(Message::Binary(vec![1, 0, 2, 0].into()))
            .await
            .unwrap();
        ws.send(Message::Text("finish".into())).await.unwrap();
        let mut got_final = String::new();
        while let Some(Ok(Message::Text(txt))) = ws.next().await {
            let v: V = serde_json::from_str(&txt).unwrap();
            if let Some(fin) = v.get("final").and_then(V::as_str) {
                got_final = fin.to_owned();
                break;
            }
        }
        assert_eq!(got_final, "早安，念念。");
        assert!(
            s.app
                .asr_cache
                .get(
                    A,
                    s.app.model.hotword_weight(),
                    s.app.model.context_enabled()
                )
                .is_some()
        );

        // 2. Prewarmed call: wait 120ms (simulating mic open) before sending first audio frame.
        let (mut ws2, _) = connect_async(mk_req()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        ws2.send(Message::Binary(vec![3, 0, 4, 0].into()))
            .await
            .unwrap();
        ws2.send(Message::Text("finish".into())).await.unwrap();
        let mut got_final2 = String::new();
        while let Some(Ok(Message::Text(txt))) = ws2.next().await {
            let v: V = serde_json::from_str(&txt).unwrap();
            if let Some(fin) = v.get("final").and_then(V::as_str) {
                got_final2 = fin.to_owned();
                break;
            }
        }
        assert_eq!(got_final2, "早安，念念。");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "live DashScope end-to-end TTFT A/B benchmark (set MURMUR_TTFT_MANIFEST)"]
    async fn ttft_live_ab_benchmark() {
        let manifest_path = std::env::var("MURMUR_TTFT_MANIFEST")
            .expect("set MURMUR_TTFT_MANIFEST to a manifest.jsonl path");
        let manifest_dir = std::path::Path::new(&manifest_path)
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let limit: usize = std::env::var("MURMUR_TTFT_LIMIT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        let mic_init_ms: u64 = 120;

        let raw = std::fs::read_to_string(&manifest_path).expect("read manifest");
        let mut samples_meta: Vec<(String, String, Vec<i16>)> = Vec::new();
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let row: V = serde_json::from_str(line).unwrap();
            let id = row["id"].as_str().unwrap().to_owned();
            let reference = row["reference"].as_str().unwrap().to_owned();
            let rel = row["audio_path"].as_str().unwrap();
            let wav_path = manifest_dir.join(rel);
            let mut reader = hound::WavReader::open(&wav_path).unwrap();
            let pcm: Vec<i16> = reader
                .samples::<i16>()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            samples_meta.push((id, reference, pcm));
            if samples_meta.len() >= limit {
                break;
            }
        }

        let model = Model::voice_streaming_probe();
        let s = server_with_model(model, 7 << 20).await;
        // Seed enriched fragments in Postgres so personalization query & cache are exercised.
        let now = Utc::now();
        for (idx, (title, entities)) in [
            (
                "语音链路优化",
                json!([
                    "Murmur",
                    "galac-voice",
                    "VoiceProcessingIO",
                    "WebSocket",
                    "BatchFallback"
                ]),
            ),
            (
                "评测与主线整理",
                json!(["念念", "主线", "碎片", "实体", "CER", "字错率", "v0.1.0"]),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query(
                "INSERT INTO fragments(account_id, id, content, title, entities, enrichment_status, created_at, updated_at)
                 VALUES($1, $2, $3, $4, $5, 'done', $6, $6)",
            )
            .bind(A)
            .bind(format!("seed-{idx}"))
            .bind(format!("关于{title}的记录"))
            .bind(title)
            .bind(sqlx::types::Json(entities))
            .bind(now)
            .execute(&s.app.db)
            .await
            .unwrap();
        }

        let ws_url = format!(
            "{}/api/v1/fragments/voice/stream",
            s.url.replacen("http://", "ws://", 1)
        );

        #[derive(Clone, Copy)]
        struct Arm {
            name: &'static str,
            prewarm: bool,
            use_cache: bool,
            use_opus: bool,
            frame_ms: usize,
        }

        let arms = [
            Arm {
                name: "A_cold_60ms_opus",
                prewarm: false,
                use_cache: false,
                use_opus: true,
                frame_ms: 60,
            },
            Arm {
                name: "B_prewarm_cached_60ms_opus",
                prewarm: true,
                use_cache: true,
                use_opus: true,
                frame_ms: 60,
            },
            Arm {
                name: "C_prewarm_cached_20ms_pcm",
                prewarm: true,
                use_cache: true,
                use_opus: false,
                frame_ms: 20,
            },
        ];

        for arm in arms {
            if !arm.use_cache {
                s.app.asr_cache.invalidate(A);
            } else {
                let _ = asr_log::load_personalization(&s.app, A, 50, true).await;
            }
            let mut tap_ttfts = Vec::new();
            let mut audio_ttfts = Vec::new();
            let mut cers = Vec::new();

            for (sample_id, reference, pcm_i16) in &samples_meta {
                if !arm.use_cache {
                    s.app.asr_cache.invalidate(A);
                }
                let mut req = ws_url.as_str().into_client_request().unwrap();
                req.headers_mut().insert(
                    "authorization",
                    format!("Bearer {}", s.token).parse().unwrap(),
                );
                req.headers_mut()
                    .insert("x-murmur-platform", "macos".parse().unwrap());
                req.headers_mut()
                    .insert("x-murmur-backflow", "0".parse().unwrap());
                if arm.use_opus {
                    req.headers_mut().insert(
                        "x-murmur-audio",
                        galac_voice::transport::CODEC.parse().unwrap(),
                    );
                }

                let tap_start = std::time::Instant::now();
                let mut ws = if arm.prewarm {
                    // TouchDown prewarm: WS connect overlaps with 120ms mic open!
                    let (conn_res, _) = tokio::join!(
                        connect_async(req),
                        tokio::time::sleep(Duration::from_millis(mic_init_ms))
                    );
                    conn_res.unwrap().0
                } else {
                    // Legacy serial: wait 120ms mic open THEN connect WS!
                    tokio::time::sleep(Duration::from_millis(mic_init_ms)).await;
                    connect_async(req).await.unwrap().0
                };

                let mut encoder = arm
                    .use_opus
                    .then(|| galac_voice::transport::Encoder::new().unwrap());
                let samples_per_frame = 16 * arm.frame_ms;
                let frame_interval = Duration::from_millis(arm.frame_ms as u64);
                let first_audio_at = std::time::Instant::now();
                let mut first_token_at: Option<std::time::Instant> = None;
                let mut final_text = String::new();

                let mut idx = 0usize;
                let mut finished = false;
                let mut ticker = tokio::time::interval(frame_interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                loop {
                    tokio::select! {
                        _ = ticker.tick(), if !finished => {
                            if idx < pcm_i16.len() {
                                let end = (idx + samples_per_frame).min(pcm_i16.len());
                                let chunk_bytes: Vec<u8> = pcm_i16[idx..end]
                                    .iter()
                                    .flat_map(|v| v.to_le_bytes())
                                    .collect();
                                idx = end;
                                let packets = if let Some(enc) = &mut encoder {
                                    enc.push(&chunk_bytes).unwrap()
                                } else {
                                    vec![chunk_bytes]
                                };
                                for pkt in packets {
                                    ws.send(Message::Binary(pkt.into())).await.unwrap();
                                }
                            } else {
                                finished = true;
                                if let Some(enc) = encoder.take() {
                                    for pkt in enc.finish().unwrap() {
                                        ws.send(Message::Binary(pkt.into())).await.unwrap();
                                    }
                                }
                                ws.send(Message::Text("finish".into())).await.unwrap();
                            }
                        }
                        msg = ws.next() => {
                            match msg {
                                Some(Ok(Message::Text(txt))) => {
                                    let v: V = serde_json::from_str(&txt).unwrap();
                                    let preview = v.get("preview").and_then(V::as_str).unwrap_or("");
                                    let fin = v.get("final").and_then(V::as_str);
                                    if first_token_at.is_none()
                                        && (!preview.trim().is_empty() || fin.is_some_and(|f| !f.trim().is_empty()))
                                    {
                                        first_token_at = Some(std::time::Instant::now());
                                    }
                                    if let Some(f) = fin {
                                        final_text = f.to_owned();
                                        break;
                                    }
                                }
                                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                                _ => break,
                            }
                        }
                    }
                }

                let tap_ttft = first_token_at
                    .map(|t| t.duration_since(tap_start).as_millis() as u64)
                    .unwrap_or(0);
                let audio_ttft = first_token_at
                    .map(|t| t.duration_since(first_audio_at).as_millis() as u64)
                    .unwrap_or(0);
                let cer = asr_log::character_error_rate(&final_text, reference) * 100.0;
                tap_ttfts.push(tap_ttft);
                audio_ttfts.push(audio_ttft);
                cers.push(cer);
                println!(
                    "  [{}] {:18} tap_ttft={:4}ms  audio_ttft={:4}ms  raw_cer={:5.2}%",
                    arm.name, sample_id, tap_ttft, audio_ttft, cer
                );
            }

            tap_ttfts.sort_unstable();
            audio_ttfts.sort_unstable();
            let avg_tap = tap_ttfts.iter().sum::<u64>() / tap_ttfts.len().max(1) as u64;
            let avg_audio = audio_ttfts.iter().sum::<u64>() / audio_ttfts.len().max(1) as u64;
            let p50_tap = tap_ttfts[tap_ttfts.len() / 2];
            let p50_audio = audio_ttfts[audio_ttfts.len() / 2];
            let avg_cer = cers.iter().sum::<f64>() / cers.len().max(1) as f64;
            println!(
                "SUMMARY {:28} | Tap-TTFT avg={:4}ms p50={:4}ms | Audio-TTFT avg={:4}ms p50={:4}ms | raw_cer_avg={:5.2}%\n",
                arm.name, avg_tap, p50_tap, avg_audio, p50_audio, avg_cer
            );
        }
    }
}

mod media_cleanup {
    use super::*;
    use orchest_storage::{ObjectStore, ObjectStoreError};
    use std::sync::{Mutex, atomic::AtomicBool};

    #[derive(Default)]
    struct Store {
        objects: Mutex<HashMap<String, Vec<u8>>>,
        fail_delete: AtomicBool,
    }

    #[async_trait::async_trait]
    impl ObjectStore for Store {
        async fn put_object(
            &self,
            key: &str,
            bytes: Vec<u8>,
            _: &str,
        ) -> std::result::Result<(), ObjectStoreError> {
            self.objects.lock().unwrap().insert(key.into(), bytes);
            Ok(())
        }
        async fn get_object(&self, key: &str) -> std::result::Result<Vec<u8>, ObjectStoreError> {
            Ok(self.objects.lock().unwrap()[key].clone())
        }
        async fn delete_object(&self, key: &str) -> std::result::Result<(), ObjectStoreError> {
            if self.fail_delete.swap(false, Ordering::SeqCst) {
                return Err(ObjectStoreError::UnsupportedDialect(
                    "injected failure".into(),
                ));
            }
            self.objects.lock().unwrap().remove(key);
            Ok(())
        }
        fn presigned_url(&self, key: &str, _: Duration) -> String {
            self.public_url(key)
        }
        fn public_url(&self, key: &str) -> String {
            format!("{}/{key}", self.public_base())
        }
        fn public_base(&self) -> &str {
            "https://media.invalid"
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    fn upload(s: &Server) -> RequestBuilder {
        s.req("POST", "media/images").multipart(
            multipart::Form::new().part("file", multipart::Part::bytes(PNG).file_name("note.png")),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn afterthought_restore_keeps_photo_bytes_and_attachment_identity() {
        let storage = storage::MediaStorage::with_store(Arc::new(Store::default()));
        let mut fixture = Model::new();
        fixture.mock = Some(Box::new(model));
        let s = server_with_storage(fixture, 65536, Some(storage.clone())).await;
        let image = check(upload(&s), 201).await;
        let id = string(&image, "id");
        let note = check(
            s.req("POST", "fragments")
                .json(&json!({"content":"photo","media_ids":[id]})),
            201,
        )
        .await;
        let token = Uuid::new_v4();
        let note_id = string(&note, "id");
        check(
            s.req(
                "DELETE",
                &format!("afterthoughts/{note_id}/move?expected_version=1&token={token}"),
            ),
            204,
        )
        .await;
        media::cleanup_batch(&s.app.db, &storage).await.unwrap();
        let restored = s.post(&format!("afterthoughts/{token}"), json!({})).await;
        assert_eq!(restored["media"][0]["id"], id);
        let key: String = sqlx::query_scalar("SELECT object_key FROM fragment_media WHERE id=$1")
            .bind(id)
            .fetch_one(&s.app.db)
            .await
            .unwrap();
        assert_eq!(storage.get_object(&key).await.unwrap(), PNG);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleanup_follows_commit_and_retries_failed_deletes() {
        let store = Arc::new(Store::default());
        let storage = storage::MediaStorage::with_store(store.clone());
        let mut fixture = Model::new();
        fixture.mock = Some(Box::new(model));
        let s = server_with_storage(fixture, 65536, Some(storage.clone())).await;
        let pool = &s.app.db;
        let image = check(upload(&s), 201).await;
        let id = string(&image, "id");
        let key: String = sqlx::query_scalar("SELECT object_key FROM fragment_media WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        let note = check(
            s.req("POST", "fragments")
                .json(&json!({"content":"photo","media_ids":[id]})),
            201,
        )
        .await;
        let note = s.wait_for_analysis(&note, &s.token).await;
        let path = format!("fragments/{}", string(&note, "id"));

        let stale = check(
            s.req("DELETE", &path).query(&[("expected_version", 2)]),
            409,
        )
        .await;
        assert_eq!(stale["current"]["media"][0]["id"], id);
        media::cleanup_batch(pool, &storage).await.unwrap();
        assert_eq!(storage.get_object(&key).await.unwrap(), PNG);
        assert!(s.app.image_cache.get(id).is_some());
        assert_eq!(s.get(&path).await["media"][0]["id"], id);

        sqlx::raw_sql("CREATE FUNCTION reject_delete() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'reject delete'; END; $$;
            CREATE TRIGGER reject_delete BEFORE DELETE ON fragments FOR EACH ROW EXECUTE FUNCTION reject_delete()")
            .execute(pool).await.unwrap();
        check(
            s.req("DELETE", &path).query(&[("expected_version", 1)]),
            500,
        )
        .await;
        media::cleanup_batch(pool, &storage).await.unwrap();
        assert_eq!(storage.get_object(&key).await.unwrap(), PNG);
        assert!(s.app.image_cache.get(id).is_some());
        assert_eq!(s.get(&path).await["media"][0]["id"], id);

        sqlx::query("DROP TRIGGER reject_delete ON fragments")
            .execute(pool)
            .await
            .unwrap();
        check(
            s.req("DELETE", &path).query(&[("expected_version", 1)]),
            204,
        )
        .await;
        assert!(s.app.image_cache.get(id).is_none());
        store.fail_delete.store(true, Ordering::SeqCst);
        media::cleanup_batch(pool, &storage).await.unwrap();
        assert_eq!(storage.get_object(&key).await.unwrap(), PNG);
        sqlx::query("UPDATE media_cleanup SET retry_at=now()")
            .execute(pool)
            .await
            .unwrap();
        media::cleanup_batch(pool, &storage).await.unwrap();
        assert!(store.objects.lock().unwrap().is_empty());

        sqlx::query("ALTER TABLE fragment_media ADD CONSTRAINT reject_upload CHECK (false)")
            .execute(pool)
            .await
            .unwrap();
        check(upload(&s), 500).await;
        assert_eq!(store.objects.lock().unwrap().len(), 1);
        media::cleanup_batch(pool, &storage).await.unwrap();
        assert!(store.objects.lock().unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_saved_local_body_is_versioned_and_idempotent() {
    let s = server(model).await;
    let note = s.create("old").await;
    let id = string(&note, "id");
    let token = Uuid::new_v4();
    let path = format!("afterthoughts/{id}/move?token={token}&expected_version=");
    let body = json!({"content":"latest local edit"});
    check(s.req("POST", &format!("{path}9")).json(&body), 409).await;
    assert_eq!(s.get(&format!("fragments/{id}")).await["content"], "old");
    for _ in 0..2 {
        check(s.req("POST", &format!("{path}1")).json(&body), 200).await;
    }
    assert_eq!(s.get("afterthoughts").await[0]["text"], "latest local edit");
    let restored = s.post(&format!("afterthoughts/{token}"), json!({})).await;
    assert_eq!(restored["content"], "latest local edit");
    assert_eq!(restored["id"], note["id"]);
    assert_eq!(restored["content_version"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn afterthoughts_keep_identity_and_expire_with_media() {
    let s = server(model).await;
    let note = s.create("想起一场雨").await;
    let id = string(&note, "id");
    let token = Uuid::new_v4();
    let path = format!("afterthoughts/{id}/move?token={token}&expected_version=");
    check(s.req("DELETE", &format!("{path}99")), 409).await;
    check(s.req("DELETE", &format!("{path}1")), 204).await;
    check(s.req("DELETE", &format!("{path}1")), 204).await;
    check(s.req("GET", &format!("fragments/{id}")), 404).await;
    assert_eq!(s.get("afterthoughts").await[0]["text"], note["content"]);
    let other = s
        .client
        .post(format!("{}/api/v1/afterthoughts/{token}", s.url))
        .bearer_auth(&s.other);
    check(other, 404).await;
    let restored = s.post(&format!("afterthoughts/{token}"), json!({})).await;
    assert_eq!(restored["created_at"], note["created_at"]);
    assert_eq!(restored["id"], note["id"]);
    assert_eq!(restored["content_version"], 2);
    assert_eq!(s.get("afterthoughts").await, json!([]));
    check(s.req("DELETE", &format!("{path}1")), 409).await;
    check(s.req("DELETE", &format!("{path}2")), 204).await;
    check(s.req("DELETE", &format!("afterthoughts/{token}")), 204).await;
    check(s.req("POST", &format!("afterthoughts/{token}")), 404).await;
    let note = s.create("第二条").await;
    let id = string(&note, "id");
    sqlx::query("INSERT INTO fragment_media(id,account_id,fragment_id,kind,object_key,mime_type,size_bytes,sha256) VALUES ('photo',$1,$2,'image','test-key','image/png',1,'test')").bind(A).bind(id).execute(&s.app.db).await.unwrap();
    check(
        s.req(
            "DELETE",
            &format!("afterthoughts/{id}/move?token={token}&expected_version=1"),
        ),
        204,
    )
    .await;
    assert_eq!(s.get("afterthoughts").await[0]["images"], 1);
    sqlx::query("UPDATE afterthoughts SET deleted_at=now()-interval '30 days'")
        .execute(&s.app.db)
        .await
        .unwrap();
    assert_eq!(s.get("afterthoughts").await, json!([]));
    check(s.req("POST", &format!("afterthoughts/{token}")), 404).await;
    afterthoughts::expire_now(&s.app.db).await;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT object_key FROM media_cleanup")
            .fetch_one(&s.app.db)
            .await
            .unwrap(),
        "test-key"
    );
}
