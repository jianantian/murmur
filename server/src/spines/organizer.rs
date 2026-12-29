//! A single organization task owns its source snapshot. Project validated
//! evidence into each Orchest run; never replay raw turns as trusted history.
use super::*;
use crate::orchest_metrics::{SpineTaskKind, ValidationOutcome};

pub(super) struct Organizer<'a> {
    model: &'a Model,
    sources: V,
    snapshot: &'a mut Snapshot,
    record_metrics: bool,
}

impl<'a> Organizer<'a> {
    pub fn new(model: &'a Model, snapshot: &'a mut Snapshot) -> Self {
        Self {
            model,
            sources: snapshot.input(),
            snapshot,
            record_metrics: true,
        }
    }

    pub fn with_metrics(mut self, enabled: bool) -> Self {
        self.record_metrics = enabled;
        self
    }

    pub fn fingerprint(&self) -> String {
        hash(self.sources.to_string())
    }

    fn classify_model_err(err: &Error) -> ValidationOutcome {
        match err.1["error"].as_str() {
            Some("本次记录量较大，暂时无法完成梳理" | "主线分析的模型尚未配置") => {
                ValidationOutcome::PreStartFailed
            }
            _ => ValidationOutcome::ModelFailed,
        }
    }

    pub async fn organize(self, adjust: Option<&(String, String)>) -> Result<bool> {
        let kind = if adjust.is_some() {
            SpineTaskKind::Adjust
        } else {
            SpineTaskKind::Review
        };
        let model = self.model;
        let record_metrics = self.record_metrics;
        let record_validation = |outcome: ValidationOutcome| {
            if record_metrics {
                model.metrics().record_spine_validation(kind, outcome);
            }
        };
        let s = self.snapshot;
        let mut payload = json!({"sources":self.sources});
        if payload.to_string().chars().count() > 100000 {
            record_validation(ValidationOutcome::PreStartFailed);
            return Err(ai("本次记录量较大，暂时无法完成梳理"));
        }
        let extraction = match model
            .structured_observed(
                include_str!("../prompts/extraction.txt"),
                &payload,
                12000,
                record_metrics,
            )
            .await
        {
            Ok(v) => v,
            Err(err) => {
                record_validation(Self::classify_model_err(&err));
                return Err(err);
            }
        };
        let Some(spans) = locate(&s.sources, &extraction) else {
            record_validation(ValidationOutcome::SourceRejected);
            return Err(bad());
        };
        let mut partial = false;
        if spans.values().any(|s| s.input["evidence_eligible"] == true) {
            payload["spans"] = json!(spans.values().map(|s| &s.input).collect::<Vec<_>>());
            let relations = match model
                .structured_observed(
                    include_str!("../prompts/relations.txt"),
                    &payload,
                    8000,
                    record_metrics,
                )
                .await
            {
                Ok(v) => v,
                Err(err) => {
                    record_validation(Self::classify_model_err(&err));
                    return Err(err);
                }
            };
            let Some(all) = relations["relations"].as_array() else {
                record_validation(ValidationOutcome::SourceRejected);
                return Err(bad());
            };
            let accepted: Vec<_> = all.iter().filter(|r| relation(r, &spans)).collect();
            partial = accepted.len() != all.len();
            payload["relations"] = json!(accepted);
            payload["state"] = json!(s.state);
            if let Some((k, txt)) = adjust {
                payload["adjustment_request"] = json!({"spine_id":k,"text":txt})
            }
            let response = match model
                .structured_observed(
                    include_str!("../prompts/operations.txt"),
                    &payload,
                    8000,
                    record_metrics,
                )
                .await
            {
                Ok(v) => v,
                Err(err) => {
                    record_validation(Self::classify_model_err(&err));
                    return Err(err);
                }
            };
            if response.as_object().is_none_or(|m| m.len() != 1) {
                record_validation(ValidationOutcome::SourceRejected);
                return Err(bad());
            }
            let Some(ops) = response["operations"].as_array() else {
                record_validation(ValidationOutcome::SourceRejected);
                return Err(bad());
            };
            let mut count = 0;
            for op in ops {
                if let Some((k, _)) = adjust
                    && (op["op"] != "propose"
                        || !op["spine_ids"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|i| i == k)))
                {
                    record_validation(ValidationOutcome::SourceRejected);
                    return Err(ai("调整建议未通过确认规则校验"));
                }
                if s.state.apply(op, &spans, adjust.is_some()).is_some() {
                    count += 1
                } else {
                    partial = true
                }
            }
            if count == 0 && !ops.is_empty() {
                record_validation(ValidationOutcome::SourceRejected);
                return Err(ai("梳理结果未通过来源与结构校验"));
            }
        }

        record_validation(if partial {
            ValidationOutcome::PartialAccept
        } else {
            ValidationOutcome::FullPass
        });
        Ok(partial)
    }
}
fn relation(r: &V, spans: &Spans) -> bool {
    if resolve(r, spans).is_none() {
        return false;
    }
    match string(r, "type") {
        "adoption" | "rejection" => r["context_span_ids"]
            .as_array()
            .is_some_and(|v| !v.is_empty()),
        "continuation" | "clarification" | "change" | "contradiction" | "connection"
        | "repetition" => r["evidence_span_ids"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x != &v[0])),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> Snapshot {
        Snapshot {
            state: Workspace::default(),
            revision: 0,
            sources: Sources::from([(
                "one".into(),
                json!({"id":"one","speaker":"user","kind":"fragment","content":"想去看海","created_at":"2026-12-26","dependencies":[]}),
            )]),
        }
    }
    #[tokio::test]
    async fn only_validated_context_reaches_operations() {
        let mut model = Model::new();
        model.mock = Some(Box::new(|prompt, body| {
            let ctx: V = serde_json::from_str(body).unwrap();
            assert_eq!(ctx["sources"].as_array().unwrap().len(), 1);
            if prompt == include_str!("../prompts/extraction.txt") {
                assert!(ctx.get("state").is_none());
                return Ok(
                    json!({"spans":[{"source_id":"one","quote":"看海","stance":"asserted","attribution":"self"}]}),
                );
            }
            assert_eq!(ctx["spans"][0]["span_id"], "one:2:4");
            if prompt == include_str!("../prompts/relations.txt") {
                assert!(ctx.get("adjustment_request").is_none());
                return Ok(
                    json!({"relations":[{"type":"connection","evidence_span_ids":["missing"]}]}),
                );
            }
            assert_eq!(prompt, include_str!("../prompts/operations.txt"));
            assert_eq!(ctx["relations"], json!([]));
            assert_eq!(ctx["adjustment_request"]["spine_id"], "target");
            Ok(json!({"operations":[]}))
        }));
        let mut snapshot = snapshot();
        let partial = Organizer::new(&model, &mut snapshot)
            .organize(Some(&("target".into(), "改名".into())))
            .await
            .unwrap();
        assert!(partial);
        let snap = model.metrics().snapshot();
        assert_eq!(
            snap["spine_tasks"]["adjust"]["validation"]["partial_accept"],
            1
        );
        assert!(
            snap["spine_tasks"]["adjust"]["validation"]
                .get("full_pass")
                .is_none()
        );
    }
    #[tokio::test]
    async fn invented_source_stops_before_any_followup() {
        let mut model = Model::new();
        model.mock = Some(Box::new(|prompt, _| {
            assert_eq!(prompt, include_str!("../prompts/extraction.txt"));
            Ok(json!({"spans":[{"source_id":"foreign","quote":"看海"}]}))
        }));
        let mut snapshot = snapshot();
        assert!(
            Organizer::new(&model, &mut snapshot)
                .organize(None)
                .await
                .is_err()
        );
        assert!(snapshot.state.spines.is_empty());
        let snap = model.metrics().snapshot();
        assert_eq!(
            snap["spine_tasks"]["review"]["validation"]["source_rejected"],
            1
        );
        assert_eq!(snap["spine_tasks"]["review"]["delivered"]["full"], 0);
    }
    #[tokio::test]
    async fn full_pass_validation_does_not_mark_delivered_before_save() {
        let mut model = Model::new();
        model.mock = Some(Box::new(|prompt, _| {
            if prompt == include_str!("../prompts/extraction.txt") {
                return Ok(
                    json!({"spans":[{"source_id":"one","quote":"看海","stance":"asserted","attribution":"self"}]}),
                );
            }
            if prompt == include_str!("../prompts/relations.txt") {
                return Ok(json!({"relations":[]}));
            }
            assert_eq!(prompt, include_str!("../prompts/operations.txt"));
            Ok(json!({"operations":[]}))
        }));
        let mut snapshot = snapshot();
        let partial = Organizer::new(&model, &mut snapshot)
            .organize(None)
            .await
            .unwrap();
        assert!(!partial);
        let snap = model.metrics().snapshot();
        assert_eq!(snap["spine_tasks"]["review"]["validation"]["full_pass"], 1);
        assert_eq!(snap["spine_tasks"]["review"]["delivered"]["full"], 0);
    }
}
