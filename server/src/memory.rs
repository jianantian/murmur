//! Unified Agentic Memory & Reflection Worker.
//!
//! Neither Spines (long-term structured memory) nor Review (metacognitive reflections)
//! runs on rigid daily/weekly wall clocks. Instead, after an account's new fragments
//! settle past a quiet debounce window, the agent wakes up, inspects the delta against
//! existing spines and recent reflections, and autonomously decides whether to:
//! - stay silent (`Noop`),
//! - consolidate new thoughts into `Spines` memory, and/or
//! - surface an earned `reflection` card linked to verified active spines.
use super::*;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use std::collections::HashSet;

const DEFAULT_POLL_SECS: u64 = 60;
const DEFAULT_QUIET_SECS: i64 = 900; // 15 min debounce after capture burst
const DEFAULT_COOLDOWN_HOURS: f64 = 48.0; // min hours between autonomous reflections
const MIN_TRIAGE_CHARS: usize = 12;
const MIN_TRIAGE_NEW_FRAGMENTS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CycleOutcome {
    pub consolidated: bool,
    pub reflected: bool,
    pub skipped_triage: bool,
}

#[derive(Debug, Deserialize, Default)]
struct TriageDecision {
    #[serde(default)]
    consolidate_spines: bool,
    #[serde(default)]
    surface_reflection: bool,
    #[serde(default)]
    trigger_reason: String,
    #[serde(default)]
    reflection_focus: String,
    #[serde(default)]
    related_spine_ids: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
struct ReflectionDraft {
    #[serde(default)]
    skip: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    spine_ids: Vec<String>,
}

#[derive(Debug, Clone)]
struct ActiveSpine {
    id: String,
    title: String,
    latest: String,
}

fn non_ws_chars(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

fn worth_triage(new_items: &[V]) -> bool {
    if new_items.is_empty() {
        return false;
    }
    if new_items.len() >= MIN_TRIAGE_NEW_FRAGMENTS {
        return true;
    }
    let chars: usize = new_items
        .iter()
        .map(|item| non_ws_chars(string(item, "content")))
        .sum();
    chars >= MIN_TRIAGE_CHARS
}

fn normalize_trigger(raw: &str) -> &'static str {
    match raw.trim() {
        "cadence" => "cadence",
        "resurfacing" => "resurfacing",
        "shift" => "shift",
        "tension" => "tension",
        _ => "cadence",
    }
}

fn extract_active_spines(state: &V) -> Vec<ActiveSpine> {
    let Some(spines) = state.get("spines").and_then(V::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for spine in spines.values() {
        if string(spine, "visibility") == "hidden" || string(spine, "status") != "active" {
            continue;
        }
        let id = string(spine, "id").trim();
        let title = string(spine, "title").trim();
        if id.is_empty() || title.is_empty() {
            continue;
        }
        let latest = spine
            .get("assertions")
            .and_then(V::as_array)
            .and_then(|arr| arr.last())
            .map(|a| string(a, "text").trim().to_owned())
            .unwrap_or_default();
        out.push(ActiveSpine {
            id: id.to_owned(),
            title: title.to_owned(),
            latest,
        });
    }
    out
}

fn format_spines_for_prompt(spines: &[ActiveSpine]) -> String {
    if spines.is_empty() {
        return "（当前暂无已形成的活跃脉络）".to_owned();
    }
    spines
        .iter()
        .take(15)
        .map(|s| {
            if s.latest.is_empty() {
                format!("- id: {} | 标题: {}", s.id, s.title)
            } else {
                format!(
                    "- id: {} | 标题: {} | 最新理解: {}",
                    s.id, s.title, s.latest
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_fragments_for_prompt(app: &App, items: &[V]) -> String {
    items
        .iter()
        .map(|item| {
            let stamp = DateTime::parse_from_rfc3339(string(item, "created_at"))
                .map(|dt| {
                    dt.with_timezone(&app.zone)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            format!("- [{}] {}", stamp, string(item, "content").trim())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn verify_spine_ids(candidates: &[String], active: &[ActiveSpine]) -> Vec<String> {
    let valid: HashSet<&str> = active.iter().map(|s| s.id.as_str()).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in candidates {
        let trimmed = id.trim();
        if valid.contains(trimmed) && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}

async fn load_active_spines(app: &App, account: &str) -> Result<Vec<ActiveSpine>> {
    app.db(async |db| {
        let row = one(
            db,
            "SELECT state FROM spine_workspaces WHERE account_id=$1",
            params![account],
        )
        .await?;
        Ok(row
            .map(|r| extract_active_spines(&r["state"]))
            .unwrap_or_default())
    })
    .await
}

async fn save_checkpoint(
    app: &App,
    account: &str,
    latest_fragment_at: DateTime<Utc>,
    reflected_at: Option<DateTime<Utc>>,
) -> Result<()> {
    let now = Utc::now();
    app.write(account, async |db| {
        if let Some(reflected) = reflected_at {
            execute(
                db,
                "INSERT INTO memory_checkpoints(account_id, last_fragment_at, last_checked_at, last_reflection_at)
                 VALUES($1, $2, $3, $4)
                 ON CONFLICT(account_id) DO UPDATE SET
                   last_fragment_at = GREATEST(memory_checkpoints.last_fragment_at, excluded.last_fragment_at),
                   last_checked_at = excluded.last_checked_at,
                   last_reflection_at = GREATEST(memory_checkpoints.last_reflection_at, excluded.last_reflection_at)",
                params![account, latest_fragment_at, now, reflected],
            )
            .await?;
        } else {
            execute(
                db,
                "INSERT INTO memory_checkpoints(account_id, last_fragment_at, last_checked_at)
                 VALUES($1, $2, $3)
                 ON CONFLICT(account_id) DO UPDATE SET
                   last_fragment_at = GREATEST(memory_checkpoints.last_fragment_at, excluded.last_fragment_at),
                   last_checked_at = excluded.last_checked_at",
                params![account, latest_fragment_at, now],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

/// Runs one autonomous memory-consolidation & reflection evaluation cycle for an account.
pub(crate) async fn run_cycle(app: &App, account: &str) -> Result<CycleOutcome> {
    let cooldown_hours = std::env::var("REFLECTION_COOLDOWN_HOURS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(DEFAULT_COOLDOWN_HOURS)
        .max(0.0);

    let (prev_fragment_at, last_reflection_at, new_items, recent_items, latest_at, prev_reflection) =
        app.db(async |db| {
            let cp = one(
                db,
                "SELECT last_fragment_at, last_reflection_at FROM memory_checkpoints WHERE account_id=$1",
                params![account],
            )
            .await?;
            let prev_fragment_at = cp
                .as_ref()
                .and_then(|r| DateTime::parse_from_rfc3339(string(r, "last_fragment_at")).ok())
                .map(|dt| dt.to_utc());
            let last_reflection_at = cp
                .as_ref()
                .and_then(|r| DateTime::parse_from_rfc3339(string(r, "last_reflection_at")).ok())
                .map(|dt| dt.to_utc());

            let recent = rows(
                db,
                "SELECT id, content, created_at, updated_at FROM fragments
                 WHERE account_id=$1 AND spine_analysis_enabled=TRUE
                 ORDER BY updated_at DESC, id DESC LIMIT 25",
                params![account],
            )
            .await?;

            let mut new_items = Vec::new();
            let mut latest_at: Option<DateTime<Utc>> = None;
            for item in &recent {
                if let Ok(updated) = DateTime::parse_from_rfc3339(string(item, "updated_at")) {
                    let u = updated.to_utc();
                    latest_at = Some(latest_at.map_or(u, |cur| cur.max(u)));
                    if prev_fragment_at.is_none_or(|prev| u > prev) {
                        new_items.push(item.clone());
                    }
                }
            }
            new_items.reverse();
            let mut recent_asc = recent;
            recent_asc.reverse();

            let prev_reflection = one(
                db,
                "SELECT title, content, date_range_start, created_at FROM summaries
                 WHERE account_id=$1 AND type IN ('reflection', 'weekly')
                 ORDER BY created_at DESC LIMIT 1",
                params![account],
            )
            .await?;

            Ok((
                prev_fragment_at,
                last_reflection_at,
                new_items,
                recent_asc,
                latest_at,
                prev_reflection,
            ))
        })
        .await?;

    let Some(latest_at) = latest_at else {
        return Ok(CycleOutcome {
            consolidated: false,
            reflected: false,
            skipped_triage: true,
        });
    };

    if !worth_triage(&new_items) {
        if prev_fragment_at.is_none_or(|prev| latest_at > prev) {
            save_checkpoint(app, account, latest_at, None).await?;
        }
        return Ok(CycleOutcome {
            consolidated: false,
            reflected: false,
            skipped_triage: true,
        });
    }

    let active_spines = load_active_spines(app, account).await?;
    let effective_last_reflection = last_reflection_at.or_else(|| {
        prev_reflection
            .as_ref()
            .and_then(|r| DateTime::parse_from_rfc3339(string(r, "created_at")).ok())
            .map(|dt| dt.to_utc())
    });
    let hours_since_reflection = effective_last_reflection
        .map(|t| (Utc::now() - t).num_seconds() as f64 / 3600.0)
        .unwrap_or(9999.0);
    let prev_summary_text = prev_reflection
        .as_ref()
        .map(|r| {
            let title = string(r, "title").trim();
            let body = string(r, "content").trim();
            if title.is_empty() {
                body.chars().take(160).collect::<String>()
            } else {
                format!("{title}：{}", body.chars().take(140).collect::<String>())
            }
        })
        .unwrap_or_else(|| "（此前尚未浮现过回顾）".to_owned());

    let triage_input = format!(
        "【新增碎片（{} 条）】\n{}\n\n【当前活跃脉络】\n{}\n\n【回顾状态】\n距上次浮现回顾：{:.1} 小时\n上次内容：{}",
        new_items.len(),
        format_fragments_for_prompt(app, &new_items),
        format_spines_for_prompt(&active_spines),
        hours_since_reflection,
        prev_summary_text
    );

    let decision: TriageDecision = match app
        .model
        .analyze(
            include_str!("prompts/memory_triage_system.txt"),
            triage_input,
            false,
        )
        .await
    {
        Ok(v) => serde_json::from_value(v).unwrap_or_default(),
        Err(err) => {
            tracing::warn!(error = ?err.1, "memory_triage_failed");
            return Err(err);
        }
    };

    let mut consolidated = false;
    if decision.consolidate_spines {
        consolidated = spines::consolidate_background(app, account).await?;
    }

    let mut reflected = false;
    let mut reflected_at = None;
    let cooldown_clear = hours_since_reflection >= cooldown_hours;
    if decision.surface_reflection && cooldown_clear {
        let updated_spines = if consolidated {
            load_active_spines(app, account).await?
        } else {
            active_spines
        };
        let trigger = normalize_trigger(&decision.trigger_reason);
        let reflection_input = format!(
            "【浮现缘由】\n类型：{}\n聚焦：{}\n\n【近期碎片（{} 条）】\n{}\n\n【当前活跃脉络】\n{}",
            trigger,
            decision.reflection_focus.trim(),
            recent_items.len(),
            format_fragments_for_prompt(app, &recent_items),
            format_spines_for_prompt(&updated_spines)
        );
        if let Ok(raw) = app
            .model
            .analyze(
                include_str!("prompts/reflection_system.txt"),
                reflection_input,
                false,
            )
            .await
        {
            let draft: ReflectionDraft = serde_json::from_value(raw).unwrap_or_default();
            if !draft.skip && !draft.summary.trim().is_empty() {
                let mut candidates = draft.spine_ids;
                if candidates.is_empty() {
                    candidates = decision.related_spine_ids;
                }
                let verified_spines = verify_spine_ids(&candidates, &updated_spines);

                let mut dates = new_items
                    .iter()
                    .filter_map(|item| {
                        DateTime::parse_from_rfc3339(string(item, "created_at"))
                            .ok()
                            .map(|dt| dt.with_timezone(&app.zone).date_naive())
                    })
                    .collect::<Vec<_>>();
                dates.sort();
                let today = Utc::now().with_timezone(&app.zone).date_naive();
                let mut range_start = dates.first().copied().unwrap_or(today);
                let range_end = dates.last().copied().unwrap_or(today).max(range_start);
                if prev_reflection
                    .as_ref()
                    .is_some_and(|r| string(r, "date_range_start") == range_start.to_string())
                {
                    range_start = today;
                }

                let mut hasher = Sha256::new();
                for item in &recent_items {
                    hasher.update(string(item, "id"));
                    hasher.update([0]);
                    hasher.update(string(item, "content"));
                    hasher.update([1]);
                }
                let source_hash = format!("{:x}", hasher.finalize());
                let stamp = Utc::now();
                let end_str = range_end.max(range_start).to_string();
                let title = draft.title.trim().chars().take(60).collect::<String>();
                let content = draft.summary.trim().to_owned();
                let spine_json = json!(verified_spines);

                app.write(account, async |db| {
                    execute(
                        db,
                        "INSERT INTO summaries(account_id, id, type, date_range_start, date_range_end,
                         content, source_hash, fragment_count, trigger_reason, spine_ids, title,
                         created_at, updated_at)
                         VALUES($1, $2, 'reflection', $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                         ON CONFLICT(account_id, type, date_range_start) DO UPDATE SET
                           date_range_end = excluded.date_range_end,
                           content = excluded.content,
                           source_hash = excluded.source_hash,
                           fragment_count = excluded.fragment_count,
                           trigger_reason = excluded.trigger_reason,
                           spine_ids = excluded.spine_ids,
                           title = excluded.title,
                           updated_at = excluded.updated_at",
                        params![
                            account,
                            id(),
                            range_start.to_string(),
                            end_str,
                            content,
                            source_hash,
                            recent_items.len() as i64,
                            trigger,
                            spine_json,
                            title,
                            stamp,
                            stamp
                        ],
                    )
                    .await?;
                    Ok(())
                })
                .await?;
                reflected = true;
                reflected_at = Some(stamp);
            }
        }
    }

    save_checkpoint(app, account, latest_at, reflected_at).await?;
    Ok(CycleOutcome {
        consolidated,
        reflected,
        skipped_triage: false,
    })
}

/// Long-lived background wakeup loop. Polls for accounts with settled new fragments
/// and runs one autonomous memory evaluation cycle per account.
pub async fn worker(app: App) {
    let poll_secs = number("MEMORY_POLL_SECS", DEFAULT_POLL_SECS as usize).max(10) as u64;
    let quiet_secs = std::env::var("MEMORY_QUIET_SECS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(DEFAULT_QUIET_SECS)
        .max(0);

    loop {
        tokio::time::sleep(std::time::Duration::from_secs(poll_secs)).await;
        let cutoff = Utc::now() - Duration::seconds(quiet_secs);
        let accounts = app
            .db(async |db| {
                rows(
                    db,
                    "SELECT f.account_id
                     FROM fragments f
                     LEFT JOIN memory_checkpoints m ON m.account_id = f.account_id
                     WHERE f.enrichment_status != 'pending' AND f.spine_analysis_enabled = TRUE
                     GROUP BY f.account_id, m.last_fragment_at
                     HAVING MAX(f.updated_at) > COALESCE(m.last_fragment_at, '-infinity'::timestamptz)
                        AND MAX(f.updated_at) <= $1
                     ORDER BY MAX(f.updated_at) ASC
                     LIMIT 8",
                    params![cutoff],
                )
                .await
            })
            .await;

        let Ok(accounts) = accounts else {
            continue;
        };
        for row in accounts {
            let account = string(&row, "account_id");
            if let Err(err) = run_cycle(&app, account).await {
                tracing::warn!(error = ?err.1, "agentic_memory_cycle_failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triage_fast_gate_skips_tiny_one_off_snippets() {
        assert!(!worth_triage(&[]));
        assert!(!worth_triage(&[json!({"content": "测试一下"})]));
        assert!(!worth_triage(&[json!({"content": "买牛奶"})]));
        assert!(worth_triage(&[
            json!({"content": "买牛奶"}),
            json!({"content": "记得取快递"}),
        ]));
        assert!(worth_triage(&[json!({
            "content": "脉络本质上是一种个人记忆的梳理方式，而不是手动刷新的报告"
        })]));
    }

    #[test]
    fn verified_spine_ids_rejects_hallucinated_and_hidden_ids() {
        let active = vec![
            ActiveSpine {
                id: "sp_1".into(),
                title: "记忆架构".into(),
                latest: "脉络即记忆".into(),
            },
            ActiveSpine {
                id: "sp_2".into(),
                title: "设计语言".into(),
                latest: "液态玻璃".into(),
            },
        ];
        let verified = verify_spine_ids(
            &[
                "sp_1".into(),
                "hallucinated".into(),
                "sp_1".into(),
                "sp_2".into(),
            ],
            &active,
        );
        assert_eq!(verified, vec!["sp_1", "sp_2"]);
    }
}
