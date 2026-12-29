use super::*;
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

#[derive(Debug, Deserialize)]
pub struct PageItem {
    #[serde(flatten)]
    pub fragment: Fragment,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub input_type: String,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub items: Vec<PageItem>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loading {
    Refresh,
    More,
    SyncAll,
}

pub(crate) struct Request {
    how: Loading,
    reply: oneshot::Sender<Result<(), Error>>,
    permit: OwnedSemaphorePermit,
}

#[derive(Clone)]
pub(crate) struct Requests {
    tx: mpsc::Sender<Request>,
    gate: Arc<Semaphore>,
}

pub(crate) fn channel() -> (Requests, mpsc::Receiver<Request>) {
    let (tx, rx) = mpsc::channel(1);
    (
        Requests {
            tx,
            gate: Arc::new(Semaphore::new(1)),
        },
        rx,
    )
}

impl Session {
    /// Begin a fresh traversal. Existing rows remain visible while offline.
    pub async fn refresh(&self) -> Result<(), Error> {
        self.wait_for_page(Loading::Refresh).await
    }

    /// Fetch one page after the last successful response. No-op at the end.
    pub async fn load_more(&self) -> Result<(), Error> {
        self.wait_for_page(Loading::More).await
    }

    /// Reconcile the complete account history, including deletions. Stop on the
    /// first failure, leaving the last committed cursor available for load_more.
    pub async fn sync_all(&self) -> Result<(), Error> {
        self.wait_for_page(Loading::SyncAll).await
    }

    async fn wait_for_page(&self, how: Loading) -> Result<(), Error> {
        self.request_page(how)?.await.unwrap_or_else(|_| {
            if self.updates.borrow().needs_login {
                Err(Error::Page(UploadError::Unauthorized))
            } else {
                Err(Error::SessionChanged)
            }
        })
    }

    pub(crate) fn request_page(
        &self,
        how: Loading,
    ) -> Result<oneshot::Receiver<Result<(), Error>>, Error> {
        let view = self.updates.borrow();
        if view.closed {
            return Err(Error::SessionChanged);
        }
        if self.account.is_none() {
            return Err(Error::Guest);
        }
        if view.needs_login {
            return Err(Error::Page(UploadError::Unauthorized));
        }
        let permit = self
            .pages
            .gate
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy)?;
        let (reply, rx) = oneshot::channel();
        self.pages
            .tx
            .try_send(Request { how, reply, permit })
            .map_err(|_| Error::SessionChanged)?;
        Ok(rx)
    }
}

#[derive(Default)]
pub(crate) struct Pager {
    cursor: Option<String>,
    seen: HashSet<String>,
}

#[derive(Default)]
struct PageStats {
    pages: usize,
    items: usize,
    network: std::time::Duration,
    apply: std::time::Duration,
}

impl Pager {
    pub async fn serve(
        &mut self,
        session: &Session,
        remote: &dyn Remote,
        mut request: Request,
        telemetry: Option<&telemetry::TelemetryClient>,
    ) {
        let started = std::time::Instant::now();
        let initial = session.updates.borrow().entries.len();
        let mut stats = PageStats::default();
        let mut first = request.how != Loading::More;
        let result = loop {
            let result = self
                .fetch(session, remote, &mut request, first, &mut stats)
                .await;
            if request.reply.is_closed() && result.is_ok() {
                drop(request.permit);
                let _ = session
                    .update(|s| {
                        s.publish(|v| v.loading = None);
                        Ok(())
                    })
                    .await;
                return;
            }
            if result.is_err() || request.how != Loading::SyncAll || self.cursor.is_none() {
                break result;
            }
            first = false;
        };
        if let Some(client) = telemetry {
            let outcome = match &result {
                Ok(()) => "ok",
                Err(Error::Page(UploadError::Transient)) => "transient",
                Err(Error::Page(UploadError::Unauthorized)) => "unauthorized",
                Err(Error::Page(_)) => "remote",
                Err(Error::InvalidPage) => "invalid_page",
                Err(Error::Storage) => "storage",
                Err(_) => "interrupted",
            };
            let how = match request.how {
                Loading::More => "more",
                Loading::Refresh => "refresh",
                Loading::SyncAll => "sync_all",
            };
            let final_rows = session.updates.borrow().entries.len();
            client.record(
                "timeline_read_end",
                serde_json::json!({
                    "how": how, "ok": result.is_ok(),
                    "error_code": result.is_err().then_some(outcome),
                    "outcome": outcome, "initial_rows": initial,
                    "final_rows": final_rows,
                    "pages": stats.pages, "items": stats.items,
                    "network_ms": stats.network.as_millis() as u64,
                    "apply_ms": stats.apply.as_millis() as u64,
                    "latency_ms": started.elapsed().as_millis() as u64,
                }),
            );
        }
        if let Err(error) = result.clone() {
            let _ = session
                .update(move |s| {
                    s.publish(|view| {
                        view.loading = None;
                        view.needs_login |= error == Error::Page(UploadError::Unauthorized);
                        view.storage_error |= error == Error::Storage;
                        view.page_error = Some(error);
                    });
                    Ok(())
                })
                .await;
        }
        drop(request.permit);
        let _ = request.reply.send(result);
    }

    async fn fetch(
        &mut self,
        session: &Session,
        remote: &dyn Remote,
        request: &mut Request,
        first: bool,
        stats: &mut PageStats,
    ) -> Result<(), Error> {
        if !first && self.cursor.is_none() {
            return Ok(());
        }
        let how = request.how;
        let mut changes = session
            .update(move |s| {
                s.publish(|view| {
                    view.loading = Some(how);
                    view.page_error = None;
                });
                Ok(s.observe_cache())
            })
            .await?;
        let cursor = if first { None } else { self.cursor.as_deref() };
        let started = std::time::Instant::now();
        let page = tokio::select! {
            biased;
            _ = request.reply.closed() => {
                return Ok(());
            }
            result = remote.list(cursor) => result,
        };
        stats.network += started.elapsed();
        let page = page.map_err(Error::Page)?;
        if page.has_more != page.next_cursor.is_some()
            || page
                .next_cursor
                .as_ref()
                .is_some_and(|c| c.is_empty() || (!first && self.seen.contains(c)))
            || page.items.iter().any(|item| item.fragment.id.is_empty())
        {
            return Err(Error::InvalidPage);
        }
        let next = page.next_cursor.clone();
        let items = page.items.len();
        let started = std::time::Instant::now();
        let applied = session
            .update(move |s| {
                let more = page.has_more;
                let mut protected = HashSet::new();
                while let Ok(id) = changes.try_recv() {
                    protected.insert(id);
                }
                drop(changes);
                let mut removed = Vec::new();
                s.write_with(
                    |tx, owner| {
                        let (deleted, modified) = store::merge(tx, owner, page, first, &protected)?;
                        removed = deleted;
                        Ok(modified)
                    },
                    |view| {
                        if how != Loading::SyncAll || !more {
                            view.loading = None;
                        }
                        view.has_more = more;
                        view.history_complete = !more;
                    },
                )?;
                for id in removed {
                    s.cache_changed(&id);
                }
                Ok(())
            })
            .await;
        stats.apply += started.elapsed();
        applied?;
        stats.pages += 1;
        stats.items += items;
        if first {
            self.seen.clear();
        }
        if let Some(c) = &next {
            self.seen.insert(c.clone());
        }
        self.cursor = next;
        Ok(())
    }
}
