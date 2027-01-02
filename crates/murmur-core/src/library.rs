//! Account-scoped threads and summaries. Pagination state belongs to one list and filter.
use super::*;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::oneshot;

#[derive(Clone)]
pub struct Request {
    pub(crate) method: Method,
    pub(crate) path: Vec<String>,
    pub(crate) query: Vec<(&'static str, String)>,
    pub(crate) body: Option<Value>,
}
impl Request {
    pub(crate) fn valid_path(&self) -> bool {
        !self.path.iter().any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
        })
    }

    pub(crate) fn new(method: Method, path: &[&str], body: Option<Value>) -> Self {
        Self {
            method,
            path: path.iter().map(|s| s.to_string()).collect(),
            query: vec![],
            body,
        }
    }
    pub(crate) fn get(path: &[&str]) -> Self {
        Self::new(Method::GET, path, None)
    }
    pub(crate) fn query(mut self, key: &'static str, value: impl ToString) -> Self {
        self.query.push((key, value.to_string()));
        self
    }
    pub fn method(&self) -> &Method {
        &self.method
    }
    pub fn path(&self) -> &[String] {
        &self.path
    }
    pub fn parameters(&self) -> &[(&'static str, String)] {
        &self.query
    }
    pub fn body(&self) -> Option<&Value> {
        self.body.as_ref()
    }
}

pub(crate) struct Job {
    request: Request,
    reply: oneshot::Sender<Result<Value, Error>>,
}
impl Job {
    pub async fn run(self, session: &Session, remote: &dyn Remote) {
        if self.reply.is_closed() {
            return;
        }
        let result = self.request.execute(session, remote).await;
        let _ = self.reply.send(result);
    }
}

impl Request {
    pub(crate) async fn execute(
        &self,
        session: &Session,
        remote: &dyn Remote,
    ) -> Result<Value, Error> {
        let mut changes =
            if self.method == Method::GET && self.path.first().is_some_and(|p| p == "fragments") {
                Some(session.update(|s| Ok(s.observe_cache())).await?)
            } else {
                None
            };
        let result = remote.library(self).await;
        if matches!(result, Err(UploadError::Unauthorized)) {
            session
                .update(|s| {
                    s.publish(|v| v.needs_login = true);
                    Ok(())
                })
                .await?;
        }
        let data = result.map_err(Error::Library)?;
        let (id, enabled) = match self.path.as_slice() {
            [resource, id] if resource == "fragments" && self.method == Method::GET => (id, None),
            [resource, id, action]
                if resource == "fragments" && action == "spine-participation" =>
            {
                (
                    id,
                    Some(
                        self.body
                            .as_ref()
                            .and_then(|v| v["enabled"].as_bool())
                            .ok_or(Error::InvalidInput)?,
                    ),
                )
            }
            _ => return Ok(data),
        };
        let item: PageItem = serde_json::from_value(data).map_err(|_| Error::InvalidResponse)?;
        if item.fragment.id != *id
            || enabled.is_some_and(|v| v != item.fragment.spine_analysis_enabled)
        {
            return Err(Error::InvalidResponse);
        }
        session
            .update(move |s| {
                let changed = changes.as_mut().is_some_and(|rx| {
                    std::iter::from_fn(|| rx.try_recv().ok()).any(|id| id == item.fragment.id)
                });
                drop(changes);
                let saved_id = item.fragment.id.clone();
                s.write(|tx, owner| store::merge_snapshot(tx, owner, item, changed))?;
                s.cache_changed(&saved_id);
                Ok(())
            })
            .await?;
        Ok(Value::Null)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub created_at: String,
    pub updated_at: String,
    pub fragment_count: usize,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ThreadDetail {
    #[serde(flatten)]
    pub thread: Thread,
    pub fragments: Vec<FragmentBrief>,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FragmentBrief {
    pub id: String,
    pub content: String,
    pub title: String,
    pub tags: Vec<String>,
    pub created_at: String,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    Daily,
    Weekly,
    Reflection,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Summary {
    pub id: String,
    #[serde(rename = "type")]
    pub period: Period,
    pub date_range_start: String,
    pub date_range_end: String,
    pub content: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub fragment_count: usize,
    #[serde(default)]
    pub trigger_reason: String,
    #[serde(default)]
    pub spine_ids: Vec<String>,
    #[serde(default)]
    pub title: String,
}

#[derive(Deserialize)]
struct Batch<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
    has_more: bool,
}
pub struct Listing<T> {
    session: Session,
    request: Request,
    id: fn(&T) -> &str,
    items: Vec<T>,
    cursor: Option<String>,
    started: bool,
}
impl<T: serde::de::DeserializeOwned> Listing<T> {
    fn new(session: &Session, request: Request, id: fn(&T) -> &str) -> Self {
        Self {
            session: session.clone(),
            request: request.query("limit", 20),
            id,
            items: vec![],
            cursor: None,
            started: false,
        }
    }
    pub fn items(&self) -> &[T] {
        if self.session.updates.borrow().closed {
            &[]
        } else {
            &self.items
        }
    }
    pub fn has_more(&self) -> bool {
        !self.session.updates.borrow().closed && (!self.started || self.cursor.is_some())
    }
    pub async fn refresh(&mut self) -> Result<(), Error> {
        self.fetch(true).await
    }
    pub async fn load_more(&mut self) -> Result<(), Error> {
        self.fetch(false).await
    }
    async fn fetch(&mut self, reset: bool) -> Result<(), Error> {
        self.session.check_library()?;
        let mut request = self.request.clone();
        if !reset && self.started {
            let Some(cursor) = &self.cursor else {
                return Ok(());
            };
            request = request.query("cursor", cursor);
        }
        let batch: Batch<T> = self.session.request(request).await?;
        if batch.has_more != batch.next_cursor.is_some()
            || batch.has_more
                && (batch.items.is_empty()
                    || batch.next_cursor.as_deref() == Some("")
                    || !reset && batch.next_cursor == self.cursor)
        {
            return Err(Error::InvalidPage);
        }
        if reset {
            self.items.clear();
        }
        for item in batch.items {
            if let Some(old) = self
                .items
                .iter_mut()
                .find(|old| (self.id)(old) == (self.id)(&item))
            {
                *old = item;
            } else {
                self.items.push(item);
            }
        }
        self.started = true;
        self.cursor = batch.next_cursor;
        Ok(())
    }
}

impl Session {
    fn check_library(&self) -> Result<(), Error> {
        let state = self.updates.borrow();
        if state.closed {
            Err(Error::SessionChanged)
        } else if self.account.is_none() {
            Err(Error::Guest)
        } else if state.needs_login {
            Err(Error::Library(UploadError::Unauthorized))
        } else {
            Ok(())
        }
    }
    pub(crate) async fn request<T: serde::de::DeserializeOwned>(
        &self,
        request: Request,
    ) -> Result<T, Error> {
        self.check_library()?;
        if !request.valid_path() {
            return Err(Error::InvalidInput);
        }
        // The caller owns GET cancellation. Commands stay on the session queue
        // so navigation cannot interrupt a submitted mutation.
        if request.method == Method::GET {
            let mut status = self.updates.clone();
            let read = async {
                let _permit = self
                    .reads
                    .acquire()
                    .await
                    .map_err(|_| Error::SessionChanged)?;
                let remote = self
                    .remote
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                    .ok_or(Error::SessionChanged)?;
                request.execute(self, remote.as_ref()).await
            };
            let data = tokio::select! {
                biased;
                _ = status.wait_for(|v| v.closed || v.needs_login) => {
                    return Err(self.check_library().err().unwrap_or(Error::SessionChanged));
                }
                data = read => data?,
            };
            self.check_library()?;
            return serde_json::from_value(data).map_err(|_| Error::InvalidResponse);
        }
        let (reply, result) = oneshot::channel();
        let closed = || self.check_library().err().unwrap_or(Error::SessionChanged);
        self.library
            .send(Job { request, reply })
            .await
            .map_err(|_| closed())?;
        let data = result.await.map_err(|_| closed())?;
        self.check_library()?;
        serde_json::from_value(data?).map_err(|_| Error::InvalidResponse)
    }
    pub async fn refresh_fragment(&self, id: &str) -> Result<(), Error> {
        self.request(Request::get(&["fragments", id])).await
    }

    pub fn threads(&self) -> Listing<Thread> {
        Listing::new(self, Request::get(&["threads"]), |t: &Thread| &t.id)
    }
    pub async fn thread(&self, id: &str) -> Result<ThreadDetail, Error> {
        self.request(Request::get(&["threads", id])).await
    }
    pub async fn refresh_thread(&self, id: &str) -> Result<Thread, Error> {
        self.request(Request::new(
            Method::POST,
            &["threads", id, "refresh"],
            None,
        ))
        .await
    }
    pub fn summaries(&self, period: Option<Period>) -> Listing<Summary> {
        let mut request = Request::get(&["summaries"]);
        if let Some(period) = period {
            request = request.query(
                "type",
                match period {
                    Period::Daily => "daily",
                    Period::Weekly => "weekly",
                    Period::Reflection => "reflection",
                },
            );
        }
        Listing::new(self, request, |s: &Summary| &s.id)
    }
    pub async fn summary(&self, id: &str) -> Result<Summary, Error> {
        self.request(Request::get(&["summaries", id])).await
    }
    pub async fn current_summary(&self, period: Period) -> Result<Option<Summary>, Error> {
        let path = match period {
            Period::Daily => "today",
            Period::Weekly | Period::Reflection => "this-week",
        };
        match self.request(Request::get(&["summaries", path])).await {
            Err(Error::Library(UploadError::NotFound)) => Ok(None),
            other => other,
        }
    }
    pub async fn generate_summary(
        &self,
        period: Period,
        date: Option<chrono::NaiveDate>,
        force: bool,
    ) -> Result<Summary, Error> {
        self.request(Request::new(
            Method::POST,
            &["summaries", "generate"],
            Some(json!({"type":period,"date":date,"force":force})),
        ))
        .await
    }
}
