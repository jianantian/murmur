use super::*;
use indexmap::IndexMap;
use serde::Serialize;
use std::collections::BTreeSet;
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Workspace {
    pub spines: IndexMap<String, Spine>,
    pub connections: Vec<Link>,
    pub proposals: Vec<Proposal>,
    pub rejected_proposals: Vec<String>,
    pub denials: Vec<Denial>,
    pub analysis_fingerprint: String,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Spine {
    pub id: String,
    pub title: String,
    pub title_evidence: Proof,
    pub user_named: bool,
    pub visibility: String,
    pub status: String,
    pub predecessor_ids: Vec<String>,
    pub successor_ids: Vec<String>,
    pub assertions: Vec<Assertion>,
    pub created_at: String,
    pub suppression_keys: Keys,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Assertion {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub evidence: Proof,
    created_at: String,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Link {
    pub id: String,
    pub spine_ids: Vec<String>,
    pub text: String,
    pub evidence: Proof,
    created_at: String,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Replacement {
    title: String,
    summary: String,
    evidence: Proof,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Proposal {
    pub id: String,
    pub user_requested: bool,
    pub operation: String,
    pub spine_ids: Vec<String>,
    replacements: Vec<Replacement>,
    reason: String,
    evidence: Proof,
    created_at: String,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Denial {
    pub spine_id: String,
    pub evidence_keys: Keys,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Evidence {
    pub source_id: String,
    quote: String,
    start: usize,
    end: usize,
    content_hash: String,
    created_at: String,
    speaker: String,
    offset_unit: String,
    attribution: Option<String>,
    stance: Option<String>,
    temporal_scope: Option<String>,
    dependency_keys: Vec<String>,
}
pub type Proof = Vec<Evidence>;
pub type Keys = BTreeSet<String>;
pub struct Span {
    pub input: V,
    proof: Evidence,
}
pub type Spans = IndexMap<String, Span>;
pub type Sources = IndexMap<String, V>;
impl Evidence {
    fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.source_id, self.content_hash, self.start, self.end
        )
    }
    fn own(&self) -> bool {
        self.speaker == "user" && self.attribution.as_deref() == Some("self")
    }
}
fn range(k: &str) -> Option<(&str, &str, usize, usize)> {
    let mut parts = k.rsplitn(4, ':');
    let end = parts.next()?.parse().ok()?;
    let start = parts.next()?.parse().ok()?;
    let version = parts.next()?;
    Some((parts.next()?, version, start, end))
}
fn keys(p: &Proof) -> Keys {
    p.iter()
        .flat_map(|e| std::iter::once(e.key()).chain(e.dependency_keys.iter().cloned()))
        .collect()
}
pub fn overlaps(denied: &Keys, p: &Proof) -> bool {
    let used = keys(p);
    denied.iter().filter_map(|k| range(k)).any(|(s, h, l, r)| {
        used.iter()
            .filter_map(|k| range(k))
            .any(|(i, v, a, b)| s == i && h == v && l < b && a < r)
    })
}
pub fn quote(s: &V, q: &str) -> Option<Evidence> {
    let content = string(s, "content");
    if q.is_empty() {
        return None;
    }
    let pos = content.find(q)?;
    let start = content[..pos].chars().count();
    if content[pos + q.chars().next()?.len_utf8()..].contains(q) {
        return None;
    }
    let deps: Proof = serde_json::from_value(s["dependencies"].clone()).ok()?;
    Some(Evidence {
        source_id: string(s, "id").into(),
        quote: q.into(),
        start,
        end: start + q.chars().count(),
        content_hash: hash(content),
        speaker: string(s, "speaker").into(),
        created_at: string(s, "created_at").into(),
        offset_unit: "unicode_code_point".into(),
        dependency_keys: keys(&deps).into_iter().collect(),
        ..Default::default()
    })
}
pub fn valid(proof: &Proof, sources: &Sources) -> bool {
    !proof.is_empty()
        && proof.iter().all(|e| {
            sources.get(&e.source_id).is_some_and(|s| {
                let content = string(s, "content");
                hash(content) == e.content_hash
                    && s["speaker"] == e.speaker
                    && e.start < e.end
                    && content
                        .chars()
                        .skip(e.start)
                        .take(e.end - e.start)
                        .eq(e.quote.chars())
                    && e.dependency_keys.iter().all(|k| {
                        range(k).is_some_and(|(i, v, a, b)| {
                            sources.get(i).is_some_and(|s| {
                                hash(string(s, "content")) == v
                                    && a < b
                                    && b <= string(s, "content").chars().count()
                            })
                        })
                    })
            })
        })
}
fn strings(v: &V) -> Option<Vec<String>> {
    serde_json::from_value(v.clone()).ok()
}
pub fn locate(sources: &Sources, r: &V) -> Option<Spans> {
    let mut spans = Spans::new();
    for item in r["spans"].as_array()? {
        let s = sources.get(item["source_id"].as_str()?)?;
        let mut e = quote(s, item["quote"].as_str()?)?;
        let stance = item["stance"].as_str()?;
        let attr = item["attribution"].as_str()?;
        let time = item
            .get("temporal_scope")
            .map_or(Some("unspecified"), V::as_str)?;
        let context = strings(item.get("context_source_ids").unwrap_or(&json!([])))?;
        if !matches!(
            stance,
            "asserted"
                | "denied"
                | "question"
                | "hypothetical"
                | "uncertain"
                | "attributed"
                | "adopted"
        ) || !matches!(attr, "self" | "other" | "assistant")
            || !matches!(time, "past" | "present" | "unspecified")
            || e.speaker == "assistant" && attr != "assistant"
            || context.iter().any(|i| !sources.contains_key(i))
        {
            return None;
        }
        e.attribution = Some(attr.into());
        e.stance = Some(stance.into());
        e.temporal_scope = Some(time.into());
        let key = format!("{}:{}:{}", e.source_id, e.start, e.end);
        let mut input = json!(e);
        input["span_id"] = json!(key);
        input["evidence_eligible"] = json!(e.own());
        input["proposition"] = json!(item.get("proposition").map_or(Some(""), V::as_str)?);
        input["context_source_ids"] = json!(context);
        if spans.insert(key, Span { input, proof: e }).is_some() {
            return None;
        }
    }
    Some(spans)
}
pub fn resolve(v: &V, spans: &Spans) -> Option<Proof> {
    let ids = strings(&v["evidence_span_ids"])?;
    if ids.is_empty() {
        return None;
    }
    let context = strings(v.get("context_span_ids").unwrap_or(&json!([])))?;
    let mut used = IndexMap::new();
    for (items, own) in [(ids, true), (context, false)] {
        for k in items {
            let span = spans.get(&k)?;
            if span.proof.own() != own {
                return None;
            }
            used.insert(k, span);
        }
    }
    for s in used.values() {
        for c in s.input["context_source_ids"].as_array()? {
            if !used.values().any(|u| *c == u.proof.source_id) {
                return None;
            }
        }
    }
    Some(used.values().map(|s| s.proof.clone()).collect())
}
fn text(v: &V, k: &str) -> Option<String> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}
fn exact(v: &V, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|k| o.contains_key(*k)))
}
impl Spine {
    fn new(r: Replacement) -> Self {
        Self {
            id: id(),
            title: r.title,
            title_evidence: r.evidence.clone(),
            user_named: false,
            visibility: "visible".into(),
            status: "active".into(),
            predecessor_ids: vec![],
            successor_ids: vec![],
            assertions: vec![Assertion {
                id: id(),
                kind: "summary".into(),
                text: r.summary,
                evidence: r.evidence,
                created_at: now(),
            }],
            created_at: now(),
            suppression_keys: Keys::new(),
        }
    }
    fn basis(&self) -> Keys {
        let mut k = self.suppression_keys.clone();
        k.extend(keys(&self.title_evidence));
        for a in &self.assertions {
            k.extend(keys(&a.evidence))
        }
        k
    }
    fn rename(&mut self, title: String) {
        self.title = title;
        self.user_named = true;
        self.title_evidence.clear()
    }
}
impl Proposal {
    fn key(&self) -> String {
        format!("{}:{}", self.operation, self.spine_ids.join(","))
    }
}
impl Workspace {
    pub fn sanitize(&mut self, sources: &Sources) {
        for s in self.spines.values_mut() {
            s.assertions.retain(|a| valid(&a.evidence, sources));
            if !s.user_named && !valid(&s.title_evidence, sources) {
                s.title = "待重新理解的脉络".into();
                s.title_evidence.clear()
            }
        }
        self.connections.retain(|c| valid(&c.evidence, sources));
        self.proposals.retain(|p| {
            valid(&p.evidence, sources)
                && p.replacements.iter().all(|r| valid(&r.evidence, sources))
        })
    }
    pub fn denied(&self, ids: &[String]) -> Vec<&Denial> {
        let mut pending = ids.to_vec();
        let mut ancestors = Keys::new();
        while let Some(i) = pending.pop() {
            if ancestors.insert(i.clone())
                && let Some(s) = self.spines.get(&i)
            {
                pending.extend(s.predecessor_ids.clone())
            }
        }
        self.denials
            .iter()
            .filter(|d| ancestors.contains(&d.spine_id))
            .collect()
    }
    pub fn active(&self, k: &str) -> bool {
        self.spines.get(k).is_some_and(|s| s.status == "active")
    }
    pub fn hidden(&self, ids: &[String]) -> bool {
        ids.iter().any(|i| self.spines[i].visibility == "hidden")
    }
    pub fn apply(&mut self, v: &V, spans: &Spans, reconsider: bool) -> Option<()> {
        let op = v["op"].as_str()?;
        let required: &[&str] = match op {
            "create" => &["title", "summary"],
            "append" => &["spine_id", "kind", "text"],
            "link" => &["spine_ids", "text"],
            "propose" => &["operation", "spine_ids", "replacements", "reason"],
            _ => return None,
        };
        if required.iter().any(|k| v.get(*k).is_none())
            || v.as_object()?.keys().any(|k| {
                !required.contains(&k.as_str())
                    && !matches!(k.as_str(), "op" | "evidence_span_ids" | "context_span_ids")
            })
        {
            return None;
        }
        let proof = resolve(v, spans)?;
        if op == "create" {
            let title = text(v, "title")?;
            for s in self.spines.values() {
                if s.title == title
                    || s.status == "active"
                        && s.visibility == "hidden"
                        && proof
                            .iter()
                            .filter(|e| e.own())
                            .all(|e| overlaps(&s.basis(), &vec![e.clone()]))
                {
                    return None;
                }
            }
            let s = Spine::new(Replacement {
                title,
                summary: text(v, "summary")?,
                evidence: proof,
            });
            self.spines.insert(s.id.clone(), s);
            return Some(());
        }
        let mut ids = if op == "append" {
            vec![v["spine_id"].as_str()?.into()]
        } else {
            strings(&v["spine_ids"])?
        };
        ids.sort();
        ids.dedup();
        if ids.is_empty()
            || ids.iter().any(|i| !self.active(i))
            || self
                .denied(&ids)
                .iter()
                .any(|d| overlaps(&d.evidence_keys, &proof))
        {
            return None;
        }
        match op {
            "append" => {
                let s = self.spines.get_mut(&ids[0])?;
                let kind = v["kind"].as_str()?;
                let content = text(v, "text")?;
                if !matches!(kind, "summary" | "current_state") {
                    return None;
                }
                if !s.assertions.iter().any(|a| {
                    a.kind == kind && a.text == content && keys(&a.evidence) == keys(&proof)
                }) {
                    s.assertions.push(Assertion {
                        id: id(),
                        kind: kind.into(),
                        text: content,
                        evidence: proof,
                        created_at: now(),
                    })
                }
            }
            "link" => {
                if ids.len() < 2 {
                    return None;
                }
                if !self
                    .connections
                    .iter()
                    .any(|c| c.spine_ids == ids && keys(&c.evidence) == keys(&proof))
                {
                    self.connections.push(Link {
                        id: id(),
                        spine_ids: ids,
                        text: text(v, "text")?,
                        evidence: proof,
                        created_at: now(),
                    })
                }
            }
            _ => {
                let mut replacements = vec![];
                for r in v["replacements"].as_array()? {
                    if !exact(
                        r,
                        &["title", "summary", "evidence_span_ids", "context_span_ids"],
                    ) {
                        return None;
                    }
                    let evidence = resolve(r, spans)?;
                    if self
                        .denied(&ids)
                        .iter()
                        .any(|d| overlaps(&d.evidence_keys, &evidence))
                    {
                        return None;
                    }
                    replacements.push(Replacement {
                        title: text(r, "title")?,
                        summary: text(r, "summary")?,
                        evidence,
                    })
                }
                let kind = v["operation"].as_str()?;
                if !matches!(
                    (kind, ids.len(), replacements.len()),
                    ("rename", 1, 1) | ("merge", 2.., 1) | ("split", 1, 2..)
                ) {
                    return None;
                }
                let p = Proposal {
                    id: id(),
                    user_requested: reconsider,
                    operation: kind.into(),
                    spine_ids: ids,
                    replacements,
                    reason: text(v, "reason")?,
                    evidence: proof,
                    created_at: now(),
                };
                let k = p.key();
                if reconsider {
                    self.rejected_proposals.retain(|x| x != &k);
                    self.proposals.retain(|x| x.key() != k)
                }
                if self.rejected_proposals.contains(&k) {
                    return None;
                }
                if !self.proposals.iter().any(|x| x.key() == k) {
                    self.proposals.push(p)
                }
            }
        }
        Some(())
    }
    fn invalidate(&mut self, k: &str) {
        self.proposals
            .retain(|p| !p.spine_ids.iter().any(|i| i == k));
        self.analysis_fingerprint.clear()
    }
    pub fn edit(&mut self, k: &str, title: Option<String>, visibility: Option<String>) {
        if title.is_none() && visibility.is_none() {
            return;
        }
        let s = &mut self.spines[k];
        if let Some(t) = title {
            s.rename(t)
        }
        if let Some(v) = visibility {
            s.visibility = v;
            if s.visibility == "hidden" {
                s.suppression_keys = s.basis()
            }
        }
        self.invalidate(k)
    }
    pub fn deny(&mut self, k: &str, aid: &str) -> Option<()> {
        let s = self.spines.get_mut(k)?;
        let denied = keys(&s.assertions.iter().find(|a| a.id == aid)?.evidence);
        s.assertions.retain(|a| !overlaps(&denied, &a.evidence));
        self.connections
            .retain(|c| !c.spine_ids.iter().any(|i| i == k) || !overlaps(&denied, &c.evidence));
        self.denials.push(Denial {
            spine_id: k.into(),
            evidence_keys: denied,
        });
        self.invalidate(k);
        Some(())
    }
    pub fn decide(&mut self, k: &str, accept: bool) -> Option<()> {
        let p = self.proposals.iter().find(|p| p.id == k)?.clone();
        let ids = &p.spine_ids;
        if ids.iter().any(|i| !self.active(i)) {
            return None;
        }
        if !accept {
            self.rejected_proposals.push(p.key())
        } else if p.operation == "rename" {
            self.spines[&ids[0]].rename(p.replacements[0].title.clone())
        } else {
            let mut children = vec![];
            for r in p.replacements {
                let basis = keys(&r.evidence);
                let mut child = Spine::new(r);
                child.predecessor_ids = ids.clone();
                let mut history = IndexMap::new();
                for i in ids {
                    for a in &self.spines[i].assertions {
                        if p.operation == "merge" || !keys(&a.evidence).is_disjoint(&basis) {
                            history.insert(a.id.clone(), a.clone());
                        }
                    }
                }
                child.assertions.splice(0..0, history.into_values());
                if self.hidden(ids) {
                    child.visibility = "hidden".into();
                    child.suppression_keys = child.basis();
                    for i in ids {
                        child.suppression_keys.extend(self.spines[i].basis())
                    }
                }
                children.push(child.id.clone());
                self.spines.insert(child.id.clone(), child);
            }
            for i in ids {
                let s = &mut self.spines[i];
                s.status = "archived".into();
                s.successor_ids = children.clone()
            }
        }
        self.proposals
            .retain(|q| q.id != k && (!accept || !q.spine_ids.iter().any(|i| ids.contains(i))));
        self.analysis_fingerprint.clear();
        Some(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Spans {
        let sources = Sources::from([(
            "f".into(),
            json!({"id":"f","content":"苹果 香蕉 梨","created_at":"t","speaker":"user","dependencies":[]}),
        )]);
        locate(&sources,&json!({"spans":(["苹果","香蕉","梨"]).map(|q|json!({"source_id":"f","quote":q,"stance":"asserted","attribution":"self"}))})).unwrap()
    }
    fn create(title: &str, k: &str) -> V {
        json!({"op":"create","title":title,"summary":"描述","evidence_span_ids":[k]})
    }
    fn propose(kind: &str, ids: &[String], keys: &[&str]) -> V {
        let replacements=keys.iter().map(|k|json!({"title":k,"summary":"说明","evidence_span_ids":[k],"context_span_ids":[]})).collect::<Vec<_>>();
        json!({"op":"propose","operation":kind,"spine_ids":ids,"replacements":replacements,"reason":"reason","evidence_span_ids":[keys[0]]})
    }
    #[test]
    fn denial_survives_merge_and_split() {
        let spans = fixture();
        let mut w = Workspace::default();
        for (title, k) in [("一", "f:0:2"), ("二", "f:3:5")] {
            w.apply(&create(title, k), &spans, false).unwrap()
        }
        let ids = w.spines.keys().cloned().collect::<Vec<_>>();
        let aid = w.spines[&ids[0]].assertions[0].id.clone();
        w.deny(&ids[0], &aid).unwrap();
        let merge = propose("merge", &ids, &["f:3:5"]);
        w.apply(&merge, &spans, false).unwrap();
        w.decide(&w.proposals[0].id.clone(), false).unwrap();
        assert!(w.apply(&merge, &spans, false).is_none());
        w.apply(&merge, &spans, true).unwrap();
        w.decide(&w.proposals[0].id.clone(), true).unwrap();
        let child = w.spines[&ids[0]].successor_ids[0].clone();
        assert!(!w.active(&ids[0]));
        w.edit(&child, None, Some("hidden".into()));
        assert!(w.apply(&create("重复", "f:3:5"), &spans, false).is_none());
        let split = propose("split", std::slice::from_ref(&child), &["f:3:5", "f:6:7"]);
        w.apply(&split, &spans, false).unwrap();
        w.decide(&w.proposals[0].id.clone(), true).unwrap();
        for k in w.spines[&child].successor_ids.clone() {
            assert_eq!(w.spines[&k].visibility, "hidden");
            assert!(w.apply(&json!({"op":"append","kind":"summary","text":"被否认","spine_id":k,"evidence_span_ids":["f:0:2"]}),&spans,false).is_none());
        }
    }
    #[test]
    fn overlapping_quotes_and_assistant_attribution() {
        let s = json!({"id":"a","content":"aaa","speaker":"assistant","dependencies":[]});
        assert!(quote(&s, "aa").is_none());
        let a = Sources::from([("a".into(), s)]);
        let mut r = json!({"spans":[{"source_id":"a","quote":"aaa","stance":"asserted","attribution":"self"}]});
        assert!(locate(&a, &r).is_none());
        r["spans"][0]["attribution"] = json!("assistant");
        let spans = locate(&a, &r).unwrap();
        assert!(resolve(&json!({"evidence_span_ids":["a:0:3"]}), &spans).is_none());
        let p = &fixture()["f:0:2"].proof;
        assert!(overlaps(
            &Keys::from([format!("f:{}:1:4", p.content_hash)]),
            &vec![p.clone()]
        ));
    }
}
