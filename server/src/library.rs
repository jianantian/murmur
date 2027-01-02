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
    period(&app, &a, day, weekly, b.force, false)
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
        false,
    )
    .await?
    .map(response)
    .ok_or_else(|| detail(404, "No summary available for this week"))
}

const MIN_SCHEDULED_WEEKLY_FRAGMENTS: usize = 3;
const MIN_SCHEDULED_WEEKLY_CHARS: usize = 60;

/// Scheduled weekly reviews require a minimum signal density so a quiet week
/// with one or two stray snippets never triggers a fabricated recap.
fn worth_scheduling(items: &[V]) -> bool {
    if items.len() >= MIN_SCHEDULED_WEEKLY_FRAGMENTS {
        return true;
    }
    let chars: usize = items
        .iter()
        .map(|item| {
            string(item, "content")
                .chars()
                .filter(|c| !c.is_whitespace())
                .count()
        })
        .sum();
    chars >= MIN_SCHEDULED_WEEKLY_CHARS
}

fn format_spine_context(state: &V, lo: DateTime<Utc>, hi: DateTime<Utc>) -> Option<String> {
    let spines = state.get("spines")?.as_object()?;
    let mut moved = Vec::new();
    let mut ongoing = Vec::new();
    for spine in spines.values() {
        if string(spine, "visibility") == "hidden" || string(spine, "status") != "active" {
            continue;
        }
        let title = string(spine, "title").trim();
        if title.is_empty() {
            continue;
        }
        let assertions = spine
            .get("assertions")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let touched_in_period = assertions.iter().any(|a| {
            a.get("evidence")
                .and_then(|e| e.as_array())
                .into_iter()
                .flatten()
                .any(|ev| {
                    DateTime::parse_from_rfc3339(string(ev, "created_at"))
                        .map(|t| {
                            let u = t.to_utc();
                            u >= lo && u < hi
                        })
                        .unwrap_or(false)
                })
        });
        if touched_in_period {
            let latest = assertions
                .last()
                .map(|a| string(a, "text").trim())
                .unwrap_or("");
            if latest.is_empty() {
                moved.push(format!("- {title}"));
            } else {
                moved.push(format!("- {title}：{latest}"));
            }
        } else if ongoing.len() < 6 {
            ongoing.push(title.to_owned());
        }
    }
    if moved.is_empty() && ongoing.is_empty() {
        return None;
    }
    let mut out = String::from("\n\n近期脉络动态：");
    if !moved.is_empty() {
        out.push_str("\n本周有新进展的脉络：\n");
        out.push_str(&moved.join("\n"));
    }
    if !ongoing.is_empty() {
        out.push_str("\n其他活跃脉络：");
        out.push_str(&ongoing.join("、"));
    }
    Some(out)
}

async fn spine_context(
    db: &mut PgConnection,
    a: &str,
    lo: DateTime<Utc>,
    hi: DateTime<Utc>,
) -> Result<Option<String>> {
    let row = one(
        db,
        "SELECT state FROM spine_workspaces WHERE account_id=$1",
        params![a],
    )
    .await?;
    Ok(row.and_then(|r| format_spine_context(&r["state"], lo, hi)))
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
    scheduled: bool,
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
    let (items, existing, prev, spine_ctx) = app
        .db(async |db| {
            let (items, existing, prev) = period.snapshot(db).await?;
            let spine_ctx = if weekly {
                spine_context(db, a, lo, hi).await.ok().flatten()
            } else {
                None
            };
            Ok((items, existing, prev, spine_ctx))
        })
        .await?;
    let mut hasher = Sha256::new();
    for item in &items {
        hasher.update(string(item, "id"));
        hasher.update([0]);
        hasher.update(string(item, "content"));
        hasher.update([1]);
    }
    let hash = format!("{:x}", hasher.finalize());
    let mut content = String::new();
    let mut skipped = false;
    if !items.is_empty() {
        if !force && prev.as_ref().is_some_and(|v| v == &hash) {
            return Ok(existing);
        }
        if scheduled && !worth_scheduling(&items) {
            skipped = true;
        } else {
            let user = format!(
                "{header}\n碎片数量：{}\n\n内容：\n{}{}",
                items.len(),
                bullets(&items),
                spine_ctx.as_deref().unwrap_or("")
            );
            if let Ok(r) = app.model.analyze(prompt, user, false).await {
                if r["skip"].as_bool() == Some(true) || string(&r, "summary").trim().is_empty() {
                    skipped = true;
                } else {
                    content = string(&r, "summary").trim().to_owned();
                }
            }
        }
    }
    app.write(a, async |db| {
        let (fresh, current, digest) = period.snapshot(db).await?;
        if fresh.is_empty()
            || (skipped && fresh == items && current == existing && digest == prev)
        {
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
#[cfg(test)]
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

    #[test]
    fn scheduled_weekly_skips_sparse_snippets_and_allows_real_reflections() {
        assert!(!worth_scheduling(&[]));
        assert!(!worth_scheduling(&[json!({"content": "测试一下"})]));
        assert!(!worth_scheduling(&[
            json!({"content": "买了牛奶"}),
            json!({"content": "记得取快递"}),
        ]));
        assert!(worth_scheduling(&[
            json!({"content": "第一条"}),
            json!({"content": "第二条"}),
            json!({"content": "第三条"}),
        ]));
        assert!(worth_scheduling(&[json!({
            "content": "这周重新理了一下产品里脉络和回顾的分工，发现每日回顾其实不是必须的，把时间轴留白给周度回望反而更符合念念无压记录的初衷。"
        })]));
    }

    #[test]
    fn weekly_spine_context_highlights_active_and_moved_spines() {
        let lo = DateTime::parse_from_rfc3339("2026-12-28T00:00:00Z")
            .unwrap()
            .to_utc();
        let hi = DateTime::parse_from_rfc3339("2027-01-04T00:00:00Z")
            .unwrap()
            .to_utc();
        let ws = json!({
            "spines": {
                "s1": {
                    "title": "脉络与回顾分工",
                    "visibility": "visible",
                    "status": "active",
                    "assertions": [{
                        "text": "回顾应以周度回望为主，宁缺毋滥",
                        "evidence": [{"created_at": "2027-01-02T08:00:00Z"}]
                    }]
                },
                "s2": {
                    "title": "睡眠节律",
                    "visibility": "visible",
                    "status": "active",
                    "assertions": [{
                        "text": "早睡半小时",
                        "evidence": [{"created_at": "2026-12-10T08:00:00Z"}]
                    }]
                },
                "s3": {
                    "title": "已隐藏脉络",
                    "visibility": "hidden",
                    "status": "active",
                    "assertions": []
                }
            }
        });
        let ctx = format_spine_context(&ws, lo, hi).unwrap();
        assert!(ctx.contains("本周有新进展的脉络"));
        assert!(ctx.contains("脉络与回顾分工：回顾应以周度回望为主，宁缺毋滥"));
        assert!(ctx.contains("其他活跃脉络：睡眠节律"));
        assert!(!ctx.contains("已隐藏脉络"));
    }
}
