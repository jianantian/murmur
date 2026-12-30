use crate::metrics::tokenize_mixed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SemanticMetrics {
    /// Primary semantic fidelity score in `0.0..=1.0` (uses LLM judge if enabled, otherwise lexical content F1).
    pub score: f64,
    /// `"llm_judge"` or `"lexical_content_f1"`.
    pub scorer: String,
    /// Filler-stripped content token F1 in `0.0..=1.0` (always computed deterministically).
    pub content_f1: f64,
    /// Whether core meaning was preserved without dropping critical facts or hallucinating.
    pub meaning_preserved: bool,
    /// Optional LLM judge notes (private only — never exported into public sanitized reports).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_reason: Option<String>,
}

fn is_filler_token(tok: &str) -> bool {
    matches!(
        tok,
        "嗯" | "啊" | "呃" | "哦" | "唉" | "哎" | "嘛" | "呢" | "吧" | "呀" | "哇" | "呐" | "哈"
    )
}

/// Computes deterministic filler-stripped content token F1 between reference and hypothesis.
/// Designed so native polishing that removes spoken fillers ("嗯", "呃", "啊") does not get
/// penalized, while dropping real nouns/verbs/numbers or hallucinating extra content lowers F1.
pub fn lexical_content_f1(reference: &str, hypothesis: &str) -> f64 {
    let ref_toks: Vec<String> = tokenize_mixed(reference)
        .into_iter()
        .filter(|t| !is_filler_token(t))
        .collect();
    let hyp_toks: Vec<String> = tokenize_mixed(hypothesis)
        .into_iter()
        .filter(|t| !is_filler_token(t))
        .collect();

    if ref_toks.is_empty() && hyp_toks.is_empty() {
        return 1.0;
    }
    if ref_toks.is_empty() || hyp_toks.is_empty() {
        return 0.0;
    }

    let mut ref_counts: HashMap<&str, usize> = HashMap::new();
    for t in &ref_toks {
        *ref_counts.entry(t.as_str()).or_default() += 1;
    }
    let mut hyp_counts: HashMap<&str, usize> = HashMap::new();
    for t in &hyp_toks {
        *hyp_counts.entry(t.as_str()).or_default() += 1;
    }

    let mut overlap = 0usize;
    for (tok, &rc) in &ref_counts {
        if let Some(&hc) = hyp_counts.get(tok) {
            overlap += rc.min(hc);
        }
    }
    if overlap == 0 {
        return 0.0;
    }
    let precision = overlap as f64 / hyp_toks.len() as f64;
    let recall = overlap as f64 / ref_toks.len() as f64;
    2.0 * precision * recall / (precision + recall)
}

pub fn compute_lexical_semantic(reference: &str, hypothesis: &str) -> SemanticMetrics {
    let f1 = lexical_content_f1(reference, hypothesis);
    SemanticMetrics {
        score: f1,
        scorer: "lexical_content_f1".to_owned(),
        content_f1: f1,
        meaning_preserved: f1 >= 0.85,
        judge_reason: None,
    }
}

#[derive(Clone, Debug)]
pub struct SemanticJudge {
    client: reqwest::Client,
    api_url: String,
    api_key: String,
    model: String,
}

impl SemanticJudge {
    pub fn from_env() -> Result<Self, String> {
        let api_key = std::env::var("DEEPSEEK_API_KEY")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                "DEEPSEEK_API_KEY is required when --semantic-judge is enabled".to_owned()
            })?;
        let raw_model = std::env::var("LLM_MODEL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "deepseek-chat".to_owned());
        let model = raw_model
            .rsplit_once('/')
            .map(|(_, m)| m.to_owned())
            .unwrap_or(raw_model);
        let api_url = std::env::var("LLM_API_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "https://api.deepseek.com/v1/chat/completions".to_owned());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("failed to build semantic judge HTTP client: {e}"))?;
        Ok(Self {
            client,
            api_url,
            api_key,
            model,
        })
    }

    pub async fn score(&self, reference: &str, hypothesis: &str) -> SemanticMetrics {
        let f1 = lexical_content_f1(reference, hypothesis);
        if hypothesis.trim().is_empty() {
            return SemanticMetrics {
                score: 0.0,
                scorer: "llm_judge".to_owned(),
                content_f1: f1,
                meaning_preserved: false,
                judge_reason: Some("empty hypothesis".to_owned()),
            };
        }

        let prompt = "你是语音识别语义保真度评测员。比较参考原文(reference)和识别/润色输出(hypothesis)，\
只评估核心语义、事实、专有名词与数字是否忠实保留。\
合理去除口语语气词(嗯/啊/呃)、重复或标点/数字格式规范化(如三点->3点)不扣分；\
但漏掉关键信息、改变原意、错认专有名词或凭空编造必须扣分。\
只返回 JSON：{\"score\": 0.0到1.0, \"meaning_preserved\": true或false, \"reason\": \"20字内简评\"}。";

        let body = json!({
            "model": self.model,
            "temperature": 0.0,
            "max_tokens": 160,
            "messages": [
                {"role": "system", "content": prompt},
                {"role": "user", "content": format!("reference: {reference}\nhypothesis: {hypothesis}")}
            ]
        });

        let resp = match self
            .client
            .post(&self.api_url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return compute_lexical_semantic(reference, hypothesis),
        };

        let val: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => return compute_lexical_semantic(reference, hypothesis),
        };
        let raw = val
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let cleaned = raw
            .strip_prefix("```json")
            .or_else(|| raw.strip_prefix("```"))
            .unwrap_or(raw)
            .trim_end_matches("```")
            .trim();
        let parsed: Value = match serde_json::from_str(cleaned) {
            Ok(v) => v,
            Err(_) => return compute_lexical_semantic(reference, hypothesis),
        };
        let score = parsed
            .get("score")
            .and_then(Value::as_f64)
            .map(|s| s.clamp(0.0, 1.0))
            .unwrap_or(f1);
        let meaning_preserved = parsed
            .get("meaning_preserved")
            .and_then(Value::as_bool)
            .unwrap_or(score >= 0.85);
        let reason = parsed
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        SemanticMetrics {
            score,
            scorer: "llm_judge".to_owned(),
            content_f1: f1,
            meaning_preserved,
            judge_reason: reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_fidelity_ignores_fillers_and_penalizes_dropped_facts() {
        let with_filler = lexical_content_f1(
            "今天下午三点记得去图书馆还书",
            "嗯，今天下午3点记得去图书馆还书啊",
        );
        assert!((with_filler - 1.0).abs() < 1e-6);

        let dropped = lexical_content_f1("今天下午三点记得去图书馆还书", "今天下午去还书");
        assert!(dropped < 0.8);
    }
}
