//! Spines: how the account's fragments connect, as the server sees them.
//! A snapshot belongs to one account: the host drops them all when it changes.
use crate::store::Capture;
use murmur_core::{
    Error, Session, UploadError,
    spines::{Evidence, Source, SpineDetail, SpineView, Visibility},
};
use nsh_core::element::{LayoutAnimation, LayoutCurve, LayoutTransition};
use nsh_core::prelude::*;
use std::sync::Arc;

/// The overview's state: the account's spines, and what the user asked of them.
#[derive(Clone, Copy)]
pub struct Spines {
    /// The account's view; `None` until it was read.
    pub view: Signal<Arc<Option<SpineView>>>,
    pub loading: Signal<bool>,
    /// A change is running on the server.
    pub busy: Signal<bool>,
    pub error: Signal<&'static str>,
    /// What the last review said of its own result.
    pub notice: Signal<String>,
    pub hidden: Signal<bool>,
    /// The owner of the window's spine state. Every change runs under it,
    /// whatever control started it: a control inside a branch that flips (a
    /// toggle, a button giving way to its busy state) takes its own owner
    /// with it, and a change must still land when its page is left.
    owner: Owner,
    /// Bumped whenever the server's view may have changed: the pages read again.
    version: Signal<u64>,
    /// The account the state belongs to; a result of an earlier one is dropped.
    epoch: Stored<u64>,
    /// The newest read; an older one still in flight is dropped when it lands.
    read: Stored<u64>,
}

impl Spines {
    pub fn new() -> Self {
        Self {
            view: signal(Arc::default()),
            loading: signal(false),
            busy: signal(false),
            error: signal(""),
            notice: signal(String::new()),
            hidden: signal(false),
            owner: Owner::current(),
            version: signal_with(0u64, SignalEquals::Never),
            epoch: stored(0u64),
            read: stored(0u64),
        }
    }

    /// Forgets the account's view. What is still in flight for it is dropped.
    pub fn reset(self) {
        self.epoch.with(|e| *e += 1);
        self.view.set(Arc::default());
        self.loading.set(false);
        self.busy.set(false);
        self.error.set("");
        self.notice.set(String::new());
        self.hidden.set(false);
        self.version.update(|v| *v += 1);
    }

    /// Keeps the overview current while it is the page in front: it reads
    /// again when the server's view may have changed, and when a page above
    /// it is left.
    pub fn watch(self, state: Capture) {
        effect(move || {
            let section = state.nav.section.get();
            let front = state
                .nav
                .routes
                .with(|r| r.is_empty() && section == crate::store::Section::Spines);
            let _ = self.version.get();
            untracked(|| {
                if front {
                    self.load(state);
                }
            });
        });
    }

    /// Reads the account's view.
    pub fn load(self, state: Capture) {
        let Some(session) = state.session.get() else {
            return;
        };
        if !state.signed_in.get_untracked() {
            return;
        }
        let epoch = self.epoch.get();
        let read = self.read.get() + 1;
        self.read.replace(read);
        let hidden = self.hidden.get_untracked();
        self.loading.set(true);
        self.owner.run(|| {
            spawn(async move {
                let result = session.spines(hidden).await;
                if self.epoch.get() != epoch || self.read.get() != read {
                    return;
                }
                self.loading.set(false);
                match result {
                    Ok(view) => {
                        read_again(self.error);
                        settle();
                        self.view.set(Arc::new(Some(view)));
                    }
                    Err(e) => self.error.set(read_message(&e)),
                }
            })
        });
    }

    /// Reads again at the user's request; what the last read left is gone.
    pub fn retry(self, state: Capture) {
        self.error.set("");
        self.load(state);
    }

    /// Shows the hidden spines too, or only the visible ones.
    pub fn show_hidden(self, state: Capture, hidden: bool) {
        self.hidden.set(hidden);
        self.retry(state);
    }

    /// Asks the server to read the account's fragments into its spines again.
    pub fn review(self, state: Capture) {
        let Some(session) = state.session.get() else {
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        let epoch = self.epoch.get();
        self.busy.set(true);
        self.error.set("");
        self.owner.run(|| {
            spawn(async move {
                let result = session.review_spines().await;
                if self.epoch.get() != epoch {
                    return;
                }
                self.busy.set(false);
                if let Ok(view) = &result {
                    self.notice.set(view.notice.clone().unwrap_or_default());
                }
                settled(state, epoch, Some(self.error), &result.map(|_| ()));
            })
        });
    }
}

#[derive(Clone, PartialEq)]
pub struct Adjustment {
    pub request: String,
    pub new_ids: Vec<String>,
}

/// One spine's page: its own state, gone with the page. A change it started
/// outlives it, so that the account's view is read again when it lands.
#[derive(Clone, Copy)]
pub struct Detail {
    id: Stored<Arc<str>>,
    /// What the page's reads are made under: they go when the page does.
    owner: Owner,
    pub spine: Signal<Arc<Option<SpineDetail>>>,
    pub loading: Signal<bool>,
    pub busy: Signal<bool>,
    pub error: Signal<&'static str>,
    /// The draft is a request to adjust the spine, not a message.
    pub adjusting: Signal<bool>,
    inactive_draft: Stored<String>,
    pub suggestions_open: Signal<bool>,
    // A successful POST can return no proposals. Only reveal the result
    // after the winning detail read has replaced the old decisions.
    pending_request: Stored<Option<String>>,
    pub adjustment: Signal<Option<Adjustment>>,
    pub draft: Signal<String>,
    pub name: Signal<String>,
    /// An input method is composing: what is typed is not final.
    pub composing: Signal<bool>,
    read: Stored<u64>,
}

impl Detail {
    /// Makes the page's state and reads the spine; it reads again whenever
    /// the server's view may have changed.
    pub fn new(state: Capture, id: &str) -> Self {
        let detail = Self {
            id: stored(Arc::from(id)),
            owner: Owner::current(),
            spine: signal(Arc::default()),
            loading: signal(false),
            busy: signal(false),
            error: signal(""),
            adjusting: signal(false),
            inactive_draft: stored(String::new()),
            suggestions_open: signal(false),
            pending_request: stored(None),
            adjustment: signal(None),
            draft: signal(String::new()),
            name: signal(String::new()),
            composing: signal(false),
            read: stored(0u64),
        };
        effect(move || {
            let _ = state.spines.version.get();
            untracked(|| detail.load(state));
        });
        detail
    }

    /// Reads the spine. The newest read wins; an older one still in flight is
    /// dropped when it lands.
    pub fn load(self, state: Capture) {
        let Some(session) = state.session.get() else {
            return;
        };
        let read = self.read.get() + 1;
        self.read.replace(read);
        let id = self.id.get();
        self.loading.set(true);
        self.owner.run(|| {
            spawn(async move {
                let result = session.spine(&id).await;
                // The page may be gone by now: its signals go with it.
                if self.read.try_with(|r| *r) != Some(read) {
                    return;
                }
                self.loading.set(false);
                match result {
                    Ok(spine) => {
                        read_again(self.error);
                        settle();
                        self.reconcile_adjustment(&spine);
                        self.spine.set(Arc::new(Some(spine)));
                    }
                    Err(e) => self.error.set(read_message(&e)),
                }
            })
        });
    }

    fn reconcile_adjustment(self, spine: &SpineDetail) {
        if let Some(request) = self.pending_request.replace(None) {
            let previous = self.spine.get_untracked();
            let existed = |id: &str| {
                previous
                    .as_ref()
                    .as_ref()
                    .is_some_and(|d| d.proposals.iter().any(|p| p.id == id))
            };
            let new_ids = spine
                .proposals
                .iter()
                .filter(|p| p.spine_ids.contains(&spine.spine.id) && !existed(&p.id))
                .map(|p| p.id.clone())
                .collect();
            self.adjustment.set(Some(Adjustment { request, new_ids }));
            self.suggestions_open.set(true);
        } else if self.adjustment.with_untracked(|a| {
            a.as_ref().is_some_and(|a| {
                !a.new_ids.is_empty() && !spine.proposals.iter().any(|p| a.new_ids.contains(&p.id))
            })
        }) {
            self.adjustment.set(None);
        }
    }

    /// Saves the name the user typed.
    pub fn rename(self, state: Capture) {
        let name = self.name.get_untracked();
        if self.composing.get_untracked() || name.trim().is_empty() {
            return;
        }
        self.change(state, move |session: Session, id: Arc<str>| async move {
            let result = session.edit_spine(&id, Some(&name), None).await.map(|_| ());
            // The page may be gone by now: its signals go with it.
            if result.is_ok() {
                self.name.try_set(String::new());
            }
            result
        });
    }

    /// Hides the spine from the overview, or shows it again.
    pub fn set_hidden(self, state: Capture, hidden: bool) {
        let visibility = if hidden {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        self.change(state, move |session: Session, id: Arc<str>| async move {
            session
                .edit_spine(&id, None, Some(visibility))
                .await
                .map(|_| ())
        });
    }

    // Chat text and instructions for structural changes have different recipients.
    pub fn switch_mode(self) {
        if self.busy.get_untracked() || self.composing.get_untracked() {
            return;
        }
        let next = self.inactive_draft.get();
        self.inactive_draft.replace(self.draft.get_untracked());
        self.draft.set(next);
        self.adjusting.update(|v| *v = !*v);
    }

    /// Sends the draft: a message, or a request to adjust the spine. A failed
    /// send gives the draft back.
    pub fn send(self, state: Capture) {
        let Some(session) = state.session.get() else {
            return;
        };
        let text = self.draft.get_untracked();
        if self.loading.get_untracked()
            || self.busy.get_untracked()
            || self.composing.get_untracked()
            || text.trim().is_empty()
        {
            return;
        }
        let adjusting = self.adjusting.get_untracked();
        let id = self.id.get();
        let epoch = state.spines.epoch.get();
        self.busy.set(true);
        self.error.set("");
        self.draft.set(String::new());
        state.spines.owner.run(|| {
            spawn(async move {
                let result = if adjusting {
                    session.adjust_spine(&id, &text).await.map(|_| ())
                } else {
                    session.message_spine(&id, &text).await.map(|_| ())
                };
                // The page may be gone by now: its signals go with it.
                let page = self.busy.try_set(false);
                if page {
                    if result.is_err() {
                        self.draft.set(text);
                    } else {
                        self.adjustment.set(None);
                        self.suggestions_open.set(false);
                        self.pending_request.replace(adjusting.then_some(text));
                    }
                }
                settled(state, epoch, page.then_some(self.error), &result);
            })
        });
    }

    /// Says one of the spine's assertions is wrong; the server withdraws it.
    pub fn deny(self, state: Capture, assertion: String) {
        self.change(state, move |session: Session, id: Arc<str>| async move {
            session.deny_assertion(&id, &assertion).await.map(|_| ())
        });
    }

    /// Accepts or turns down a proposal about this spine.
    pub fn decide(self, state: Capture, proposal: String, accept: bool) {
        self.change(state, move |session: Session, _: Arc<str>| async move {
            session.decide_proposal(&proposal, accept).await.map(|_| ())
        });
    }

    /// Runs a change on the server; the page reads again when it lands.
    fn change(
        self,
        state: Capture,
        run: impl AsyncFnOnce(Session, Arc<str>) -> Result<(), Error> + 'static,
    ) {
        let Some(session) = state.session.get() else {
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        let id = self.id.get();
        let epoch = state.spines.epoch.get();
        self.busy.set(true);
        self.error.set("");
        state.spines.owner.run(|| {
            spawn(async move {
                let result = run(session, id).await;
                // The page may be gone by now: its signals go with it.
                let page = self.busy.try_set(false);
                settled(state, epoch, page.then_some(self.error), &result);
            })
        });
    }
}

/// One source in full, as the page that shows where a quote comes from.
#[derive(Clone, Copy)]
pub struct Excerpt {
    evidence: Stored<Evidence>,
    owner: Owner,
    pub source: Signal<Arc<Option<Source>>>,
    pub loading: Signal<bool>,
    pub error: Signal<bool>,
}

impl Excerpt {
    /// Makes the page's state and reads the source.
    pub fn new(state: Capture, evidence: &Evidence) -> Self {
        let excerpt = Self {
            evidence: stored(evidence.clone()),
            owner: Owner::current(),
            source: signal(Arc::default()),
            loading: signal(false),
            error: signal(false),
        };
        excerpt.load(state);
        excerpt
    }

    /// The quote the page was opened for.
    pub fn evidence(&self) -> Evidence {
        self.evidence.get()
    }

    pub fn load(self, state: Capture) {
        let Some(session) = state.session.get() else {
            return;
        };
        let id = self.evidence.with(|e| e.source_id.clone());
        self.loading.set(true);
        self.error.set(false);
        self.owner.run(|| {
            spawn(async move {
                let result = session.spine_source(&id).await;
                // The page may be gone by now: its signals go with it.
                if !self.loading.try_set(false) {
                    return;
                }
                match result {
                    Ok(source) => {
                        self.error.set(false);
                        self.source.set(Arc::new(Some(source)));
                    }
                    Err(_) => self.error.set(true),
                }
            })
        });
    }
}

/// What a finished change does: its error shows on the page it happened on,
/// if that page is still there; every page reads again when it landed, and
/// when it met a conflict. Nothing of an earlier account's change is kept.
fn settled(
    state: Capture,
    epoch: u64,
    error: Option<Signal<&'static str>>,
    result: &Result<(), Error>,
) {
    if state.spines.epoch.get() != epoch {
        return;
    }
    match result {
        Ok(()) => state.spines.version.update(|v| *v += 1),
        Err(e) => {
            if let Some(error) = error {
                error.set(change_message(e));
            }
            if matches!(e, Error::Library(UploadError::Conflict)) {
                state.spines.version.update(|v| *v += 1);
            }
        }
    }
}

/// A change met a newer state of the account's records; the pages read again
/// and the user confirms once more.
const CONFLICT: &str = "error.spines.conflict";

/// A read that follows a change must not swallow the conflict it reported.
fn read_again(error: Signal<&'static str>) {
    if error.get_untracked() != CONFLICT {
        error.set("");
    }
}

/// What the server's answer says, when it says anything of its own.
fn reason(error: &Error) -> &'static str {
    match error {
        Error::Guest => "error.spines.guest",
        Error::Library(UploadError::Unauthorized) => "error.spines.unauthorized",
        Error::Library(UploadError::Conflict) => CONFLICT,
        Error::Library(UploadError::NotFound) => "error.spines.not_found",
        Error::InvalidInput => "error.spines.invalid_input",
        _ => "",
    }
}

fn read_message(error: &Error) -> &'static str {
    let text = reason(error);
    if text.is_empty() {
        "error.spines.read_failed"
    } else {
        text
    }
}

fn change_message(error: &Error) -> &'static str {
    let text = reason(error);
    if text.is_empty() {
        "error.spines.write_failed"
    } else {
        text
    }
}

/// Lets the next commit's arrivals, moves and departures settle into place.
fn settle() {
    if reduce_motion() {
        return;
    }
    let ease = LayoutTransition::new(LayoutCurve::EaseInEaseOut, crate::ui::theme::settle());
    animate_layout(LayoutAnimation {
        create: Some(ease),
        update: Some(ease),
        delete: Some(ease),
    });
}
