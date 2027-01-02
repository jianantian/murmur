use super::*;
mod enrichment;
use axum::extract::Multipart;
#[cfg(test)]
pub(crate) use enrichment::run_one;
pub(super) use enrichment::worker;
pub fn routes() -> Router<App> {
    Router::new()
        .route("/fragments", get(list).post(create))
        .route("/fragments/voice", post(voice))
        .route(
            "/fragments/voice/opus",
            post(opus_voice).layer(DefaultBodyLimit::max(2 << 20)),
        )
        .route("/fragments/reprocess-failed", post(batch))
        .route("/fragments/{id}", get(fetch).patch(update).delete(remove))
        .route("/fragments/{id}/reprocess", post(reprocess))
        .route("/fragments/{id}/spine-participation", put(participation))
}
async fn list(State(app): State<App>, Extension(Account(a)): User, Query(q): Params) -> Reply {
    page(&app, &a, "fragments", &q).await
}
async fn fetch(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    app.db(async |db| {
        let mut item = get_item(db, &a, "fragments", &k).await?;
        media::attach_to_fragments(&app, db, &a, std::slice::from_mut(&mut item)).await?;
        Ok(item)
    })
    .await
    .map(response)
}
#[derive(Deserialize)]
struct Update {
    expected_version: Option<i64>,
    content: String,
}
fn expected_version(value: Option<i64>) -> Result<i64> {
    match value {
        None => Err(detail(428, "expected_version required")),
        Some(version) if version > 0 => Ok(version),
        _ => Err(detail(422, "expected_version must be positive")),
    }
}

async fn version_conflict(
    app: &App,
    db: &mut PgConnection,
    account: &str,
    mut current: V,
) -> Result<Error> {
    media::attach_to_fragments(app, db, account, std::slice::from_mut(&mut current)).await?;
    Ok(Error(
        409,
        json!({"code":"content_version_conflict","current":response(current).0}),
    ))
}

async fn update(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Body(b): Body<Update>,
) -> Reply {
    length("content", &b.content, true, usize::MAX)?;
    let mut item = app
        .write(&a, async |db| {
            let current = get_item(db, &a, "fragments", &k).await?;
            let expected = expected_version(b.expected_version)?;
            // Retrying a committed edit after a lost response must not enqueue a second analysis.
            if current["content"] == b.content {
                return Ok(current);
            }
            let changed = execute(
                db,
                "UPDATE fragments SET content=$1, content_version=content_version+1, updated_at=$2,
             enrichment_status='pending', enrichment_error='', enrichment_attempts=0,
             enrichment_until='-infinity', enrichment_token=NULL,
             title='', tags='[]', entities='[]', content_type='', sentiment='', has_todo=false,
             has_time_info=false, confidence=0, thread_id=NULL
             WHERE account_id=$3 AND id=$4 AND content_version=$5",
                params![&b.content, Utc::now(), &a, &k, expected],
            )
            .await?;
            if changed == 0 {
                return Err(version_conflict(&app, db, &a, current).await?);
            }
            if let Some(old) = current["thread_id"].as_str() {
                recount(db, &a, old).await?;
            }
            asr_log::record_post_save_edit(db, &a, &k, &b.content).await;
            spines::withdraw(db, &a).await?;
            get_item(db, &a, "fragments", &k).await
        })
        .await?;
    app.asr_cache.invalidate(&a);
    app.db(async |db| {
        media::attach_to_fragments(&app, db, &a, std::slice::from_mut(&mut item)).await
    })
    .await?;
    Ok(response(item))
}
async fn remove(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Query(params): Params,
) -> Result<StatusCode> {
    let removed = app
        .write(&a, async |db| {
            let item = get_item(db, &a, "fragments", &k).await?;
            let expected = expected_version(
                params
                    .get("expected_version")
                    .map(|raw| raw.parse::<i64>())
                    .transpose()
                    .map_err(|_| detail(422, "invalid expected_version"))?,
            )?;
            if item["content_version"] != expected {
                return Err(version_conflict(&app, db, &a, item).await?);
            }
            let removed = media::delete_for_fragment(db, &a, &k).await?;
            execute(
                db,
                "DELETE FROM fragments WHERE account_id=$1 AND id=$2",
                params![&a, &k],
            )
            .await?;
            if let Some(t) = item["thread_id"].as_str() {
                recount(db, &a, t).await?
            }
            spines::withdraw(db, &a).await?;
            Ok(removed)
        })
        .await?;
    for id in removed {
        app.image_cache.remove(&id);
    }
    app.asr_cache.invalidate(&a);
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Participation {
    enabled: bool,
}
async fn participation(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Body(body): Body<Participation>,
) -> Reply {
    app.write(&a, async |db| {
        execute(
            db,
            "UPDATE fragments SET spine_analysis_enabled=$1, updated_at=$2 WHERE account_id=$3 AND
             id=$4",
            params![body.enabled, Utc::now(), a, k],
        )
        .await?;
        let mut v = get_item(db, &a, "fragments", &k).await?;
        media::attach_to_fragments(&app, db, &a, std::slice::from_mut(&mut v)).await?;
        spines::withdraw(db, &a).await?;
        Ok(response(v))
    })
    .await
}
fn key(h: &HeaderMap) -> Result<Option<&str>> {
    h.get("idempotency-key")
        .map(|v| {
            v.to_str()
                .ok()
                .filter(|s| canonical(s, 4))
                .ok_or_else(|| detail(400, "Invalid Idempotency-Key"))
        })
        .transpose()
}
async fn replay(
    db: &mut PgConnection,
    a: &str,
    key: Option<&str>,
    digest: &str,
) -> Result<Option<V>> {
    let Some(key) = key else { return Ok(None) };
    let Some(v) = one(
        db,
        "SELECT request_hash,resource_id FROM idempotency_keys WHERE account_id=$1 AND key=$2",
        params![a, key],
    )
    .await?
    else {
        return Ok(None);
    };
    if v["request_hash"] == digest
        && let Some(item) = one(
            db,
            "SELECT * FROM fragments WHERE account_id=$1 AND id=$2",
            params![a, string(&v, "resource_id")],
        )
        .await?
    {
        return Ok(Some(item));
    }
    Err(detail(409, "Idempotency key was already used"))
}
fn repeated(v: V) -> Response {
    (
        StatusCode::CREATED,
        [("Idempotency-Replayed", "true")],
        response(v),
    )
        .into_response()
}
#[derive(Deserialize)]
struct Capture {
    #[serde(default)]
    content: String,
    #[serde(default = "text")]
    input_type: String,
    #[serde(default)]
    voice_session_ids: Vec<String>,
    #[serde(default)]
    media_ids: Vec<String>,
    #[serde(default)]
    created_at: Option<String>,
}
fn text() -> String {
    "text".into()
}
fn parse_created_at(raw: Option<&str>) -> Result<Option<chrono::DateTime<Utc>>> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = chrono::DateTime::parse_from_rfc3339(raw)
        .map_err(|_| detail(422, "created_at must be a valid RFC 3339 timestamp"))?
        .to_utc();
    if parsed > Utc::now() + chrono::Duration::minutes(5) {
        return Err(detail(422, "created_at cannot be in the future"));
    }
    Ok(Some(parsed))
}
async fn create(
    State(app): State<App>,
    Extension(Account(a)): User,
    h: HeaderMap,
    Body(b): Body<Capture>,
) -> Result<Response> {
    if b.media_ids.is_empty() {
        length("content", &b.content, true, usize::MAX)?;
    } else if b.media_ids.len() > media::MAX_FRAGMENT_IMAGES {
        return Err(detail(422, "Too many images attached to one fragment"));
    }
    if !matches!(b.input_type.as_str(), "text" | "voice" | "image" | "link") {
        return Err(pattern(
            "input_type",
            &b.input_type,
            "^(text|voice|image|link)$",
        ));
    }
    let created_at = parse_created_at(b.created_at.as_deref())?;
    let mut digest_body = json!({"content":b.content,"input_type":b.input_type});
    if !b.media_ids.is_empty() {
        digest_body["media_ids"] = json!(b.media_ids);
    }
    if let Some(ts) = created_at {
        digest_body["created_at"] = json!(ts.to_rfc3339());
    }
    let digest = hash(digest_body.to_string());
    save(
        &app,
        &a,
        key(&h)?,
        &digest,
        &b.content,
        &b.input_type,
        &b.voice_session_ids,
        &b.media_ids,
        created_at,
    )
    .await
}
async fn voice(
    State(app): State<App>,
    Extension(Account(a)): User,
    h: HeaderMap,
    form: std::result::Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Result<Response> {
    let key = key(&h)?;
    let missing = || {
        issue(
            "body",
            "file",
            "missing",
            "Field required",
            V::Null,
            V::Null,
        )
    };
    let mut form = form.map_err(|_| missing())?;
    while let Some(mut f) = form.next_field().await.map_err(|_| invalid())? {
        if f.name() != Some("file") || f.file_name().is_none() {
            continue;
        }
        let Some(format) = audio_format(f.file_name().unwrap()) else {
            return Err(detail(415, "Unsupported audio format"));
        };
        let mut bytes = vec![];
        while let Some(chunk) = f.chunk().await.map_err(|_| invalid())? {
            if bytes.len() + chunk.len() > app.voice_max {
                return Err(detail(413, "Audio file is too large"));
            }
            bytes.extend_from_slice(&chunk)
        }
        if bytes.is_empty() {
            return Err(detail(400, "Empty audio file"));
        }
        return transcribe_voice(
            &app,
            &a,
            key,
            &bytes,
            Some(format),
            asr_log::backflow_enabled(&h),
            asr_log::client_platform(&h),
        )
        .await;
    }
    Err(missing())
}

async fn opus_voice(
    State(app): State<App>,
    Extension(Account(a)): User,
    h: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response> {
    transcribe_voice(
        &app,
        &a,
        key(&h)?,
        &body,
        None,
        asr_log::backflow_enabled(&h),
        asr_log::client_platform(&h),
    )
    .await
}

async fn transcribe_voice(
    app: &App,
    a: &str,
    key: Option<&str>,
    bytes: &[u8],
    format: Option<galac_voice::Format>,
    allow_backflow: bool,
    platform: &'static str,
) -> Result<Response> {
    use galac_voice::{Format, transport};
    let encoding = format.map(|f| f.name()).unwrap_or(transport::CODEC);
    let digest = format!(
        "{:x}",
        Sha256::new()
            .chain_update(format!("voice:{encoding}:"))
            .chain_update(bytes)
            .finalize()
    );
    if let Some(item) = app.db(async |db| replay(db, a, key, &digest).await).await? {
        return Ok(repeated(item));
    }
    let started_at = std::time::Instant::now();
    let decoded;
    let mut decode_ms: Option<u64> = None;
    let (audio, format) = if let Some(format) = format {
        (bytes, format)
    } else {
        let decode_start = std::time::Instant::now();
        let limit = app.voice_max.min(220 * 16000 * 2 + 44);
        let encoded = bytes.to_vec();
        decoded = tokio::task::spawn_blocking(move || transport::decompress_wav(&encoded, limit))
            .await
            .map_err(|_| detail(500, "Audio decoding failed"))?
            .map_err(|e| match e {
                transport::Error::TooLong => detail(413, "Audio file is too large"),
                _ => detail(400, "Invalid Opus audio"),
            })?;
        decode_ms = Some(decode_start.elapsed().as_millis() as u64);
        (decoded.as_slice(), Format::Wav)
    };
    let (personalization, _) = asr_log::load_personalization(
        app,
        a,
        app.model.hotword_weight(),
        app.model.context_enabled(),
    )
    .await;
    let asr_start = std::time::Instant::now();
    let text = app
        .model
        .transcribe_with_context(
            audio,
            format,
            &personalization.hotwords,
            personalization.context.as_deref(),
        )
        .await?;
    let transcribe_ms = asr_start.elapsed().as_millis() as u64;
    if text.trim().is_empty() {
        return Err(detail(422, "No speech detected in audio"));
    }
    let total_ms = started_at.elapsed().as_millis() as u64;
    let (resp, saved_id) =
        save_returning_id(app, a, key, &digest, &text, "voice", &[], &[], None).await?;
    if let Some(frag_id) = saved_id {
        let utterance_id = id();
        let ext = format.name().to_owned();
        let content_type = match format {
            Format::Wav => "audio/wav",
            Format::Mp3 => "audio/mpeg",
            Format::Aac => "audio/aac",
            Format::Opus => "audio/ogg",
            Format::Pcm16Le => "audio/pcm",
            _ => "audio/mp4",
        }
        .to_owned();
        let duration_ms = match format {
            Format::Wav => asr_log::wav_duration_ms(audio),
            Format::Pcm16Le => {
                ((audio.len() as u64) * 1000 / (16_000 * 2)).min(i32::MAX as u64) as i32
            }
            _ => 0,
        };
        let metrics = json!({
            "platform": platform,
            "decode_ms": decode_ms,
            "transcribe_ms": transcribe_ms,
            "total_ms": total_ms,
            "hotword_count": personalization.hotwords.len(),
            "has_context": personalization.context.is_some(),
        });
        tracing::info!(
            utterance_id = %utterance_id,
            platform,
            model = %app.model.batch_model(),
            audio_ms = duration_ms,
            decode_ms = decode_ms,
            transcribe_ms = transcribe_ms,
            total_ms = total_ms,
            bytes = audio.len(),
            hotword_count = personalization.hotwords.len(),
            has_context = personalization.context.is_some(),
            backflow = allow_backflow,
            "asr_batch_completed"
        );
        if allow_backflow {
            let rec = asr_log::UtteranceRecord {
                id: utterance_id,
                account_id: a.to_owned(),
                fragment_id: Some(frag_id),
                audio_codec: ext.clone(),
                audio_ext: ext,
                content_type,
                sample_rate: 16_000,
                duration_ms,
                entry_mode: "batch",
                streaming_model: String::new(),
                streaming_text: None,
                batch_model: app.model.batch_model().to_owned(),
                batch_text: Some(text.clone()),
                segments: json!([]),
                metrics,
                initial_text: text.clone(),
                final_text: Some(text),
                was_edited: Some(false),
                cer: Some(0.0),
                outcome: "submitted",
            };
            asr_log::record_and_backflow(app.clone(), rec, audio.to_vec()).await;
        }
    }
    Ok(resp)
}
#[allow(clippy::too_many_arguments)]
async fn save(
    app: &App,
    a: &str,
    key: Option<&str>,
    digest: &str,
    content: &str,
    kind: &str,
    voice_session_ids: &[String],
    media_ids: &[String],
    created_at: Option<chrono::DateTime<Utc>>,
) -> Result<Response> {
    let (resp, _) = save_returning_id(
        app,
        a,
        key,
        digest,
        content,
        kind,
        voice_session_ids,
        media_ids,
        created_at,
    )
    .await?;
    Ok(resp)
}
#[allow(clippy::too_many_arguments)]
async fn save_returning_id(
    app: &App,
    a: &str,
    key: Option<&str>,
    digest: &str,
    content: &str,
    kind: &str,
    voice_session_ids: &[String],
    media_ids: &[String],
    created_at: Option<chrono::DateTime<Utc>>,
) -> Result<(Response, Option<String>)> {
    // New clients already send their local UUID. Replay resolves pre-v8 keys
    // to the original server ID before an insert is attempted.
    let k = key.map_or_else(id, str::to_owned);
    let now_ts = Utc::now();
    let created_ts = created_at.unwrap_or(now_ts);
    let (v, repeated_key) = app
        .write(a, async |db| {
            if let Some(mut v) = replay(db, a, key, digest).await? {
                media::attach_to_fragments(app, db, a, std::slice::from_mut(&mut v)).await?;
                return Ok((v, true));
            }
            let inserted = execute(
                db,
                "INSERT INTO fragments(account_id, id, content, input_type, created_at, updated_at)
             VALUES($1, $2, $3, $4, $5, $6) ON CONFLICT (account_id,id) DO NOTHING",
                params![a, k, content, kind, created_ts, now_ts],
            )
            .await?;
            if inserted == 0 {
                return Err(detail(409, "Record ID already exists"));
            }
            asr_log::link_submitted(db, a, &k, voice_session_ids, content).await;
            media::bind_to_fragment(db, a, &k, media_ids).await?;
            if let Some(key) = key {
                execute(
                    db,
                    "INSERT INTO idempotency_keys(account_id, key, request_hash, resource_id,
             created_at) VALUES($1, $2, $3, $4, $5)",
                    params![a, key, digest, k, now_ts],
                )
                .await?;
            }
            let mut item = get_item(db, a, "fragments", &k).await?;
            media::attach_to_fragments(app, db, a, std::slice::from_mut(&mut item)).await?;
            Ok((item, false))
        })
        .await?;
    if repeated_key {
        return Ok((repeated(v), None));
    }
    app.asr_cache.invalidate(a);
    let resp = (StatusCode::CREATED, response(v)).into_response();
    Ok((resp, Some(k)))
}
async fn reprocess(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    let mut enriched = enrichment::manual(&app, &a, &k, None).await?;
    app.db(async |db| {
        media::attach_to_fragments(&app, db, &a, std::slice::from_mut(&mut enriched)).await
    })
    .await?;
    Ok(response(enriched))
}
async fn batch(State(app): State<App>, Extension(Account(a)): User, Query(q): Params) -> Reply {
    let stale = Utc::now() - chrono::Duration::minutes(10);
    let pending = app
        .db(async |db| {
            rows(
                db,
                "SELECT * FROM fragments WHERE account_id=$1 AND (enrichment_status='failed' OR
             (enrichment_status='pending' AND updated_at<$2)) ORDER BY created_at LIMIT $3",
                params![a, stale, limit(&q)? as i64],
            )
            .await
        })
        .await?;
    let mut items = vec![];
    for v in pending {
        items.push(
            enrichment::manual(&app, &a, string(&v, "id"), v["content_version"].as_i64()).await?,
        )
    }
    let done = items
        .iter()
        .filter(|v| v["enrichment_status"] == "done")
        .count();
    Ok(response(
        json!({"processed":items.len(),"succeeded":done,"failed":items.len()-done,"items":items}),
    ))
}
impl Command for Update {
    const REQUIRED: &'static [&'static str] = &["content"];
}
impl Command for Participation {
    const REQUIRED: &'static [&'static str] = &["enabled"];
}
impl Command for Capture {
    const REQUIRED: &'static [&'static str] = &["content"];
    const OPTIONAL: &'static [&'static str] = &["input_type", "created_at"];
}
