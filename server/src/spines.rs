use super::*;
mod domain;
mod organizer;
use domain::*;
pub fn routes() -> Router<App> {
    Router::new()
        .route("/spines", get(list))
        .route("/spines/review", post(review))
        .route("/spines/sources/{id}", get(source))
        .route("/spines/proposals/{id}/decision", post(decide))
        .route("/spines/{id}", get(fetch).put(edit))
        .route("/spines/{id}/adjust", post(adjust))
        .route("/spines/{id}/messages", post(chat))
        .route("/spines/{id}/assertions/{aid}/deny", post(deny))
}
fn missing(msg: &str) -> Error {
    Error(404, json!({"error":msg,"code":"NOT_FOUND"}))
}
fn stale() -> Error {
    Error(
        409,
        json!({"error":"记录或脉络已变化，请重新回顾","code":"SPINE_CONFLICT"}),
    )
}
fn bad() -> Error {
    ai("梳理结果未通过来源校验，请稍后重试")
}
struct Snapshot {
    state: Workspace,
    revision: i64,
    sources: Sources,
}
async fn sources(db: &mut PgConnection, a: &str) -> Result<Sources> {
    let mut out = Sources::new();
    for s in rows(
        db,
        "SELECT id, content, created_at, 'user' speaker, 'fragment' kind, '[]'::jsonb evidence
             FROM fragments WHERE account_id=$1 AND spine_analysis_enabled=TRUE UNION ALL SELECT
             id, content, created_at, role, 'dialogue', evidence FROM spine_messages WHERE
             account_id=$1 AND analysis_enabled=TRUE ORDER BY speaker DESC, created_at, id",
        params![a],
    )
    .await?
    {
        let proof: Proof = serde_json::from_value(s["evidence"].clone()).map_err(|_| bad())?;
        if s["speaker"] == "assistant" && !valid(&proof, &out) {
            continue;
        }
        let mut v = s;
        v["dependencies"] = v.as_object_mut().unwrap().remove("evidence").unwrap();
        out.insert(string(&v, "id").into(), v);
    }
    out.sort_by(|i, x, j, y| (string(x, "created_at"), i).cmp(&(string(y, "created_at"), j)));
    Ok(out)
}
async fn load(db: &mut PgConnection, a: &str) -> Result<Snapshot> {
    let row = one(
        db,
        "SELECT state,revision FROM spine_workspaces WHERE account_id=$1",
        params![a],
    )
    .await?;
    let (mut state, revision) = match row {
        None => (Workspace::default(), 0),
        Some(r) => (
            serde_json::from_value(r["state"].clone()).map_err(|_| bad())?,
            r["revision"].as_i64().ok_or_else(bad)?,
        ),
    };
    let sources = sources(db, a).await?;
    state.sanitize(&sources);
    Ok(Snapshot {
        state,
        revision,
        sources,
    })
}
async fn message(
    db: &mut PgConnection,
    a: &str,
    k: &str,
    role: &str,
    content: &str,
    proof: &Proof,
) -> Result<String> {
    let key = id();
    execute(
        db,
        "INSERT INTO spine_messages(account_id, id, spine_id, role, content, evidence,
             created_at) VALUES($1, $2, $3, $4, $5, $6, $7)",
        params![a, key, k, role, content, json!(proof), Utc::now()],
    )
    .await?;
    Ok(key)
}
impl Snapshot {
    async fn save(&mut self, db: &mut PgConnection, a: &str) -> Result<()> {
        let n = if self.revision == 0 {
            execute(db,
                "INSERT INTO spine_workspaces(account_id,revision,state) VALUES($1,1,$2::text::json) ON CONFLICT DO NOTHING",
                params![a, json!(self.state).to_string()],
            ).await?
        } else {
            execute(db,
                "UPDATE spine_workspaces SET revision=revision+1, state=$1::text::json WHERE account_id=$2 AND
             revision=$3",
                params![json!(self.state).to_string(), a, self.revision],
            ).await?
        };
        if n != 1 {
            return Err(stale());
        }
        self.revision += 1;
        Ok(())
    }
    async fn check(&self, db: &mut PgConnection, a: &str) -> Result<()> {
        if sources(db, a).await? != self.sources {
            return Err(stale());
        }
        Ok(())
    }
    fn active(&self, k: &str) -> Result<()> {
        if self.state.active(k) {
            Ok(())
        } else {
            Err(missing("脉络不存在"))
        }
    }
    fn proposal(&self, p: &Proposal) -> V {
        let mut v = json!(p);
        v["requires_confirmation"] = json!(true);
        v["result_visibility"] = json!(if self.state.hidden(&p.spine_ids) {
            "hidden"
        } else {
            "visible"
        });
        v["before"] = V::Array(
            p.spine_ids
                .iter()
                .map(|i| {
                    let s = &self.state.spines[i];
                    let summary = s
                        .assertions
                        .iter()
                        .rev()
                        .find(|a| a.kind == "summary")
                        .map_or("", |a| &a.text);
                    json!({"id":i,"title":s.title,"summary":summary})
                })
                .collect(),
        );
        v
    }
    fn view(&self, hidden: bool) -> V {
        let state = &self.state;
        let visible =
            |i: &String| state.active(i) && (hidden || state.spines[i].visibility == "visible");
        json!({
            "revision": self.revision,
            "spines": state.spines.values().filter(|s|visible(&s.id)).collect::<Vec<_>>(),
            "connections": state.connections.iter().filter(|c|c.spine_ids.iter().all(visible)).collect::<Vec<_>>(),
            "proposals": state.proposals.iter().filter(|p|p.spine_ids.iter().all(visible)).map(|p|self.proposal(p)).collect::<Vec<_>>()
        })
    }
    async fn detail(&self, db: &mut PgConnection, a: &str, k: &str) -> Reply {
        let state = &self.state;
        let s = state.spines.get(k).ok_or_else(|| missing("脉络不存在"))?;
        let mut v = json!(s);
        v["revision"] = json!(self.revision);
        let mut messages = rows(
            db,
            "SELECT id, role, content, evidence, created_at FROM spine_messages WHERE
             account_id=$1 AND spine_id=$2 ORDER BY created_at, id",
            params![a, k],
        )
        .await?;
        messages.retain(|m| m["role"] == "user" || self.sources.contains_key(string(m, "id")));
        v["messages"] = V::Array(messages);
        v["connections"] = json!(
            state
                .connections
                .iter()
                .filter(|c| c.spine_ids.contains(&s.id)
                    && !state.hidden(&c.spine_ids)
                    && (s.status == "archived" || c.spine_ids.iter().all(|i| state.active(i))))
                .collect::<Vec<_>>()
        );
        v["proposals"] = V::Array(
            state
                .proposals
                .iter()
                .filter(|p| {
                    p.spine_ids.contains(&s.id) && (p.user_requested || !state.hidden(&p.spine_ids))
                })
                .map(|p| self.proposal(p))
                .collect(),
        );
        Ok(Json(v))
    }
    fn input(&self) -> V {
        json!(self.sources.values().collect::<Vec<_>>())
    }
}
pub async fn withdraw(db: &mut PgConnection, a: &str) -> Result<()> {
    if one(
        db,
        "SELECT revision FROM spine_workspaces WHERE account_id=$1",
        params![a],
    )
    .await?
    .is_none()
    {
        return Ok(());
    }
    let mut s = load(db, a).await?;
    s.state.analysis_fingerprint.clear();
    s.save(db, a).await?;
    for r in rows(
        db,
        "SELECT id FROM spine_messages WHERE account_id=$1 AND role='assistant' AND
             analysis_enabled=TRUE",
        params![a],
    )
    .await?
    {
        let k = string(&r, "id");
        if !s.sources.contains_key(k) {
            execute(
                db,
                "UPDATE spine_messages SET content='', evidence='[]', analysis_enabled=FALSE WHERE
             account_id=$1 AND id=$2",
                params![a, k],
            )
            .await?;
        }
    }
    Ok(())
}
async fn list(State(app): State<App>, Extension(Account(a)): User, Query(q): Params) -> Reply {
    let hidden = q
        .get("include_hidden")
        .map(|s| boolean(s).ok_or_else(|| bad_bool("query", "include_hidden", json!(s))))
        .transpose()?
        .unwrap_or(false);
    app.db(async |db| Ok(Json(load(db, &a).await?.view(hidden))))
        .await
}
async fn source(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    let mut v = app
        .db(async |db| {
            sources(db, &a)
                .await?
                .shift_remove(&k)
                .ok_or_else(|| missing("记录已撤回或不存在"))
        })
        .await?;
    v["content_hash"] = json!(hash(string(&v, "content")));
    Ok(Json(v))
}
async fn fetch(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
) -> Reply {
    app.db(async |db| load(db, &a).await?.detail(db, &a, &k).await)
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    title: Option<String>,
    visibility: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    accept: bool,
}
fn checked(s: String, n: usize) -> Result<String> {
    length(if n == 200 { "title" } else { "text" }, &s, true, n)?;
    let v = s.trim();
    Ok(v.into())
}
async fn edit(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Body(b): Body<Edit>,
) -> Reply {
    let title = b.title.map(|s| checked(s, 200)).transpose()?;
    let visibility = b.visibility.map(|s| s.trim().to_string());
    if !matches!(visibility.as_deref(), None | Some("visible" | "hidden")) {
        return Err(pattern(
            "visibility",
            visibility.as_deref().unwrap(),
            "^(visible|hidden)$",
        ));
    }
    app.write(&a, async |db| {
        let mut s = load(db, &a).await?;
        s.active(&k)?;
        s.state.edit(&k, title, visibility);
        s.save(db, &a).await?;
        s.detail(db, &a, &k).await
    })
    .await
}
async fn decide(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Body(b): Body<Decision>,
) -> Reply {
    app.write(&a, async |db| {
        let mut s = load(db, &a).await?;
        s.state
            .decide(&k, b.accept)
            .ok_or_else(|| missing("建议已失效或不存在"))?;
        s.save(db, &a).await?;
        Ok(Json(s.view(false)))
    })
    .await
}
async fn deny(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path((k, aid)): Path<(String, String)>,
) -> Reply {
    app.write(&a, async |db| {
        let mut s = load(db, &a).await?;
        s.state
            .deny(&k, &aid)
            .ok_or_else(|| missing("关联不存在"))?;
        s.save(db, &a).await?;
        s.detail(db, &a, &k).await
    })
    .await
}
async fn review(State(app): State<App>, Extension(Account(a)): User, headers: HeaderMap) -> Reply {
    analyze_with_metrics(&app, &a, None, orchest_metrics::metrics_allowed(&headers)).await
}
async fn adjust(
    State(app): State<App>,
    Extension(Account(a)): User,
    headers: HeaderMap,
    Path(k): Path<String>,
    Body(b): Body<Text>,
) -> Reply {
    analyze_with_metrics(
        &app,
        &a,
        Some((k, checked(b.text, 10000)?)),
        orchest_metrics::metrics_allowed(&headers),
    )
    .await
}
#[cfg(test)]
async fn analyze(app: &App, a: &str, adjust: Option<(String, String)>) -> Reply {
    analyze_with_metrics(app, a, adjust, true).await
}

/// Autonomous background memory consolidation invoked by `memory::worker`.
/// Returns `Ok(true)` if the workspace was updated, `Ok(false)` if unchanged or empty.
pub(crate) async fn consolidate_background(app: &App, a: &str) -> Result<bool> {
    let before = app
        .db(async |db| {
            let s = load(db, a).await?;
            Ok((s.revision, s.sources.is_empty()))
        })
        .await?;
    if before.1 {
        return Ok(false);
    }
    let _ = analyze_with_metrics(app, a, None, false).await?;
    let after = app.db(async |db| Ok(load(db, a).await?.revision)).await?;
    Ok(after > before.0)
}
async fn analyze_with_metrics(
    app: &App,
    a: &str,
    adjust: Option<(String, String)>,
    record_metrics: bool,
) -> Reply {
    use crate::orchest_metrics::{PersistenceOutcome, SpineSkipReason, SpineTaskKind};
    let kind = if adjust.is_some() {
        SpineTaskKind::Adjust
    } else {
        SpineTaskKind::Review
    };
    let task = app.model.metrics().begin_spine_task(kind, record_metrics);
    let mut s = match app.db(async |db| load(db, a).await).await {
        Ok(s) => s,
        Err(err) => {
            task.finish_precondition_failed();
            return Err(err);
        }
    };
    if let Some((k, _)) = &adjust
        && let Err(err) = s.active(k)
    {
        task.finish_precondition_failed();
        return Err(err);
    }
    if s.sources.is_empty() {
        task.finish_skipped(SpineSkipReason::EmptySources);
        return Ok(Json(s.view(false)));
    }
    let previous = s.state.analysis_fingerprint.clone();
    let organizer = organizer::Organizer::new(&app.model, &mut s).with_metrics(task.enabled());
    let fingerprint = organizer.fingerprint();
    if adjust.is_none() && previous == fingerprint {
        task.finish_skipped(SpineSkipReason::UnchangedFingerprint);
        return Ok(Json(s.view(false)));
    }
    let partial = match organizer.organize(adjust.as_ref()).await {
        Ok(partial) => partial,
        Err(err) => {
            task.finish_organize_failed();
            return Err(err);
        }
    };
    if adjust.is_none() {
        s.state.analysis_fingerprint = fingerprint
    }
    match app
        .write(a, async |db| {
            s.check(db, a).await?;
            s.save(db, a).await
        })
        .await
    {
        Ok(()) => {
            task.finish_persistence(partial, PersistenceOutcome::Saved);
        }
        Err(err) => {
            let outcome = if err.0 == 409 && err.1["code"] == "SPINE_CONFLICT" {
                PersistenceOutcome::Conflict
            } else {
                PersistenceOutcome::SaveFailed
            };
            task.finish_persistence(partial, outcome);
            return Err(err);
        }
    }
    let mut result = s.view(false);
    result["notice"] = json!(if partial {
        "部分联系还不够明确，暂未展示。"
    } else {
        ""
    });
    Ok(Json(result))
}
async fn chat(
    State(app): State<App>,
    Extension(Account(a)): User,
    Path(k): Path<String>,
    Body(b): Body<Text>,
) -> Reply {
    let question = checked(b.text, 10000)?;
    let (mut s, qid) = app
        .write(&a, async |db| {
            let mut s = load(db, &a).await?;
            s.active(&k)?;
            if let Some(v) = one(
            db,
            "SELECT id, role, content FROM spine_messages WHERE account_id=$1 AND spine_id=$2 AND
             analysis_enabled=TRUE ORDER BY created_at DESC, id DESC LIMIT 1",
            params![&a, &k],
        ).await? && v["role"] == "user"
            && v["content"] == question
        {
            return Ok((s, string(&v, "id").to_owned()));
        }
            let qid = message(db, &a, &k, "user", &question, &vec![]).await?;
            s.state.analysis_fingerprint.clear();
            s.save(db, &a).await?;
            s.sources = sources(db, &a).await?;
            Ok((s, qid))
        })
        .await?;
    let denied = s.state.denied(std::slice::from_ref(&k));
    let payload = json!({"sources":s.input(),"spine":s.state.spines[&k],"question":question,"denied_associations":denied});
    if payload.to_string().chars().count() > 100000 {
        return Err(ai("本次记录量较大，暂时无法继续对话"));
    }
    let r = app
        .model
        .structured(include_str!("prompts/dialogue.txt"), &payload, 4000)
        .await?;
    let fail = || ai("回答未通过来源校验，请稍后重试");
    let answer = string(&r, "answer");
    let mut proof = vec![];
    for e in r["evidence"].as_array().ok_or_else(fail)? {
        proof.push(
            quote(
                s.sources.get(string(e, "source_id")).ok_or_else(fail)?,
                string(e, "quote"),
            )
            .ok_or_else(fail)?,
        )
    }
    if proof.is_empty()
        || answer.trim().is_empty()
        || denied.iter().any(|d| overlaps(&d.evidence_keys, &proof))
    {
        return Err(fail());
    }
    proof.push(quote(&s.sources[&qid], &question).ok_or_else(fail)?);
    app.write(&a, async |db| {
        s.check(db, &a).await?;
        message(db, &a, &k, "assistant", answer, &proof).await?;
        s.save(db, &a).await?;
        s.sources = sources(db, &a).await?;
        s.detail(db, &a, &k).await
    })
    .await
}
impl Command for Decision {
    const REQUIRED: &'static [&'static str] = &["accept"];
    const STRICT: bool = true;
}
impl Command for Text {
    const REQUIRED: &'static [&'static str] = &["text"];
    const STRICT: bool = true;
}
impl Command for Edit {
    const REQUIRED: &'static [&'static str] = &[];
    const OPTIONAL: &'static [&'static str] = &["title", "visibility"];
    const STRICT: bool = true;
}

// Manual replacement for the live integration smoke script. Only synthetic
// sources are allowed here, and we never open the configured product database.
#[cfg(test)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires explicit live model opt-in and a DeepSeek key"]
async fn live_spine_smoke() {
    assert_eq!(env("MURMUR_LIVE_SMOKE", ""), "1");
    let schema = TestSchema::new().await;
    let app = App(Arc::new(Inner {
        auth: auth::Verifier::new(),
        db: schema.pool.clone(),
        zone: chrono_tz::Asia::Shanghai,
        model: Model::new(),
        storage: None,
        image_cache: media::ImageBase64Cache::default(),
        asr_cache: asr_log::PersonalizationCache::default(),
        telemetry_limiter: telemetry::RateLimiter::default(),
        voice_max: 7 << 20,
    }));
    let a = "0198a4c0-15e7-7000-8000-000000000001";
    let user = || Extension(Account(a.into()));
    let ids = app
        .write(a, async |db| {
            let mut ids = vec![];
            for content in [
                "集成样例白47：我想做一个自己愿意每天用的记录工具，先不用想着发布。",
                "记录前先选类型打断了话，我更想先说完再整理。",
                "下班还一直回消息，我想保留一点不必解释的时间。",
                "产品和生活里都在意：按自己的节奏表达，再决定怎么回应别人的要求。",
            ] {
                let k = id();
                let stamp = Utc::now();
                execute(
                    db,
                    "INSERT INTO fragments(account_id,id,content,created_at,updated_at)
 VALUES($1,$2,$3,$4,$5)",
                    params![a, k, content, stamp, stamp],
                )
                .await?;
                ids.push(k)
            }
            Ok(ids)
        })
        .await
        .unwrap();
    let Json(view) = analyze(&app, a, None).await.unwrap();
    let k = view["spines"][0]["id"].as_str().unwrap().to_string();
    let Json(replay) = analyze(&app, a, None).await.unwrap();
    assert_eq!(replay["revision"], view["revision"]);
    let _ = edit(
        State(app.clone()),
        user(),
        Path(k.clone()),
        Body(Edit {
            title: Some("我自己的表达节奏".into()),
            visibility: None,
        }),
    )
    .await
    .unwrap();
    app.write(a, async |db| {
        execute(
            db,
            "UPDATE fragments SET spine_analysis_enabled=FALSE WHERE account_id=$1 AND id=$2",
            params![a, &ids[0]],
        )
        .await?;
        withdraw(db, a).await?;
        assert!(
            !load(db, a)
                .await?
                .input()
                .to_string()
                .contains("集成样例白47")
        );
        Ok(())
    })
    .await
    .unwrap();
    let Json(conversation) = chat(
        State(app.clone()),
        user(),
        Path(k.clone()),
        Body(Text {
            text: "这些记录里，我目前在哪一点上想得更清楚了？".into(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(conversation["messages"].as_array().unwrap().len(), 2);
    let title = "给自己留一点表达空间";
    let Json(view) = analyze(
        &app,
        a,
        Some((
            k.clone(),
            format!("把这条脉络改名为“{title}”，保留现有范围。"),
        )),
    )
    .await
    .unwrap();
    let p = &view["proposals"][0];
    assert_eq!(p["before"][0]["title"], "我自己的表达节奏");
    assert_eq!(p["replacements"][0]["title"], title);
    let Json(result) = decide(
        State(app),
        user(),
        Path(string(p, "id").to_string()),
        Body(Decision { accept: true }),
    )
    .await
    .unwrap();
    assert!(
        result["spines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == k && s["title"] == title)
    );
}
