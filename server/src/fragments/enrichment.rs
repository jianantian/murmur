//! The pending fragment is the durable job. A lease identifies one attempt at one version.
use super::*;

struct Job {
    account: String,
    key: String,
    content: String,
    version: i64,
    token: String,
}

async fn claim(pool: &sqlx::PgPool) -> Result<Option<Job>> {
    let token = id();
    let row: Option<(String, String, String, i64, bool)> = sqlx::query_as(
        "WITH candidate AS (
           SELECT account_id,id FROM fragments
           WHERE enrichment_status='pending' AND enrichment_until<=now()
           ORDER BY enrichment_until,created_at LIMIT 1 FOR UPDATE SKIP LOCKED
         )
         UPDATE fragments f SET
           enrichment_status=CASE WHEN enrichment_attempts>=3 THEN 'failed' ELSE 'pending' END,
           enrichment_error=CASE WHEN enrichment_attempts>=3 THEN 'Analysis lease expired' ELSE '' END,
           enrichment_token=CASE WHEN enrichment_attempts>=3 THEN NULL ELSE $1 END,
           enrichment_until=now()+interval '2 minutes',
           enrichment_attempts=least(3,enrichment_attempts+1)
         FROM candidate c WHERE f.account_id=c.account_id AND f.id=c.id
         RETURNING f.account_id,f.id,f.content,f.content_version,f.enrichment_status='pending'"
    )
    .bind(&token)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(account, key, content, version, active)| {
        active.then_some(Job {
            account,
            key,
            content,
            version,
            token,
        })
    }))
}

pub(crate) async fn worker(app: App) {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        while tasks.len() < 4 {
            match claim(&app.db).await {
                Ok(Some(job)) => {
                    let app = app.clone();
                    tasks.spawn(async move { run(&app, job).await.map(|_| ()) });
                }
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!(status = e.0, "analysis claim failed");
                    break;
                }
            }
        }
        tokio::select! {
            result = tasks.join_next(), if !tasks.is_empty() => {
                if !matches!(result,Some(Ok(Ok(())))) {
                    tracing::warn!("analysis task interrupted");
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

#[cfg(test)]
pub(crate) async fn run_one(app: &App) -> Result<bool> {
    let Some(job) = claim(&app.db).await? else {
        return Ok(false);
    };
    run(app, job).await?;
    Ok(true)
}

pub(super) async fn manual(app: &App, a: &str, k: &str, batch_version: Option<i64>) -> Result<V> {
    let token = id();
    let row: Option<(String, i64)> = sqlx::query_as(
        "UPDATE fragments SET enrichment_status='pending',enrichment_error='',
         enrichment_attempts=1,enrichment_token=$3,enrichment_until=now()+interval '2 minutes'
         WHERE account_id=$1 AND id=$2 AND ($4::bigint IS NULL OR (
            content_version=$4 AND (enrichment_status='failed' OR
                (enrichment_status='pending' AND enrichment_until<=now()))))
         RETURNING content,content_version",
    )
    .bind(a)
    .bind(k)
    .bind(&token)
    .bind(batch_version)
    .fetch_optional(&app.db)
    .await?;
    if let Some((content, version)) = row {
        let job = Job {
            account: a.into(),
            key: k.into(),
            content,
            version,
            token,
        };
        if let Some(item) = run(app, job).await? {
            return Ok(item);
        }
    }
    app.db(async |db| get_item(db, a, "fragments", k).await)
        .await
}

async fn run(app: &App, job: Job) -> Result<Option<V>> {
    let a = &job.account;
    let k = &job.key;
    // Keep network calls outside the write transaction. An interrupted task
    // becomes eligible again when its lease expires.
    let Ok(result) = tokio::time::timeout(Duration::from_secs(90), analyze(app, &job)).await else {
        return Ok(None);
    };
    app.write(a, async |db| {
        let Some(previous) = one(
            db,
            "SELECT thread_id FROM fragments WHERE account_id=$1 AND id=$2
             AND content_version=$3 AND enrichment_token=$4 AND enrichment_until>now()
             AND enrichment_status='pending' FOR UPDATE",
            params![a, k, job.version, job.token],
        )
        .await?
        else {
            return Ok(None);
        };
        match result {
            Err(err) => {
                execute(
                    db,
                    "UPDATE fragments SET enrichment_status='failed',enrichment_error=$1,
                    updated_at=now(),enrichment_token=NULL WHERE account_id=$2 AND id=$3",
                    params![
                        err.1["error"].as_str().unwrap_or("AI processing failed"),
                        a,
                        k
                    ],
                )
                .await?;
            }
            Ok(None) => {
                execute(
                    db,
                    "UPDATE fragments SET enrichment_status='done',enrichment_error='',
                    updated_at=now(),enrichment_token=NULL WHERE account_id=$1 AND id=$2",
                    params![a, k],
                )
                .await?;
            }
            Ok(Some((r, tags))) => {
                apply(db, a, k, previous["thread_id"].as_str(), r, tags).await?;
            }
        }
        get_item(db, a, "fragments", k).await.map(Some)
    })
    .await
    .inspect(|saved| {
        if saved.is_some() {
            app.asr_cache.invalidate(a);
        }
    })
}

async fn analyze(app: &App, job: &Job) -> Result<Option<(V, Vec<String>)>> {
    let a = &job.account;
    let images = media::load_base64_for_fragment(app, a, &job.key).await?;
    let content = job.content.trim();
    if content.is_empty() && images.is_empty() {
        return Ok(None);
    }
    let titles = library::titles(app, a).await?;
    let context = if titles.is_empty() {
        include_str!("../prompts/threads_context_empty.txt").to_string()
    } else {
        include_str!("../prompts/threads_context_template.txt").replace("{threads_list}", &titles)
    };
    let effective_content = if content.is_empty() {
        "（用户仅上传了图片，未附文字，请结合图片内容提炼标题、标签与话题）"
    } else {
        content
    };
    let user = include_str!("../prompts/fragment_analysis_user.txt")
        .replace("{threads_context}", &context)
        .replacen("{content}", effective_content, 1);
    let result = app
        .model
        .analyze_with_images(
            include_str!("../prompts/fragment_analysis_system.txt"),
            user,
            &images,
            true,
        )
        .await;
    let r = result?;
    if !r.is_object() || r.as_object().unwrap().is_empty() {
        return Err(ai("LLM returned an empty or invalid JSON result"));
    }
    let tags: Vec<String> = serde_json::from_value(r.get("tags").cloned().unwrap_or(json!([])))
        .map_err(|_| ai("Invalid tags"))?;
    Ok(Some((r, tags)))
}

async fn apply(
    db: &mut PgConnection,
    a: &str,
    k: &str,
    old: Option<&str>,
    r: V,
    tags: Vec<String>,
) -> Result<()> {
    let suggestion = &r["thread_suggestion"];
    let title = string(suggestion, "title");
    let target = string(suggestion, "thread_id");
    let stamp = Utc::now();
    let thread = match string(suggestion, "action") {
        "assign"
            if one(
                db,
                "SELECT id FROM threads WHERE account_id=$1 AND id=$2",
                params![a, target],
            )
            .await?
            .is_some() =>
        {
            Some(target.to_string())
        }
        "create" if !title.is_empty() => {
            let t = id();
            execute(db, "INSERT INTO threads(account_id,id,title,created_at,updated_at) VALUES($1,$2,$3,$4,$5)", params![a, t, title, stamp, stamp]).await?;
            Some(t)
        }
        _ => None,
    };
    let fields = params![
        string(&r, "title"),
        json!(tags),
        json!(entities(&r["entities"])),
        string(&r, "content_type"),
        r["sentiment"].as_str().unwrap_or("neutral"),
        r["has_todo"] == true,
        r["has_time_info"] == true,
        r["confidence"].as_f64().unwrap_or_default(),
        thread,
        stamp,
        a,
        k
    ];
    execute(db, "UPDATE fragments SET title=$1, tags=$2, entities=$3, content_type=$4, sentiment=$5,
             has_todo=$6, has_time_info=$7, confidence=$8, thread_id=coalesce($9, thread_id),
             enrichment_status='done', enrichment_token=NULL, enrichment_error='', updated_at=$10 WHERE account_id=$11 AND
             id=$12", fields).await?;
    if let Some(t) = thread.as_deref()
        && Some(t) != old
    {
        if let Some(old) = old {
            recount(db, a, old).await?
        }
        recount(db, a, t).await?;
        execute(
            db,
            "UPDATE threads SET updated_at=$1 WHERE account_id=$2 AND id=$3",
            params![stamp, a, t],
        )
        .await?;
    }
    Ok(())
}

fn entities(v: &V) -> Vec<&str> {
    let mut names = vec![];
    for item in v.as_array().into_iter().flatten() {
        let name = item
            .as_str()
            .or_else(|| item["name"].as_str().filter(|s| !s.is_empty()))
            .or_else(|| item["text"].as_str())
            .unwrap_or("")
            .trim();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name)
        }
        if names.len() == 20 {
            break;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn claims_are_exclusive_and_crashes_have_a_retry_limit() {
        let schema = TestSchema::new().await;
        let pool = &schema.pool;
        sqlx::query(
            "INSERT INTO fragments(account_id,id,content,created_at,updated_at)
                     VALUES ('a','1','first',now(),now())",
        )
        .execute(pool)
        .await
        .unwrap();
        let (left, right) = tokio::join!(claim(pool), claim(pool));
        let mut jobs = left.unwrap().into_iter().chain(right.unwrap());
        let first = jobs.next().unwrap();
        assert!(jobs.next().is_none());
        for attempt in 1..=3 {
            sqlx::query("UPDATE fragments SET enrichment_until=now()-interval '1 second'")
                .execute(pool)
                .await
                .unwrap();
            let next = claim(pool).await.unwrap();
            if attempt < 3 {
                let job = next.unwrap();
                assert_ne!(job.token, first.token);
                assert_eq!(job.version, first.version);
            } else {
                assert!(next.is_none());
            }
        }
        let row: (String, i32, Option<String>) = sqlx::query_as(
            "SELECT enrichment_status,enrichment_attempts,enrichment_token FROM fragments",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(row, ("failed".into(), 3, None));
    }
}
