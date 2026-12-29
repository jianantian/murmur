use super::*;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/afterthoughts", get(list))
        .route(
            "/afterthoughts/{id}/move",
            axum::routing::delete(archive).post(archive_snapshot),
        )
        .route("/afterthoughts/{id}", post(restore).delete(purge))
}

async fn archive(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Query(q): Params,
) -> Result<StatusCode> {
    move_to_archive(app, a, k, q, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Snapshot {
    content: String,
}

impl Command for Snapshot {
    const REQUIRED: &'static [&'static str] = &["content"];
}

async fn archive_snapshot(
    State(app): State<App>,
    Extension(Account(account)): User,
    Path(id): Path<String>,
    Query(query): Params,
    Body(snapshot): Body<Snapshot>,
) -> Reply {
    move_to_archive(app, account, id, query, Some(snapshot.content)).await?;
    Ok(Json(V::Null))
}

// New clients send the saved body because an earlier edit may still be offline.
// The legacy DELETE route always archives the server version.
async fn move_to_archive(
    app: App,
    a: String,
    k: String,
    q: std::collections::HashMap<String, String>,
    content: Option<String>,
) -> Result<()> {
    let token = q
        .get("token")
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(invalid)?
        .to_string();
    let version = q
        .get("expected_version")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .ok_or_else(invalid)?;
    let ids = app.write(&a, async |db| {
        if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM afterthoughts WHERE account_id=$1 AND token=$2 AND fragment_id=$3)")
            .bind(&a).bind(&token).bind(&k).fetch_one(&mut *db).await? { return Ok(Vec::new()); }
        let item=get_item(db,&a,"fragments",&k).await?;
        if item["content_version"] != version { return Err(detail(409,"version conflict")); }
        if let Some(text)=&content && item["content"] != *text {
            length("content",text,true,usize::MAX)?;
        }
        let media: Vec<V> = sqlx::query_scalar("DELETE FROM fragment_media AS m WHERE account_id=$1 AND fragment_id=$2 RETURNING to_jsonb(m)")
            .bind(&a).bind(&k).fetch_all(&mut *db).await?;
        execute(db,"WITH moved AS (DELETE FROM fragments AS f WHERE account_id=$1 AND id=$2 RETURNING to_jsonb(f) AS source)
           INSERT INTO afterthoughts(account_id,token,fragment_id,source,attachments) SELECT $1,$3,$2,CASE WHEN $5::text IS NULL THEN source
             ELSE jsonb_set(source,'{content}',to_jsonb($5::text)) END,$4 FROM moved",
           params![&a,&k,token,json!(media),content]).await?;
        if let Some(t)=item["thread_id"].as_str(){recount(db,&a,t).await?;}
        spines::withdraw(db,&a).await?;
        Ok(media.iter().filter_map(|m|m["id"].as_str().map(str::to_owned)).collect())
    }).await?;
    for id in ids {
        app.image_cache.remove(&id);
    }
    Ok(())
}

async fn list(State(app): State<App>, Extension(Account(a)): User) -> Reply {
    let items=app.db(async |db| rows(db,"SELECT token, left(source->>'content',180) AS text,
      jsonb_array_length(attachments) AS images, floor(extract(epoch FROM deleted_at)*1000)::bigint AS deleted_ms
      FROM afterthoughts WHERE account_id=$1 AND deleted_at>now()-interval '720 hours' ORDER BY deleted_at DESC",params![a]).await).await?;
    Ok(response(json!(items)))
}

async fn restore(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(token): Path<String>,
) -> Reply {
    let item=app.write(&a, async |db| {
        let (id,source,media):(String,V,V)=sqlx::query_as("DELETE FROM afterthoughts WHERE account_id=$1 AND token=$2 AND deleted_at>now()-interval '720 hours' RETURNING fragment_id,source,attachments")
            .bind(&a).bind(&token).fetch_optional(&mut *db).await?.ok_or_else(|| detail(404,"not found"))?;
        // Keep identity and creation date. Invalidate pre-delete writes and recompute analysis.
        execute(db,"INSERT INTO fragments(account_id,id,content,input_type,created_at,updated_at,content_version,revision,spine_analysis_enabled,audio_url,image_url)
            SELECT account_id,id,content,input_type,created_at,now(),content_version+1,revision+1,spine_analysis_enabled,audio_url,image_url FROM jsonb_populate_record(NULL::fragments,$1)",params![source]).await?;
        execute(db,"INSERT INTO fragment_media SELECT * FROM jsonb_populate_recordset(NULL::fragment_media,$1)",params![media]).await?;
        spines::withdraw(db,&a).await?;
        let mut item=get_item(db,&a,"fragments",&id).await?;
        media::attach_to_fragments(&app,db,&a,std::slice::from_mut(&mut item)).await?;
        Ok(item)
    }).await?;
    Ok(response(item))
}

const DISPOSE:&str="WITH removed AS (DELETE FROM afterthoughts
 WHERE (account_id=$1 AND token=$2) OR ($1 IS NULL AND deleted_at<=now()-interval '720 hours') RETURNING attachments)
 INSERT INTO media_cleanup(object_key) SELECT m->>'object_key' FROM removed, jsonb_array_elements(attachments) m ON CONFLICT DO NOTHING";

async fn purge(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(token): Path<String>,
) -> Result<StatusCode> {
    app.write(&a, async |db| {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM afterthoughts WHERE account_id=$1 AND token=$2)",
        )
        .bind(&a)
        .bind(&token)
        .fetch_one(&mut *db)
        .await?;
        if !exists {
            return Err(detail(404, "not found"));
        }
        execute(db, DISPOSE, params![&a, token]).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn expire(pool: sqlx::PgPool) {
    loop {
        if let Err(e) = sqlx::query(DISPOSE)
            .bind(None::<String>)
            .bind(None::<String>)
            .execute(&pool)
            .await
        {
            tracing::warn!(error=%e,"afterthoughts_expiry_failed");
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[cfg(test)]
pub(crate) async fn expire_now(pool: &sqlx::PgPool) {
    sqlx::query(DISPOSE)
        .bind(None::<String>)
        .bind(None::<String>)
        .execute(pool)
        .await
        .unwrap();
}
