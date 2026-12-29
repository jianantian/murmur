//! Server projections are returned as snapshots. Refetch after changes to evidence.
use super::*;
use crate::library::Request;
use reqwest::Method;
use serde_json::json;

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Visible,
    Hidden,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Archived,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Rename,
    Merge,
    Split,
}
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    User,
    Assistant,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OffsetUnit {
    UnicodeCodePoint,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssertionKind {
    Summary,
    CurrentState,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Fragment,
    Dialogue,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub source_id: String,
    pub quote: String,
    pub start: usize,
    pub end: usize,
    pub content_hash: String,
    pub created_at: String,
    pub speaker: Speaker,
    pub offset_unit: OffsetUnit,
    pub attribution: Option<String>,
    pub temporal_scope: Option<String>,
    pub stance: Option<String>,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub content: String,
    pub content_hash: String,
    pub created_at: String,
    pub speaker: Speaker,
    pub kind: SourceKind,
}
impl Source {
    /// Translate server code point offsets into a verified UTF-8 slice.
    pub fn quote(&self, e: &Evidence) -> Option<&str> {
        if self.id != e.source_id
            || self.content_hash != e.content_hash
            || self.speaker != e.speaker
            || e.start >= e.end
        {
            return None;
        }
        let offset = |n| {
            self.content
                .char_indices()
                .map(|(i, _)| i)
                .chain([self.content.len()])
                .nth(n)
        };
        self.content
            .get(offset(e.start)?..offset(e.end)?)
            .filter(|q| *q == e.quote)
    }
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Assertion {
    pub id: String,
    pub kind: AssertionKind,
    pub text: String,
    pub evidence: Vec<Evidence>,
    pub created_at: String,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Spine {
    pub id: String,
    pub title: String,
    pub visibility: Visibility,
    pub status: Status,
    pub predecessor_ids: Vec<String>,
    pub successor_ids: Vec<String>,
    pub assertions: Vec<Assertion>,
    pub created_at: String,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Connection {
    pub id: String,
    pub spine_ids: Vec<String>,
    pub text: String,
    pub evidence: Vec<Evidence>,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Original {
    pub id: String,
    pub title: String,
    pub summary: String,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub title: String,
    pub summary: String,
    pub evidence: Vec<Evidence>,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub operation: Operation,
    pub result_visibility: Option<Visibility>,
    pub spine_ids: Vec<String>,
    pub before: Vec<Original>,
    pub replacements: Vec<Replacement>,
    pub reason: String,
    pub evidence: Vec<Evidence>,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct SpineView {
    pub revision: u64,
    pub spines: Vec<Spine>,
    pub connections: Vec<Connection>,
    pub proposals: Vec<Proposal>,
    pub notice: Option<String>,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub role: Speaker,
    pub content: String,
    pub evidence: Vec<Evidence>,
    pub created_at: String,
}
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct SpineDetail {
    #[serde(flatten)]
    pub spine: Spine,
    pub revision: u64,
    pub connections: Vec<Connection>,
    pub proposals: Vec<Proposal>,
    pub messages: Vec<Message>,
}

fn checked(value: &str, max: usize) -> Result<&str, Error> {
    let text = value.trim();
    if text.is_empty() || text.chars().count() > max {
        Err(Error::InvalidInput)
    } else {
        Ok(text)
    }
}
impl Session {
    pub async fn spines(&self, include_hidden: bool) -> Result<SpineView, Error> {
        self.request(Request::get(&["spines"]).query("include_hidden", include_hidden))
            .await
    }
    pub async fn review_spines(&self) -> Result<SpineView, Error> {
        self.request(Request::new(Method::POST, &["spines", "review"], None))
            .await
    }
    pub async fn spine(&self, id: &str) -> Result<SpineDetail, Error> {
        self.request(Request::get(&["spines", id])).await
    }
    pub async fn spine_source(&self, id: &str) -> Result<Source, Error> {
        self.request(Request::get(&["spines", "sources", id])).await
    }
    pub async fn edit_spine(
        &self,
        id: &str,
        title: Option<&str>,
        visibility: Option<Visibility>,
    ) -> Result<SpineDetail, Error> {
        let mut body = json!({});
        if let Some(title) = title {
            body["title"] = json!(checked(title, 200)?);
        }
        if let Some(v) = visibility {
            body["visibility"] = json!(v);
        }
        if body == json!({}) {
            return Err(Error::InvalidInput);
        }
        self.request(Request::new(Method::PUT, &["spines", id], Some(body)))
            .await
    }
    pub async fn adjust_spine(&self, id: &str, text: &str) -> Result<SpineView, Error> {
        self.request(Request::new(
            Method::POST,
            &["spines", id, "adjust"],
            Some(json!({"text":checked(text,10000)?})),
        ))
        .await
    }
    pub async fn message_spine(&self, id: &str, text: &str) -> Result<SpineDetail, Error> {
        self.request(Request::new(
            Method::POST,
            &["spines", id, "messages"],
            Some(json!({"text":checked(text,10000)?})),
        ))
        .await
    }
    pub async fn decide_proposal(&self, id: &str, accept: bool) -> Result<SpineView, Error> {
        self.request(Request::new(
            Method::POST,
            &["spines", "proposals", id, "decision"],
            Some(json!({"accept":accept})),
        ))
        .await
    }
    pub async fn deny_assertion(&self, id: &str, assertion: &str) -> Result<SpineDetail, Error> {
        self.request(Request::new(
            Method::POST,
            &["spines", id, "assertions", assertion, "deny"],
            None,
        ))
        .await
    }
    pub async fn set_spine_participation(&self, id: &str, enabled: bool) -> Result<(), Error> {
        self.request(Request::new(
            Method::PUT,
            &["fragments", id, "spine-participation"],
            Some(json!({"enabled":enabled})),
        ))
        .await
    }
}
