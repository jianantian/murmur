use crate::account::{self, Command, Host, Outcome};
use crate::spines::Spines;
use murmur_core::spines::Evidence;
use murmur_core::{Loading, Session, Timeline};
use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition, prelude::*};
use std::sync::Arc;
use tokio::sync::mpsc;

fn capture_data_dir() -> Option<std::path::PathBuf> {
    data_dir()
}

/// Top-level workspace sections on desktop split-view.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Section {
    #[default]
    Timeline,
    Spines,
    Review,
    Afterthoughts,
}

/// A page above the selected tab. Every push has its own `serial`: the same spine
/// pushed twice is two pages, each with its own state.
#[derive(Clone, PartialEq)]
pub struct Route {
    pub serial: u64,
    pub page: Page,
}

#[derive(Clone, PartialEq)]
pub enum Page {
    Record {
        local_id: murmur_core::Uuid,
        confirm: bool,
    },
    Topics,
    Thread(String),
    Afterthoughts,
    Spine(String),
    Source(Evidence),
}

mod editor;
mod images;
mod journal;
use editor::Editor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaFilter {
    #[default]
    All,
    Images,
    Voice,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Filters {
    pub media: MediaFilter,
    pub date: Option<chrono::NaiveDate>,
}

impl Filters {
    pub fn matches(self, entry: &murmur_core::Entry) -> bool {
        let media = match self.media {
            MediaFilter::All => true,
            MediaFilter::Images => !entry.media.is_empty() || entry.input_type == "image",
            MediaFilter::Voice => entry.input_type == "voice",
        };
        media
            && self
                .date
                .is_none_or(|d| crate::ui::day(entry.created_ms).date_naive() == d)
    }
}

#[derive(Clone, Copy)]
pub struct Navigation {
    /// Persistent collapsible sidebar state on wide desktop windows (default open).
    pub sidebar_open: Signal<bool>,
    /// Active top-level workspace section on wide desktop windows.
    pub section: Signal<Section>,
    /// Currently inspected record in the desktop master-detail right pane.
    pub selected_record: Signal<Option<murmur_core::Uuid>>,
    pub user_menu_open: Signal<bool>,
    pub filters: Signal<Filters>,
    pub filters_open: Signal<bool>,
    pub located: Signal<Option<murmur_core::Uuid>>,
    pub search_open: Signal<bool>,
    pub search_query: Signal<String>,
    /// The pages above the home timeline, bottom to top.
    pub routes: Signal<Vec<Route>>,
    serial: Stored<u64>,
    pub reading_anchor: Stored<Option<murmur_core::Uuid>>,
    pub list: ElementRef,
    pub search_field: ElementRef,
    pub lightbox: Signal<Option<(Vec<String>, usize)>>,
    pub settings_open: Signal<bool>,
    /// Shared login prompt dialog message when a guest triggers a cloud-only feature.
    pub login_prompt: Signal<Option<&'static str>>,
}

impl Navigation {
    fn reset(self) {
        self.login_prompt.set(None);
        self.section.set(Section::Timeline);
        self.selected_record.set(None);
        self.user_menu_open.set(false);
        self.search_open.set(false);
        self.search_query.set(String::new());
        self.filters.set(Filters::default());
        self.filters_open.set(false);
        self.located.set(None);
        self.reading_anchor.replace(None);
        self.lightbox.set(None);
        self.routes.set(Vec::new());
    }

    fn new() -> Self {
        Self {
            sidebar_open: signal(true),
            section: signal(Section::Timeline),
            selected_record: signal(None),
            user_menu_open: signal(false),
            filters: signal(Filters::default()),
            filters_open: signal(false),
            located: signal(None),
            search_open: signal(false),
            search_query: signal(String::new()),
            routes: signal(Vec::new()),
            serial: stored(0u64),
            reading_anchor: stored(None),
            list: element_ref(),
            search_field: element_ref(),
            lightbox: signal(None),
            settings_open: signal(false),
            login_prompt: signal(None),
        }
    }
}

#[derive(Clone, Copy)]
pub struct AccountCache {
    pub thread_revision: Signal<u64>,
    pub threads_cache: Signal<Arc<Vec<murmur_core::library::Thread>>>,
    pub summaries_cache: Signal<Arc<Vec<murmur_core::library::Summary>>>,
    pub afterthoughts_cache: Signal<Arc<Vec<murmur_core::Afterthought>>>,
}

impl AccountCache {
    fn reset(self) {
        self.threads_cache.set(Arc::new(Vec::new()));
        self.summaries_cache.set(Arc::new(Vec::new()));
        self.afterthoughts_cache.set(Arc::new(Vec::new()));
    }

    fn new() -> Self {
        Self {
            thread_revision: signal(0),
            threads_cache: signal(Arc::new(Vec::new())),
            summaries_cache: signal(Arc::new(Vec::new())),
            afterthoughts_cache: signal(Arc::new(Vec::new())),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Capture {
    pub privacy: crate::privacy::Privacy,
    pub export: crate::export::Export,
    pub owner: Owner,
    pub cache: AccountCache,
    pub nav: Navigation,
    pub editor: Editor,
    pub journal: journal::Journal,
    pub toast: Signal<Option<(Option<murmur_core::Uuid>, &'static str)>>,
    commands: Stored<mpsc::UnboundedSender<Command>>,
    pub signed_in: Signal<bool>,
    pub display_name: Signal<Option<String>>,
    pub busy: Signal<bool>,
    pub waiting: Signal<bool>,
    pub notice: Signal<&'static str>,
    pub voice: crate::voice::Voice,
    pub voice_backflow: Signal<bool>,
    pub spines: Spines,

    telemetry: Stored<crate::telemetry::Telemetry>,
    pub session: Stored<Option<Session>>,
    pub snapshot: Signal<Arc<Timeline>>,
    pub ready: Signal<bool>,
}

impl Capture {
    pub fn start() -> Self {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let state = Self {
            privacy: crate::privacy::Privacy::new(),
            export: crate::export::Export::new(),
            owner: Owner::current(),
            cache: AccountCache::new(),
            nav: Navigation::new(),
            editor: Editor::new(),
            journal: journal::Journal::new(),
            toast: signal(None),
            commands: stored(commands),
            signed_in: signal(false),
            display_name: signal(None),
            busy: signal(true),
            waiting: signal(false),
            notice: signal(""),
            session: stored(None),
            voice: crate::voice::Voice::new(),
            voice_backflow: signal({
                let enabled =
                    !capture_data_dir().is_some_and(|d| d.join("voice-backflow-off").exists());
                murmur_core::set_voice_backflow_enabled(enabled);
                enabled
            }),
            spines: Spines::new(),
            telemetry: stored(crate::telemetry::Telemetry::default()),
            snapshot: signal_with(Arc::default(), SignalEquals::Never),
            ready: signal(false),
        };
        state.privacy.observe();
        state.journal.watch(state);
        state.voice.listen(state);
        state.spines.watch(state);
        // Warm secondary tabs asynchronously after sign-in so the first tab switch renders immediately.
        let prefetched = stored(None::<u64>);
        effect(move || {
            if !state.signed_in.get() || !state.ready.get() {
                return;
            }
            let generation = state.generation();
            if prefetched.get() == Some(generation) {
                return;
            }
            let Some(session) = state.session.get() else {
                return;
            };
            prefetched.replace(Some(generation));
            untracked(|| {
                let summaries_session = session.clone();
                spawn(async move {
                    let mut listing = summaries_session.summaries(None);
                    if listing.refresh().await.is_ok() && state.generation() == generation {
                        state
                            .cache
                            .summaries_cache
                            .set(Arc::new(listing.items().to_vec()));
                    }
                });
                spawn(async move {
                    if let Ok(mut rows) = session.local_afterthoughts().await {
                        if state.generation() != generation {
                            return;
                        }
                        state.cache.afterthoughts_cache.set(Arc::new(rows.clone()));
                        if session.account_id().is_some()
                            && let Ok(remote) = session.cloud_afterthoughts().await
                            && state.generation() == generation
                        {
                            let mut seen: std::collections::HashSet<_> =
                                rows.iter().map(|r| r.token).collect();
                            rows.extend(remote.into_iter().filter(|r| seen.insert(r.token)));
                            rows.sort_by_key(|r| std::cmp::Reverse(r.deleted_ms));
                            state.cache.afterthoughts_cache.set(Arc::new(rows));
                        }
                    }
                });
            });
        });
        // One automatic history request per search. Failures stay user-retryable.
        let attempted = stored(false);
        effect(move || {
            if !state.searching() {
                attempted.replace(false);
                return;
            }
            if !attempted.get()
                && state.signed_in.get()
                && !state.busy.get()
                && state.snapshot.with(|s| {
                    !s.history_complete
                        && !s.needs_login
                        && s.page_error.is_none()
                        && s.loading.is_none()
                        && !s.closed
                        && !s.storage_error
                })
            {
                attempted.replace(true);
                untracked(|| state.sync(Loading::SyncAll));
            }
        });
        // Track section transitions (covers mobile drawer, desktop sidebar, and shortcuts),
        // settings modal opens, and app backgrounding for timely telemetry flush.
        let last_section = stored(Section::Timeline);
        effect(move || {
            let next = state.nav.section.get();
            if last_section.get() != next {
                last_section.replace(next);
                let page_name = match next {
                    Section::Timeline => "notes",
                    Section::Spines => "spines",
                    Section::Review => "review",
                    Section::Afterthoughts => "afterthoughts",
                };
                state.track("page_view", serde_json::json!({ "page": page_name }));
            }
        });
        let last_settings_open = stored(false);
        effect(move || {
            let open = state.nav.settings_open.get();
            if open && !last_settings_open.get() {
                state.track("page_view", serde_json::json!({ "page": "settings" }));
            }
            last_settings_open.replace(open);
        });
        let was_active = stored(true);
        effect(move || {
            let active = nsh_core::element::lifecycle() == nsh_core::platform::Lifecycle::Active;
            if was_active.get() && !active {
                state.flush_telemetry();
            }
            was_active.replace(active);
        });
        let dir = capture_data_dir();
        let launch_started = std::time::Instant::now();
        let local_only = nsh_core::element::engine_context::<crate::LocalOnly>().is_some();
        let account =
            nsh_core::element::engine_context::<crate::TestAccount>().map(|a| a.0.clone());
        spawn(async move {
            let Some(dir) = dir else {
                state.busy.set(false);
                return state.editor.failed.set(true);
            };
            let telemetry = crate::telemetry::Telemetry::open(dir.clone(), local_only);
            state.telemetry.replace(telemetry.clone());
            if !local_only {
                let flusher = telemetry.clone();
                spawn(async move {
                    let _ = background(flusher.run_flusher()).await;
                });
            }
            let Ok(Ok(host)) = background(Host::open(dir, local_only, account)).await else {
                state.busy.set(false);
                return state.editor.failed.set(true);
            };
            if let Some(client) = telemetry.client() {
                let h = host.clone();
                let _ = background(async move {
                    h.lock().await.set_telemetry(client);
                })
                .await;
            }
            // Render locally cached SQLite entries immediately (< 10ms) while OIDC restore
            // verifies/refreshes in the background.
            let prewarm = host.clone();
            if let Ok(entries) =
                background(async move { prewarm.lock().await.cached_entries().await }).await
                && !entries.is_empty()
            {
                state.snapshot.set(Arc::new(Timeline {
                    entries: Arc::new(entries.into_iter().map(Arc::new).collect()),
                    ..Default::default()
                }));
            }
            let mut launch_recorded = false;
            state.send(Command::Restore);
            // Keep a single listener even when the account panel is dismissed.
            spawn(async move {
                loop {
                    let url = nsh_core::element::next_url_scheme_open().await;
                    if account::is_login_callback(&url) {
                        state.send(Command::Callback(url));
                    }
                }
            });
            while let Some(command) = rx.recv().await {
                let action = match &command {
                    Command::Restore => "restore",
                    Command::Login => "login",
                    Command::Callback(_) => "callback",
                    Command::Cancel => "cancel",
                    Command::Logout => "logout",
                };
                let callback = matches!(command, Command::Callback(_));
                if callback
                    && (state.signed_in.get_untracked()
                        || !state.waiting.get_untracked() && !state.ready.get_untracked())
                {
                    continue;
                }
                let logout = matches!(command, Command::Logout);
                state.busy.set(true);
                state.journal.flush().await;
                if logout {
                    state.flush_telemetry();
                    state.detach();
                }
                let auth = host.clone();
                let outcome = background(async move { auth.lock().await.run(command).await }).await;
                if matches!(outcome, Ok(Ok(Outcome::Ignored))) {
                    state.busy.set(false);
                    continue;
                }
                state.waiting.set(false);
                state.notice.set("");
                match outcome {
                    Ok(Ok(Outcome::Active(session))) => {
                        let signed_in = session.account_id().is_some();
                        state.bind(session).await;
                        state.nav.settings_open.set(false);
                        if action != "restore" || signed_in {
                            state.track(
                                "auth_event",
                                serde_json::json!({ "action": action, "ok": true }),
                            );
                        }
                        if !launch_recorded {
                            launch_recorded = true;
                            let note_count = state.snapshot.with_untracked(|s| s.entries.len());
                            state.track(
                                "app_launch",
                                serde_json::json!({
                                    "cold_start_ms": launch_started.elapsed().as_millis() as u64,
                                    "logged_in": signed_in,
                                    "note_count": note_count,
                                }),
                            );
                        }
                    }
                    Ok(Ok(Outcome::SignedOut(guest, remote_failed))) => {
                        state.bind(guest).await;
                        state.nav.settings_open.set(remote_failed);
                        if remote_failed {
                            state.notice.set("error.logout_remote_incomplete");
                        }
                        let mut props = serde_json::json!({
                            "action": "logout",
                            "ok": !remote_failed,
                        });
                        if remote_failed {
                            props["reason"] = serde_json::json!("remote_revoke_failed");
                        }
                        state.track("auth_event", props);
                    }
                    Ok(Ok(Outcome::Browser { url })) => {
                        if nsh_core::element::open_url(url.to_string()).await {
                            state.waiting.set(true);
                            state.nav.settings_open.set(true);
                        } else {
                            let auth = host.clone();
                            let _ =
                                background(
                                    async move { auth.lock().await.run(Command::Cancel).await },
                                )
                                .await;
                            state.notice.set("error.browser_open_failed");
                            state.nav.settings_open.set(true);
                            state.track(
                                "auth_event",
                                serde_json::json!({
                                    "action": action,
                                    "ok": false,
                                    "reason": "browser_open_failed",
                                }),
                            );
                        }
                    }
                    Ok(Ok(Outcome::Cancelled)) => {
                        if !state.ready.get_untracked() {
                            state.send(Command::Restore);
                        }
                    }
                    Ok(Ok(Outcome::Ignored)) => {}
                    Err(_) | Ok(Err(_)) => {
                        let (message, reason) = match outcome {
                            Ok(Err(e)) => {
                                let r = account::error_reason(&e);
                                (account::message(e), r)
                            }
                            _ => (
                                "error.account_service_unavailable",
                                "background_join_failed",
                            ),
                        };
                        state.notice.set(message);
                        state.nav.settings_open.set(true);
                        state.track(
                            "auth_event",
                            serde_json::json!({
                                "action": action,
                                "ok": false,
                                "reason": reason,
                            }),
                        );
                        if !launch_recorded {
                            launch_recorded = true;
                            let note_count = state.snapshot.with_untracked(|s| s.entries.len());
                            state.track(
                                "app_launch",
                                serde_json::json!({
                                    "cold_start_ms": launch_started.elapsed().as_millis() as u64,
                                    "logged_in": false,
                                    "note_count": note_count,
                                }),
                            );
                        }
                    }
                }
                state.busy.set(false);
            }
        });
        state
    }

    pub fn track(self, event: &str, props: serde_json::Value) {
        self.telemetry.with(|t| t.record(event, props));
    }

    pub(crate) fn track_image_load(self, props: serde_json::Value) {
        if let Some(client) = self.telemetry.with(|t| t.client()) {
            // Image callbacks run on the UI thread. Keep SQLite off the frame path.
            drop(blocking(move || client.record("image_load_end", props)));
        }
    }

    pub fn set_voice_backflow(self, enabled: bool) {
        self.voice_backflow.set(enabled);
        murmur_core::set_voice_backflow_enabled(enabled);
        if let Some(dir) = capture_data_dir() {
            let marker = dir.join("voice-backflow-off");
            if enabled {
                let _ = std::fs::remove_file(marker);
            } else {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(marker, b"1");
            }
        }
        self.track(
            "privacy_backflow_toggle",
            serde_json::json!({ "enabled": enabled }),
        );
    }

    pub fn flush_telemetry(self) {
        self.telemetry.with(|t| t.notify_flush());
    }

    fn send(self, command: Command) {
        self.commands.with(|tx| {
            let _ = tx.send(command);
        });
    }

    pub fn command(self, command: Command) {
        if self.busy.get_untracked()
            || self.editor.saving.get_untracked()
            || matches!(command, Command::Logout) && self.editor.has_draft()
        {
            return;
        }
        self.busy.set(true);
        self.send(command);
    }

    pub fn notify(self, token: Option<murmur_core::Uuid>, message: &'static str) {
        let item = Some((token, message));
        self.toast.set(item);
        self.owner.run(|| {
            spawn(async move {
                let _ = background(tokio::time::sleep(std::time::Duration::from_secs(6))).await;
                if self.toast.get_untracked() == item {
                    self.toast.set(None);
                }
            })
        });
    }

    pub fn toggle_user_menu(self) {
        dismiss_keyboard();
        self.nav.search_open.set(false);
        self.editor.compose_open.set(false);
        self.nav.user_menu_open.update(|v| *v = !*v);
    }

    pub fn toggle_sidebar(self) {
        self.nav.user_menu_open.set(false);
        if !reduce_motion() {
            let ease = LayoutTransition::new(LayoutCurve::EaseInEaseOut, 220.0);
            animate_layout(LayoutAnimation {
                create: Some(ease),
                update: Some(ease),
                delete: Some(ease),
            });
        }
        if crate::ui::desktop::constrained_inspector(self) {
            self.nav.selected_record.set(None);
            self.nav.sidebar_open.set(true);
        } else {
            self.nav.sidebar_open.update(|v| *v = !*v);
        }
    }

    /// Switches the primary desktop workspace section in place and clears stacked detail pages.
    /// Cloud-only sections prompt sign-in via the single shared login dialog when not signed in.
    pub fn select_section(self, next: Section) {
        dismiss_keyboard();
        self.nav.user_menu_open.set(false);
        if matches!(next, Section::Spines | Section::Review) && !self.signed_in.get_untracked() {
            self.nav.login_prompt.set(Some(match next {
                Section::Spines => "login.prompt.spines",
                Section::Review => "login.prompt.review",
                Section::Timeline | Section::Afterthoughts => "",
            }));
            return;
        }
        self.nav.selected_record.set(None);
        if next != Section::Timeline {
            self.nav.search_open.set(false);
            self.editor.compose_open.set(false);
        }
        self.nav.section.set(next);
        self.nav.routes.set(Vec::new());
    }

    pub fn open_composer(self) {
        self.nav.user_menu_open.set(false);
        self.editor.compose_open.set(true);
        self.editor.field.focus();
    }

    pub fn close_composer(self) {
        dismiss_keyboard();
        self.editor.compose_open.set(false);
    }

    pub fn open_search(self) {
        self.nav.user_menu_open.set(false);
        self.editor.compose_open.set(false);
        self.nav.search_open.set(true);
    }

    pub fn clear_search_query(self) {
        let q = self.nav.search_query.get_untracked();
        let trimmed = q.trim().to_lowercase();
        if !trimmed.is_empty() {
            let filters = self.nav.filters.get_untracked();
            let result_count = self.snapshot.with_untracked(|s| {
                s.entries
                    .iter()
                    .filter(|e| filters.matches(e) && crate::library::matches_search(e, &trimmed))
                    .count()
            });
            self.track(
                "search_performed",
                serde_json::json!({
                    "result_count": result_count,
                    "query_len": trimmed.chars().count(),
                }),
            );
        }
        self.nav.search_query.set(String::new());
    }

    pub fn searching(self) -> bool {
        self.nav.search_query.with(|q| !q.trim().is_empty())
            || self.nav.filters.get() != Filters::default()
    }

    pub fn locate(self, id: murmur_core::Uuid) {
        self.close_search();
        self.select_section(Section::Timeline);
        self.nav.located.set(Some(id));
        self.owner.run(|| {
            spawn(async move {
                let _ = nsh_core::element::next_frame().await;
                if self.nav.located.get_untracked() != Some(id) || self.searching() {
                    return;
                }
                let index = self
                    .snapshot
                    .with_untracked(|s| s.entries.iter().position(|e| e.local_id == id));
                if let Some(index) = index {
                    self.nav.list.scroll_to_index(
                        index as u32,
                        nsh_core::geometry::Percentage(0.36),
                        px(0.0),
                        false,
                    );
                } else {
                    self.notify(None, "toast.record_not_in_timeline");
                }
                let _ = background(tokio::time::sleep(std::time::Duration::from_secs(3))).await;
                if self.nav.located.get_untracked() == Some(id) {
                    self.nav.located.set(None);
                }
            });
        });
    }

    pub fn close_search(self) {
        self.nav.filters.set(Filters::default());
        self.clear_search_query();
        dismiss_keyboard();
        self.nav.search_open.set(false);
    }

    /// Pushes a page on the home stack. The same page twice in a row is one page.
    pub fn open(self, page: Page) {
        if !self.ready.get_untracked()
            || self
                .nav
                .routes
                .with_untracked(|r| r.last().is_some_and(|t| t.page == page))
        {
            return;
        }
        dismiss_keyboard();
        self.nav.user_menu_open.set(false);
        self.editor.compose_open.set(false);
        self.nav.settings_open.set(false);
        let page_name = match &page {
            Page::Record { .. } => "record",
            Page::Topics => "topics",
            Page::Thread(_) => "topic_detail",
            Page::Afterthoughts => "afterthoughts",
            Page::Spine(_) => "spine_detail",
            Page::Source(_) => "source_detail",
        };
        self.track("page_view", serde_json::json!({ "page": page_name }));
        let serial = self.nav.serial.get() + 1;
        self.nav.serial.replace(serial);
        self.nav.routes.update(|r| r.push(Route { serial, page }));
    }

    /// Drops the page `serial` and every page above it.
    pub fn leave(self, serial: u64) {
        self.nav.routes.update(|r| {
            if let Some(at) = r.iter().position(|t| t.serial == serial) {
                r.truncate(at);
            }
        });
    }

    fn detach(self) {
        self.voice.close();
        // Nothing of the old account stays on screen or in memory.
        self.export.message.set(String::new());
        self.nav.reset();
        self.editor.reset();
        self.journal.reset();
        self.toast.set(None);
        self.spines.reset();
        self.cache.reset();
        self.session.with(|slot| *slot = None);
        self.ready.set(false);
        self.display_name.set(None);
        self.signed_in.set(false);
        self.snapshot.set(Arc::default());
    }

    pub fn generation(self) -> u64 {
        self.snapshot.with_untracked(|s| s.generation)
    }

    async fn bind(self, session: Session) {
        self.journal.load(self, &session).await;
        let mut changes = session.watch_timeline();
        let initial = changes.snapshot();
        let generation = initial.generation;
        self.display_name
            .set(session.display_name().map(str::to_owned));
        self.signed_in.set(session.account_id().is_some());
        self.session.with(|slot| *slot = Some(session));
        self.spines.reset();
        self.cache.reset();
        self.editor.invalidate();
        self.snapshot.set(initial);
        self.ready.set(true);
        self.editor.failed.set(false);
        spawn(async move {
            while let Some(next) = changes.changed().await {
                if self.snapshot.with_untracked(|s| s.generation) != generation {
                    break;
                }
                if next.closed {
                    self.detach();
                    break;
                }
                self.snapshot.set(next);
            }
        });
    }

    pub fn partial_history(self) -> bool {
        self.signed_in.get()
            && self.snapshot.with(|s| {
                !s.history_complete
                    || s.loading.is_some()
                    || s.page_error.is_some()
                    || s.needs_login
            })
    }

    pub fn sync(self, how: Loading) {
        if !self.signed_in.get_untracked()
            || self.busy.get_untracked()
            || self
                .snapshot
                .with_untracked(|s| s.needs_login || s.loading.is_some())
        {
            return;
        }
        let Some(session) = self.session.get() else {
            return;
        };
        // The initiating button can disappear as soon as loading starts.
        // Keep the request alive for the window, across navigation and filtering.
        self.owner.run(|| {
            spawn(async move {
                let started = std::time::Instant::now();
                let how_name = match how {
                    Loading::Refresh => "refresh",
                    Loading::More => "more",
                    Loading::SyncAll => "sync_all",
                };
                // The worker publishes errors and page state via the generation-bound subscription.
                let res = match how {
                    Loading::Refresh => session.refresh().await,
                    Loading::More => session.load_more().await,
                    Loading::SyncAll => session.sync_all().await,
                };
                self.track(
                    "sync_flush_end",
                    serde_json::json!({
                        "ok": res.is_ok(),
                        "how": how_name,
                        "latency_ms": started.elapsed().as_millis() as u64,
                    }),
                );
            });
        });
    }

    pub fn remove_draft_image(self, local_path: &str) {
        if self.editor.saving.get_untracked()
            || !self
                .editor
                .draft_images
                .with_untracked(|images| images.iter().any(|img| img.local_path == local_path))
        {
            return;
        }
        self.editor.draft_images.update(|list| {
            list.retain(|img| img.local_path != local_path);
        });
        if !local_path.is_empty() {
            let _ = std::fs::remove_file(local_path);
        }
    }

    pub fn disabled(self) -> bool {
        self.voice.phase.get() != crate::voice::Phase::Text
            || !self.ready.get()
            || self.busy.get()
            || self.waiting.get()
            || self.editor.saving.get()
            || self.editor.picking_images.get()
            || self.editor.composing.get()
            || (self.editor.draft.with(|s| s.trim().is_empty())
                && self.editor.draft_images.with(|v| v.is_empty()))
    }

    pub fn submit(self) {
        // The shortcut of the composer must not reach the timeline under a page.
        if self.disabled()
            || !self.nav.routes.with_untracked(|r| r.is_empty())
            || self.nav.settings_open.get_untracked()
        {
            return;
        }
        let Some(session) = self.session.get() else {
            return;
        };
        let original = self.editor.draft.get_untracked();
        let voice_sessions = self.editor.draft_voice_sessions.get_untracked();
        let images = self.editor.draft_images.get_untracked();
        let voice_clip_count = voice_sessions.len();
        let image_count = images.len();
        let char_len = original.trim().chars().count();
        let was_voice_edited = voice_clip_count > 0
            && self
                .editor
                .draft_voice_hash
                .get()
                .is_some_and(|h| h != Self::hash_text(&original));
        let input_mode = match (voice_clip_count > 0, image_count > 0, char_len > 0) {
            (true, true, _) => "mixed",
            (true, false, _) => "voice",
            (false, true, true) => "mixed",
            (false, true, false) => "image",
            (false, false, _) => "text",
        };
        let generation = self.generation();
        let version = self.editor.version(generation);
        let filters_at_save = self.nav.filters.get_untracked();
        let search_at_save = self.nav.search_query.get_untracked();
        self.editor.saving.set(true);
        self.editor.failed.set(false);
        spawn(async move {
            self.journal.flush().await;
            let result = session
                .capture(murmur_core::CaptureDraft {
                    text: original,
                    voice_session_ids: voice_sessions,
                    images: images.clone(),
                })
                .await;
            let close =
                self.editor
                    .finish_save(version, self.generation(), result.is_ok(), &images);
            if result.is_ok() && generation == self.generation() {
                self.track(
                    "note_submitted",
                    serde_json::json!({
                        "input_mode": input_mode,
                        "image_count": image_count,
                        "char_len": char_len,
                        "voice_clip_count": voice_clip_count,
                        "was_voice_edited": was_voice_edited,
                    }),
                );
            }
            if close {
                // Reveal the new note without discarding a search begun during the save.
                if !search_at_save.is_empty()
                    && self.nav.search_query.get_untracked() == search_at_save
                {
                    self.clear_search_query();
                }
                if self.nav.filters.get_untracked() == filters_at_save {
                    self.nav.filters.set(Filters::default());
                }
                if self.editor.continuous.get_untracked() {
                    if self.editor.compose_open.get_untracked()
                        || crate::ui::theme::is_desktop_wide()
                    {
                        self.editor.field.focus();
                    }
                } else {
                    dismiss_keyboard();
                }
                self.nav.reading_anchor.replace(None);
                if self.nav.section.get_untracked() == Section::Timeline {
                    self.nav.list.scroll_to_offset(px(0.0), !reduce_motion());
                } else {
                    self.notify(None, "toast.saved_to_murmur");
                }
            }
        });
    }

    pub fn hash_text(text: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.trim().hash(&mut h);
        h.finish()
    }
}
