use super::*;
use chrono::{DateTime, Datelike, Days, NaiveDate, TimeZone};
use chrono_tz::Tz;
pub fn routes() -> Router<App> {
    Router::new()
        .route("/threads", get(threads))
        .route("/threads/{id}", get(thread))
        .route("/threads/{id}/refresh", post(refresh))
        .route("/threads/merge", post(merge))
        .route("/threads/merge-suggestions", get(suggestions))
        .route("/summaries", get(summaries))
        .route("/summaries/{id}", get(summary))
        .route("/summaries/generate", post(generate))
        .route("/summaries/today", get(today))
        .route("/summaries/this-week", get(week))
}
async fn threads(State(app): State<App>, Extension(Account(a)): User, Query(q): Params) -> Reply {
    page(&app, &a, "threads", &q).await
}
async fn summaries(State(app): State<App>, Extension(Account(a)): User, Query(q): Params) -> Reply {
    page(&app, &a, "summaries", &q).await
}
async fn summary(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    app.db(async |db| get_item(db, &a, "summaries", &k).await)
        .await
        .map(response)
}
pub async fn titles(app: &App, a: &str) -> Result<String> {
    let list = app
        .db(async |db| {
            rows(
            db,
            "SELECT id,title FROM threads WHERE account_id=$1 ORDER BY updated_at DESC LIMIT 50",
            params![a],
        ).await
        })
        .await?;
    Ok(list
        .iter()
        .map(|v| {
            format!(
                "- id: \"{}\", title: \"{}\"",
                string(v, "id"),
                string(v, "title")
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
async fn suggestions(State(app): State<App>, Extension(Account(a)): User) -> Reply {
    let list = titles(&app, &a).await?;
    let mut merges = vec![];
    if list.lines().count() >= 2
        && let Ok(r) = app
            .model
            .analyze(
                include_str!("prompts/thread_merge_system.txt"),
                format!("当前主题列表：\n{list}"),
                false,
            )
            .await
        && let Some(items) = r["merges"].as_array()
    {
        for item in items {
            if item["keep"].is_string() && item["remove"].is_string() {
                merges.push(json!({"keep":item["keep"],"remove":item["remove"],"reason":string(item,"reason")}))
            }
        }
    }
    Ok(response(json!(merges)))
}
async fn thread(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    app.db(async |db| {
        let mut v = get_item(db, &a, "threads", &k).await?;
        v["fragments"] =
            json!(rows(
            db,
            "SELECT id, content, title, tags, created_at FROM fragments WHERE account_id=$1 AND
             thread_id=$2 ORDER BY created_at",
            params![a, k]
        ).await?);
        Ok(response(v))
    })
    .await
}
fn bullets(rows: &[V]) -> String {
    rows.iter()
        .map(|v| format!("- {}", string(v, "content")))
        .collect::<Vec<_>>()
        .join("\n")
}
// The ordered sources and the previous output form one compare-and-set
// snapshot. A concurrent refresh of unchanged sources can also win.
async fn thread_snapshot(db: &mut PgConnection, a: &str, k: &str) -> Result<(V, Vec<V>)> {
    let thread = get_item(db, a, "threads", k).await?;
    let items = rows(
        db,
        "SELECT id,content_version,content FROM fragments
         WHERE account_id=$1 AND thread_id=$2 ORDER BY created_at,id",
        params![a, k],
    )
    .await?;
    Ok((thread, items))
}

async fn recalc(app: &App, a: &str, k: &str) -> Reply {
    let (thread, items) = app.db(async |db| thread_snapshot(db, a, k).await).await?;
    if items.is_empty() {
        return Ok(response(thread));
    }
    let user = format!(
        "主题：\"{}\"\n\n碎片内容：\n{}",
        string(&thread, "title"),
        bullets(&items)
    );
    let result = app
        .model
        .analyze(
            include_str!("prompts/thread_summary_system.txt"),
            user,
            false,
        )
        .await;
    let Some(summary) = result
        .as_ref()
        .ok()
        .and_then(|v| v["summary"].as_str())
        .filter(|s| !s.trim().is_empty())
    else {
        // Don't return a stale pre-inference view on failure.
        return app
            .db(async |db| get_item(db, a, "threads", k).await)
            .await
            .map(response);
    };
    app.write(a, async |db| {
        let (current, fresh) = thread_snapshot(db, a, k).await?;
        if current != thread || fresh != items {
            return Ok(current);
        }
        execute(
            db,
            "UPDATE threads SET summary=$1,updated_at=$2 WHERE account_id=$3 AND id=$4",
            params![summary, Utc::now(), a, k],
        )
        .await?;
        get_item(db, a, "threads", k).await
    })
    .await
    .map(response)
}
async fn refresh(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    recalc(&app, &a, &k).await
}
#[derive(Deserialize)]
struct Merge {
    keep_id: String,
    remove_id: String,
}
async fn merge(State(app): State<App>, Extension(Account(a)): User, Body(b): Body<Merge>) -> Reply {
    let (keep, remove) = (b.keep_id, b.remove_id);
    if keep == remove {
        return Err(detail(400, "Cannot merge a thread into itself"));
    }
    app.write(&a, async |db| {
        for k in [&keep, &remove] {
            get_item(db, &a, "threads", k).await?;
        }
        execute(
            db,
            "UPDATE fragments SET thread_id=$1 WHERE account_id=$2 AND thread_id=$3",
            params![&keep, &a, &remove],
        )
        .await?;
        recount(db, &a, &remove).await?;
        recount(db, &a, &keep).await?;
        execute(
            db,
            "UPDATE threads SET updated_at=$1 WHERE account_id=$2 AND id=$3",
            params![Utc::now(), a, keep],
        )
        .await?;
        Ok(())
    })
    .await?;
    recalc(&app, &a, &keep).await
}
#[derive(Deserialize)]
struct Generate {
    r#type: String,
    date: Option<String>,
    #[serde(default)]
    force: bool,
}
fn local(zone: Tz, day: NaiveDate, h: u32, m: u32) -> DateTime<Tz> {
    let at = day.and_hms_opt(h, m, 0).unwrap();
    // Midnight can be skipped by a daylight saving transition.
    (0..)
        .find_map(|n| {
            zone.from_local_datetime(&(at + chrono::Duration::minutes(n)))
                .earliest()
        })
        .unwrap()
}
async fn generate(
    State(app): State<App>,
    Extension(Account(a)): User,
    Body(b): Body<Generate>,
) -> Reply {
    let day = match b.date {
        None => Utc::now().with_timezone(&app.zone).date_naive(),
        Some(d) => NaiveDate::parse_from_str(&d, "%Y-%m-%d")
            .ok()
            .filter(|d| (1..=9999).contains(&d.year()))
            .ok_or_else(|| detail(400, "date must be YYYY-MM-DD"))?,
    };
    let weekly = match b.r#type.as_str() {
        "daily" => false,
        "weekly" => true,
        _ => return Err(detail(400, "type must be 'daily' or 'weekly'")),
    };
    period(&app, &a, day, weekly, b.force)
        .await?
        .map(response)
        .ok_or_else(|| detail(404, "No fragments found for the specified period"))
}
async fn today(State(app): State<App>, Extension(Account(a)): User) -> Reply {
    period(
        &app,
        &a,
        Utc::now().with_timezone(&app.zone).date_naive(),
        false,
        false,
    )
    .await?
    .map(response)
    .ok_or_else(|| detail(404, "No summary available for today"))
}
async fn week(State(app): State<App>, Extension(Account(a)): User) -> Reply {
    period(
        &app,
        &a,
        Utc::now().with_timezone(&app.zone).date_naive(),
        true,
        false,
    )
    .await?
    .map(response)
    .ok_or_else(|| detail(404, "No summary available for this week"))
}
struct Period<'a> {
    account: &'a str,
    kind: &'a str,
    key: &'a str,
    lo: DateTime<Utc>,
    hi: DateTime<Utc>,
}
impl Period<'_> {
    async fn snapshot(&self, db: &mut PgConnection) -> Result<(Vec<V>, Option<V>, Option<V>)> {
        let items = rows(
            db,
            "SELECT id, content FROM fragments WHERE account_id=$1 AND created_at>=$2 AND
             created_at<$3 ORDER BY created_at, id",
            params![self.account, self.lo, self.hi],
        )
        .await?;
        let mut saved = one(
            db,
            "SELECT * FROM summaries WHERE account_id=$1 AND type=$2 AND date_range_start=$3",
            params![self.account, self.kind, self.key],
        )
        .await?;
        let digest = saved
            .as_mut()
            .and_then(|s| s.as_object_mut()?.remove("source_hash"));
        Ok((items, saved, digest))
    }
}
async fn period(
    app: &App,
    a: &str,
    date: NaiveDate,
    weekly: bool,
    force: bool,
) -> Result<Option<V>> {
    let start = if weekly {
        date - Days::new(date.weekday().num_days_from_monday().into())
    } else {
        date
    };
    let end = start + Days::new(if weekly { 6 } else { 0 });
    let bound = |d| local(app.zone, d, 0, 0).to_utc();
    let (lo, hi) = (bound(start), bound(end + Days::new(1)));
    let (kind, prompt, header) = if weekly {
        (
            "weekly",
            include_str!("prompts/weekly_summary_system.txt"),
            format!("周期：{start} ~ {end}"),
        )
    } else {
        (
            "daily",
            include_str!("prompts/daily_summary_system.txt"),
            format!("日期：{start}"),
        )
    };
    let key = start.to_string();
    let period = Period {
        account: a,
        kind,
        key: &key,
        lo,
        hi,
    };
    let (items, existing, prev) = app.db(async |db| period.snapshot(db).await).await?;
    let mut hasher = Sha256::new();
    for item in &items {
        hasher.update(string(item, "id"));
        hasher.update([0]);
        hasher.update(string(item, "content"));
        hasher.update([1]);
    }
    let hash = format!("{:x}", hasher.finalize());
    let mut content = String::new();
    if !items.is_empty() {
        if !force && prev.as_ref().is_some_and(|v| v == &hash) {
            return Ok(existing);
        }
        let user = format!(
            "{header}\n碎片数量：{}\n\n内容：\n{}",
            items.len(),
            bullets(&items)
        );
        if let Ok(r) = app.model.analyze(prompt, user, false).await {
            content = string(&r, "summary").to_owned()
        }
    }
    app.write(a, async |db| {
        let (fresh, current, digest) = period.snapshot(db).await?;
        if fresh.is_empty() {
            execute(db,
                "DELETE FROM summaries WHERE account_id=$1 AND type=$2 AND date_range_start=$3",
                params![a, kind, key],
            ).await?;
            return Ok(None);
        }
        // Force bypasses the cache, not the concurrent writer check.
        // Failed requests also return the current winner, never their old snapshot.
        if content.trim().is_empty() || fresh != items || current != existing || digest != prev {
            return Ok(current);
        }
        let stamp = Utc::now();
        execute(db,
            "INSERT INTO summaries(account_id, id, type, date_range_start, date_range_end,
             content, source_hash, fragment_count, created_at, updated_at) VALUES($1, $2, $3, $4, $5,
             $6, $7, $8, $9, $10) ON CONFLICT(account_id, type, date_range_start) DO UPDATE SET
             content=excluded.content, source_hash=excluded.source_hash,
             fragment_count=excluded.fragment_count, updated_at=excluded.updated_at",
            params![
                a,
                id(),
                kind,
                key,
                end.to_string(),
                content,
                hash,
                items.len() as i64,
                stamp,
                stamp
            ],
        ).await?;
        Ok(period.snapshot(db).await?.1)
    }).await
}
fn next(after: DateTime<Tz>, weekly: bool) -> DateTime<Tz> {
    let mut day = after.date_naive();
    loop {
        let target = local(after.timezone(), day, 23, if weekly { 55 } else { 50 });
        if target > after && (!weekly || day.weekday() == chrono::Weekday::Sun) {
            return target;
        }
        day = day + Days::new(1)
    }
}
pub async fn schedule(app: App, weekly: bool) {
    let mut after = Utc::now().with_timezone(&app.zone);
    loop {
        let target = next(after, weekly);
        tokio::time::sleep((target.to_utc() - Utc::now()).to_std().unwrap_or_default()).await;
        if let Ok(accounts) = app
            .db(async |db| {
                rows(
                db,
                "SELECT account_id AS owner FROM fragments UNION SELECT account_id FROM summaries
             UNION SELECT account_id FROM threads",
                params![],
            ).await
            })
            .await
        {
            for account in accounts {
                if period(
                    &app,
                    string(&account, "owner"),
                    target.date_naive(),
                    weekly,
                    false,
                )
                .await
                .is_err()
                {
                    tracing::warn!("scheduled_summary_failed")
                }
            }
        }
        after = target.max(Utc::now().with_timezone(&app.zone));
    }
}

impl Command for Merge {
    const REQUIRED: &'static [&'static str] = &["keep_id", "remove_id"];
}
impl Command for Generate {
    const REQUIRED: &'static [&'static str] = &["type"];
    const OPTIONAL: &'static [&'static str] = &["date", "force"];
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dst_and_sunday_schedule() {
        let zone = chrono_tz::America::New_York;
        for (m, d, hours) in [(3, 8, 23), (11, 1, 25)] {
            let day = NaiveDate::from_ymd_opt(2026, m, d).unwrap();
            let start = local(zone, day, 0, 0);
            assert_eq!(
                (local(zone, day + Days::new(1), 0, 0) - start).num_hours(),
                hours
            );
            let daily = next(start, false);
            assert_eq!(daily, local(zone, day, 23, 50));
            assert_eq!(next(daily, false).date_naive(), day + Days::new(1));
            let weekly = next(daily, true);
            assert_eq!(weekly, local(zone, day, 23, 55));
            assert_eq!(next(weekly, true).date_naive(), day + Days::new(7));
        }
    }
}
