//! Local, privacy-preserving metrics for Orchest root runs, model call stages,
//! spine validation, and persistence.
//!
//! Design invariants:
//! - Default off for export: constructing `Metrics` never writes files, opens
//!   network connections, or emits periodic logs unless the host explicitly opts
//!   in via `ORCHEST_METRICS_ENABLED=true`.
//! - Strictly isolated from voice data backflow (`X-Murmur-Backflow` / `asr_log`).
//! - Never records audio, transcripts, notes, images, prompts, model outputs,
//!   source snippets, account/resource identifiers, raw error strings, or secrets.
//! - Keeps SDK root runs, per-API model call stages, and spine task outcomes in
//!   separate sections — never sums tasks and stages together.

use chrono::{DateTime, SecondsFormat, Utc};
use orchest::{
    events::{RunDiagnostic, RuntimeEvent},
    model::{ModelFailureStage, StopReason},
    run::{RunOutcome, RunOutcomeError},
};
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use uuid::Uuid;

pub(crate) const ORCHEST_SDK_VERSION: [u32; 3] = [0, 11, 0];
const MAX_TTL_SECS: u64 = 7 * 24 * 3600;
const MIN_PERIOD_SECS: u64 = 5;
const MAX_PERIOD_SECS: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallSite {
    AnalyzeWithImages,
    Structured,
}

impl CallSite {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AnalyzeWithImages => "analyze_with_images",
            Self::Structured => "structured",
        }
    }

    pub(crate) fn agent_entrypoint(self) -> &'static str {
        match self {
            Self::AnalyzeWithImages => "murmur-library",
            Self::Structured => "murmur-organizer",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreStartFailure {
    InputTooLarge,
    ConfigMissing,
    ConfigInvalid,
}

impl PreStartFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::InputTooLarge => "input_too_large",
            Self::ConfigMissing => "config_missing",
            Self::ConfigInvalid => "config_invalid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelTerminal {
    Ok,
    Timeout,
    Cancelled,
    Truncated,
    Failed,
    Unknown,
}

impl ModelTerminal {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Truncated => "truncated",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JsonParseOutcome {
    Ok,
    InvalidJson,
    Unassessed,
}

impl JsonParseOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::InvalidJson => "invalid_json",
            Self::Unassessed => "unassessed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StructureOutcome {
    Ok,
    InvalidStructure,
    Unassessed,
}

impl StructureOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::InvalidStructure => "invalid_structure",
            Self::Unassessed => "unassessed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpineTaskKind {
    Review,
    Adjust,
}

impl SpineTaskKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Adjust => "adjust",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpineSkipReason {
    EmptySources,
    UnchangedFingerprint,
}

impl SpineSkipReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::EmptySources => "empty_sources",
            Self::UnchangedFingerprint => "unchanged_fingerprint",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValidationOutcome {
    FullPass,
    PartialAccept,
    SourceRejected,
    PreStartFailed,
    ModelFailed,
}

impl ValidationOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::FullPass => "full_pass",
            Self::PartialAccept => "partial_accept",
            Self::SourceRejected => "source_rejected",
            Self::PreStartFailed => "pre_start_failed",
            Self::ModelFailed => "model_failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PersistenceOutcome {
    Saved,
    Conflict,
    SaveFailed,
}

impl PersistenceOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Conflict => "conflict",
            Self::SaveFailed => "save_failed",
        }
    }
}

/// Fixed, closed-set diagnostic label projected from `orchest::events::RunDiagnostic`.
/// Never parses or retains raw provider error strings.
pub(crate) fn classify_diagnostic(diagnostic: Option<&RunDiagnostic>) -> &'static str {
    match diagnostic {
        Some(RunDiagnostic::Model(failure)) => match failure.stage {
            ModelFailureStage::Transport => "model_transport",
            ModelFailureStage::Timeout => "model_timeout",
            ModelFailureStage::Http => "model_http",
            ModelFailureStage::Stream => "model_stream",
            _ => "model_unknown",
        },
        Some(RunDiagnostic::ToolBatch(_)) => "tool_batch",
        _ => "unknown",
    }
}

pub(crate) fn diagnostic_is_timeout(diagnostic: Option<&RunDiagnostic>) -> bool {
    matches!(
        diagnostic,
        Some(RunDiagnostic::Model(failure)) if failure.stage == ModelFailureStage::Timeout
    )
}

#[derive(Default, Clone)]
struct SdkEntrypointCounts {
    started: u64,
    active: u64,
    outcomes: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
    diagnostics: BTreeMap<&'static str, u64>,
    model_retries: u64,
    tool_dispatches: u64,
    compactions: u64,
    runs_with_gap: u64,
}

#[derive(Default, Clone)]
struct CallSiteCounts {
    pre_start: BTreeMap<&'static str, u64>,
    terminal: BTreeMap<&'static str, u64>,
    json_parse: BTreeMap<&'static str, u64>,
    structure_check: BTreeMap<&'static str, u64>,
}

#[derive(Default, Clone)]
struct SpineTaskCounts {
    requests: u64,
    in_flight: u64,
    precondition_failed: u64,
    interrupted_unknown: u64,
    skipped: BTreeMap<&'static str, u64>,
    validation: BTreeMap<&'static str, u64>,
    persistence: BTreeMap<&'static str, u64>,
    delivered_full: u64,
    delivered_partial: u64,
    delivered_unsaved: u64,
}

#[derive(Clone)]
struct Counters {
    window_started_at: DateTime<Utc>,
    sdk_runs: BTreeMap<&'static str, SdkEntrypointCounts>,
    model_calls: BTreeMap<&'static str, CallSiteCounts>,
    spine_tasks: BTreeMap<&'static str, SpineTaskCounts>,
    write_errors: u64,
    missed_windows: u64,
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            window_started_at: Utc::now(),
            sdk_runs: BTreeMap::new(),
            model_calls: BTreeMap::new(),
            spine_tasks: BTreeMap::new(),
            write_errors: 0,
            missed_windows: 0,
        }
    }
}

#[derive(Clone)]
pub(crate) struct MetricsConfig {
    pub(crate) environment: String,
    pub(crate) samples: &'static str,
    pub(crate) publish_enabled: bool,
    pub(crate) output_dir: Option<PathBuf>,
    pub(crate) emit_log: bool,
    pub(crate) period: Duration,
    pub(crate) expires_at: Option<DateTime<Utc>>,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            environment: "local".into(),
            samples: "synthetic",
            publish_enabled: false,
            output_dir: None,
            emit_log: false,
            period: Duration::from_secs(300),
            expires_at: None,
        }
    }
}

fn sanitize_env_label(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if !trimmed.is_empty()
        && trimmed.len() <= 24
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        trimmed
    } else {
        "local".into()
    }
}

impl MetricsConfig {
    pub(crate) fn from_env_with(env: impl Fn(&str, &str) -> String) -> Self {
        let publish_enabled = matches!(
            env("ORCHEST_METRICS_ENABLED", "false")
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        );
        let environment = sanitize_env_label(&env("ORCHEST_METRICS_ENV", "local"));
        let samples = match env("ORCHEST_METRICS_SAMPLES", "synthetic")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "usage" => "usage",
            _ => "synthetic",
        };
        let output_dir = {
            let raw = env("ORCHEST_METRICS_DIR", "");
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        };
        let emit_log = matches!(
            env("ORCHEST_METRICS_LOG", "false")
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        );
        let period_secs = env("ORCHEST_METRICS_PERIOD_SECS", "300")
            .trim()
            .parse::<u64>()
            .unwrap_or(300)
            .clamp(MIN_PERIOD_SECS, MAX_PERIOD_SECS);
        let ttl_secs = env("ORCHEST_METRICS_TTL_SECS", "86400")
            .trim()
            .parse::<u64>()
            .unwrap_or(86_400)
            .clamp(60, MAX_TTL_SECS);
        let expires_at =
            publish_enabled.then(|| Utc::now() + chrono::Duration::seconds(ttl_secs as i64));
        Self {
            environment,
            samples,
            publish_enabled,
            output_dir,
            emit_log,
            period: Duration::from_secs(period_secs),
            expires_at,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Metrics {
    sdk: [u32; 3],
    config: MetricsConfig,
    counters: Arc<Mutex<Counters>>,
}

impl Metrics {
    pub(crate) fn new(config: MetricsConfig) -> Self {
        Self {
            sdk: ORCHEST_SDK_VERSION,
            config,
            counters: Arc::new(Mutex::new(Counters::default())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Counters> {
        self.counters.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn record_pre_start(&self, site: CallSite, reason: PreStartFailure) {
        let mut c = self.lock();
        *c.model_calls
            .entry(site.as_str())
            .or_default()
            .pre_start
            .entry(reason.as_str())
            .or_default() += 1;
    }

    /// Call once per actual `AgentRun::start`. Never call for skipped tasks,
    /// pre-start failures, or SDK internal retries.
    pub(crate) fn begin_sdk_run(&self, site: CallSite, enabled: bool) -> SdkRunObservation {
        let entrypoint = site.agent_entrypoint();
        if enabled {
            let mut c = self.lock();
            let entry = c.sdk_runs.entry(entrypoint).or_default();
            entry.started += 1;
            entry.active += 1;
        }
        SdkRunObservation {
            owner: self.clone(),
            site,
            entrypoint,
            enabled,
            root: "unknown",
            decision: "unassessed",
            diagnostic: None,
            terminal: ModelTerminal::Cancelled,
            json_parse: JsonParseOutcome::Unassessed,
            structure_check: StructureOutcome::Unassessed,
            retries: 0,
            tool_dispatches: 0,
            compactions: 0,
            gap: false,
            finished: false,
        }
    }

    pub(crate) fn begin_spine_task(&self, kind: SpineTaskKind, enabled: bool) -> SpineTaskGuard {
        if enabled {
            let mut c = self.lock();
            let entry = c.spine_tasks.entry(kind.as_str()).or_default();
            entry.requests += 1;
            entry.in_flight += 1;
        }
        SpineTaskGuard {
            owner: self.clone(),
            kind,
            enabled,
            finished: false,
        }
    }

    pub(crate) fn record_spine_validation(&self, kind: SpineTaskKind, outcome: ValidationOutcome) {
        let mut c = self.lock();
        *c.spine_tasks
            .entry(kind.as_str())
            .or_default()
            .validation
            .entry(outcome.as_str())
            .or_default() += 1;
    }

    #[allow(dead_code)]
    pub(crate) fn snapshot(&self) -> V {
        self.snapshot_with_status("ok", Utc::now())
    }

    fn snapshot_with_status(&self, status: &'static str, now: DateTime<Utc>) -> V {
        let c = self.lock().clone();
        if status == "disabled" {
            return json!({
                "schema": 1,
                "status": "disabled",
                "sdk": self.sdk,
                "environment": self.config.environment,
                "samples": self.config.samples,
                "snapshot_at": now.to_rfc3339_opts(SecondsFormat::Secs, true),
            });
        }
        let sdk_runs: BTreeMap<&'static str, V> = c
            .sdk_runs
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    json!({
                        "started": v.started,
                        "active": v.active,
                        "outcomes": v.outcomes,
                        "diagnostics": v.diagnostics,
                        "events": {
                            "model_retries": v.model_retries,
                            "tool_dispatches": v.tool_dispatches,
                            "compactions": v.compactions,
                            "runs_with_gap": v.runs_with_gap,
                        },
                    }),
                )
            })
            .collect();
        let model_calls: BTreeMap<&'static str, V> = c
            .model_calls
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    json!({
                        "pre_start": v.pre_start,
                        "terminal": v.terminal,
                        "json_parse": v.json_parse,
                        "structure_check": v.structure_check,
                    }),
                )
            })
            .collect();
        let spine_tasks: BTreeMap<&'static str, V> = c
            .spine_tasks
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    json!({
                        "requests": v.requests,
                        "in_flight": v.in_flight,
                        "precondition_failed": v.precondition_failed,
                        "interrupted_unknown": v.interrupted_unknown,
                        "skipped": v.skipped,
                        "validation": v.validation,
                        "persistence": v.persistence,
                        "delivered": {
                            "full": v.delivered_full,
                            "partial": v.delivered_partial,
                            "unsaved": v.delivered_unsaved,
                        },
                    }),
                )
            })
            .collect();
        json!({
            "schema": 1,
            "status": status,
            "sdk": self.sdk,
            "environment": self.config.environment,
            "samples": self.config.samples,
            "window": {
                "started_at": c.window_started_at.to_rfc3339_opts(SecondsFormat::Secs, true),
                "snapshot_at": now.to_rfc3339_opts(SecondsFormat::Secs, true),
                "period_secs": self.config.period.as_secs(),
                "expires_at": self.config.expires_at.map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true)),
                "missed_windows": c.missed_windows,
            },
            "write_errors": c.write_errors,
            "sdk_runs": sdk_runs,
            "model_calls": model_calls,
            "spine_tasks": spine_tasks,
        })
    }

    /// Starts the optional periodic local publisher only when explicitly opted in.
    /// Never fails server startup if disabled; collection errors never impact business flows.
    pub(crate) fn start_publisher(&self) -> Option<Publisher> {
        if !self.config.publish_enabled {
            return None;
        }
        match self.publish_with_options(
            self.config.output_dir.clone(),
            self.config.emit_log,
            self.config.period,
            self.config.expires_at,
        ) {
            Ok(p) => Some(p),
            Err(err) => {
                self.lock().write_errors += 1;
                tracing::warn!(
                    target: "murmur_server::orchest_metrics",
                    error_kind = ?err.kind(),
                    "orchest_metrics_publisher_unavailable"
                );
                None
            }
        }
    }

    pub(crate) fn publish_with_options(
        &self,
        output_dir: Option<PathBuf>,
        emit_log: bool,
        period: Duration,
        expires_at: Option<DateTime<Utc>>,
    ) -> io::Result<Publisher> {
        if period.is_zero() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let snapshot_path = match output_dir {
            Some(dir) => {
                let abs = std::path::absolute(dir)?;
                Some(abs.join("snapshot.json"))
            }
            None => None,
        };
        let (stop, rx) = mpsc::channel::<()>();
        let metrics = self.clone();
        let worker = thread::Builder::new()
            .name("orchest-metrics".into())
            .spawn(move || {
                let mut last_tick = std::time::Instant::now();
                loop {
                    let exiting = !matches!(
                        rx.recv_timeout(period),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    );
                    let now = Utc::now();
                    let elapsed = last_tick.elapsed();
                    if !exiting && elapsed >= period.saturating_mul(2) {
                        let missed = (elapsed.as_secs_f64() / period.as_secs_f64()).floor() as u64;
                        metrics.lock().missed_windows += missed.saturating_sub(1);
                    }
                    last_tick = std::time::Instant::now();

                    let expired = expires_at.is_some_and(|exp| now >= exp);
                    let payload = if expired {
                        metrics.snapshot_with_status("disabled", now)
                    } else {
                        metrics.snapshot_with_status("ok", now)
                    };

                    let mut write_res = Ok(());
                    if let Some(ref path) = snapshot_path {
                        write_res = write_atomic_private(path, &payload);
                        if write_res.is_err() {
                            metrics.lock().write_errors += 1;
                        }
                    }
                    if emit_log {
                        tracing::info!(
                            target: "murmur_server::orchest_metrics",
                            summary = %payload,
                            "orchest_metrics_snapshot"
                        );
                    }
                    if exiting || expired {
                        return write_res;
                    }
                }
            })?;
        Ok(Publisher { stop, worker })
    }
}

pub(crate) struct Publisher {
    stop: mpsc::Sender<()>,
    worker: thread::JoinHandle<io::Result<()>>,
}

impl Publisher {
    pub(crate) fn close(self) -> io::Result<()> {
        drop(self.stop);
        self.worker
            .join()
            .map_err(|_| io::Error::other("orchest metrics publisher stopped"))?
    }
}

/// Evaluates an on-disk snapshot file; missing, unreadable, or stale snapshots
/// are never reported as zero failures — they surface as `"missing"` / `"stale"` / `"unknown"`.
#[cfg(test)]
pub(crate) fn inspect_snapshot_file(
    path: &Path,
    max_age: Duration,
    now: DateTime<Utc>,
) -> &'static str {
    let Ok(bytes) = fs::read(path) else {
        return "missing";
    };
    let Ok(val) = serde_json::from_slice::<V>(&bytes) else {
        return "unknown";
    };
    if val["status"].as_str() == Some("disabled") {
        return "disabled";
    }
    let Some(ts) = val["window"]["snapshot_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
    else {
        return "unknown";
    };
    if now.signed_duration_since(ts).num_seconds() > max_age.as_secs() as i64 {
        return "stale";
    }
    "ok"
}

fn write_atomic_private(path: &Path, payload: &V) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = parent.join(format!(".snapshot-{}.tmp", Uuid::new_v4()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> io::Result<()> {
        let mut file = opts.open(&tmp_path)?;
        serde_json::to_writer(&mut file, payload)?;
        file.sync_all()?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Guard for one Orchest root run. Dropping without calling a finish method
/// records the run as `root = "unknown"`, `decision = "unassessed"`, and
/// `terminal = "cancelled"`, preserving the denominator on future drop/cancel.
#[must_use]
pub(crate) struct SdkRunObservation {
    owner: Metrics,
    site: CallSite,
    entrypoint: &'static str,
    enabled: bool,
    root: &'static str,
    decision: &'static str,
    diagnostic: Option<&'static str>,
    terminal: ModelTerminal,
    json_parse: JsonParseOutcome,
    structure_check: StructureOutcome,
    retries: u64,
    tool_dispatches: u64,
    compactions: u64,
    gap: bool,
    finished: bool,
}

impl SdkRunObservation {
    /// Observes the root event stream without copying payloads or descending into child runs.
    pub(crate) fn observe(&mut self, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::ModelRetry { .. } => self.retries += 1,
            RuntimeEvent::ToolDispatched { .. } => self.tool_dispatches += 1,
            RuntimeEvent::ContextCompacted { .. } => self.compactions += 1,
            RuntimeEvent::EventsDropped { .. } => self.gap = true,
            _ => {}
        }
    }

    pub(crate) fn record_timeout(mut self) {
        self.root = "unknown";
        self.decision = "unassessed";
        self.terminal = ModelTerminal::Timeout;
        self.json_parse = JsonParseOutcome::Unassessed;
        self.structure_check = StructureOutcome::Unassessed;
        self.finished = true;
    }

    pub(crate) fn record_outcome_error(mut self, _err: RunOutcomeError) {
        self.root = "unknown";
        self.decision = "unassessed";
        self.terminal = ModelTerminal::Unknown;
        self.json_parse = JsonParseOutcome::Unassessed;
        self.structure_check = StructureOutcome::Unassessed;
        self.finished = true;
    }

    pub(crate) fn record_non_success_outcome(mut self, outcome: &RunOutcome) {
        match outcome {
            RunOutcome::Completed {
                stop_reason: StopReason::MaxTokens,
                ..
            } => {
                self.root = "truncated";
                self.decision = "rejected";
                self.terminal = ModelTerminal::Truncated;
            }
            RunOutcome::Completed {
                stop_reason: StopReason::EndTurn,
                ..
            } => {
                self.root = "end_turn";
                self.decision = "rejected";
                self.terminal = ModelTerminal::Ok;
                self.structure_check = StructureOutcome::InvalidStructure;
            }
            RunOutcome::Completed { .. } => {
                self.root = "other_stop";
                self.decision = "rejected";
                self.terminal = ModelTerminal::Failed;
            }
            RunOutcome::Failed { diagnostic, .. } => {
                self.root = "failed";
                self.decision = "unassessed";
                let diag = diagnostic.as_deref();
                self.diagnostic = Some(classify_diagnostic(diag));
                self.terminal = if diagnostic_is_timeout(diag) {
                    ModelTerminal::Timeout
                } else {
                    ModelTerminal::Failed
                };
            }
            RunOutcome::Aborted { cancel_reason, .. } => {
                self.root = if cancel_reason.is_some() {
                    "cancelled"
                } else {
                    "aborted"
                };
                self.decision = "unassessed";
                self.terminal = ModelTerminal::Cancelled;
            }
            RunOutcome::WaitingForApproval { .. } => {
                self.root = "waiting";
                self.decision = "unassessed";
                self.terminal = ModelTerminal::Failed;
            }
            _ => {
                self.root = "unknown";
                self.decision = "unassessed";
                self.terminal = ModelTerminal::Unknown;
            }
        }
        self.finished = true;
    }

    pub(crate) fn finish_end_turn(
        mut self,
        json_parse: JsonParseOutcome,
        structure_check: StructureOutcome,
        accepted: bool,
    ) {
        self.root = "end_turn";
        self.decision = if accepted { "accepted" } else { "rejected" };
        self.terminal = ModelTerminal::Ok;
        self.json_parse = json_parse;
        self.structure_check = structure_check;
        self.finished = true;
    }
}

impl Drop for SdkRunObservation {
    fn drop(&mut self) {
        if !self.enabled {
            return;
        }
        let mut c = self.owner.lock();
        let sdk = c.sdk_runs.entry(self.entrypoint).or_default();
        sdk.active = sdk.active.saturating_sub(1);
        *sdk.outcomes
            .entry(self.root)
            .or_default()
            .entry(self.decision)
            .or_default() += 1;
        if let Some(diag) = self.diagnostic {
            *sdk.diagnostics.entry(diag).or_default() += 1;
        }
        sdk.model_retries += self.retries;
        sdk.tool_dispatches += self.tool_dispatches;
        sdk.compactions += self.compactions;
        sdk.runs_with_gap += u64::from(self.gap);

        let call = c.model_calls.entry(self.site.as_str()).or_default();
        *call.terminal.entry(self.terminal.as_str()).or_default() += 1;
        *call.json_parse.entry(self.json_parse.as_str()).or_default() += 1;
        *call
            .structure_check
            .entry(self.structure_check.as_str())
            .or_default() += 1;
    }
}

#[must_use]
pub(crate) struct SpineTaskGuard {
    owner: Metrics,
    kind: SpineTaskKind,
    enabled: bool,
    finished: bool,
}

impl SpineTaskGuard {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn finish_precondition_failed(mut self) {
        if self.enabled {
            let mut c = self.owner.lock();
            let entry = c.spine_tasks.entry(self.kind.as_str()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
            entry.precondition_failed += 1;
        }
        self.finished = true;
    }

    pub(crate) fn finish_skipped(mut self, reason: SpineSkipReason) {
        if self.enabled {
            let mut c = self.owner.lock();
            let entry = c.spine_tasks.entry(self.kind.as_str()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
            *entry.skipped.entry(reason.as_str()).or_default() += 1;
        }
        self.finished = true;
    }

    pub(crate) fn finish_organize_failed(mut self) {
        if self.enabled {
            let mut c = self.owner.lock();
            let entry = c.spine_tasks.entry(self.kind.as_str()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
        }
        self.finished = true;
    }

    pub(crate) fn finish_persistence(mut self, partial: bool, outcome: PersistenceOutcome) {
        if self.enabled {
            let mut c = self.owner.lock();
            let entry = c.spine_tasks.entry(self.kind.as_str()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
            *entry.persistence.entry(outcome.as_str()).or_default() += 1;
            match outcome {
                PersistenceOutcome::Saved => {
                    if partial {
                        entry.delivered_partial += 1;
                    } else {
                        entry.delivered_full += 1;
                    }
                }
                PersistenceOutcome::Conflict | PersistenceOutcome::SaveFailed => {
                    entry.delivered_unsaved += 1;
                }
            }
        }
        self.finished = true;
    }
}

impl Drop for SpineTaskGuard {
    fn drop(&mut self) {
        if !self.finished && self.enabled {
            let mut c = self.owner.lock();
            let entry = c.spine_tasks.entry(self.kind.as_str()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
            entry.interrupted_unknown += 1;
        }
    }
}

/// Checks whether the client explicitly opted out of anonymous metrics via
/// `X-Murmur-Telemetry: 0` (independent of `X-Murmur-Backflow`).
pub(crate) fn metrics_allowed(headers: &axum::http::HeaderMap) -> bool {
    !headers
        .get("x-murmur-telemetry")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use orchest::events::{RunFailureKind, ToolBatchFailure, ToolBatchRejection};
    use orchest::model::ModelFailure;
    use orchest::run::{CancelReason, PendingRequest, RequestKind, RequestTarget};

    #[test]
    fn diagnostic_projection_maps_fixed_stages_only() {
        for (stage, expected) in [
            (ModelFailureStage::Transport, "model_transport"),
            (ModelFailureStage::Timeout, "model_timeout"),
            (ModelFailureStage::Http, "model_http"),
            (ModelFailureStage::Stream, "model_stream"),
        ] {
            let diag = RunDiagnostic::Model(ModelFailure {
                stage,
                status: Some(400),
                category: Some("invalid_request_error".into()),
                parameter: None,
                retry_after_secs: None,
            });
            assert_eq!(classify_diagnostic(Some(&diag)), expected);
            assert_eq!(
                diagnostic_is_timeout(Some(&diag)),
                stage == ModelFailureStage::Timeout
            );
        }
        let batch = RunDiagnostic::ToolBatch(ToolBatchFailure {
            category: ToolBatchRejection::InvalidArguments,
            call_index: Some(0),
            tool: None,
            schema_path: None,
            executed: false,
        });
        assert_eq!(classify_diagnostic(Some(&batch)), "tool_batch");
        assert_eq!(classify_diagnostic(None), "unknown");
    }

    #[test]
    fn premature_stream_eof_and_unknown_diagnostic_stay_unknown_and_sanitized() {
        let metrics = Metrics::new(MetricsConfig::default());

        // Sub-agent retries must not inflate root model_retries; gaps and compactions are tracked.
        let mut dropped_run = metrics.begin_sdk_run(CallSite::Structured, true);
        dropped_run.observe(&RuntimeEvent::SubAgentEvent {
            parent_run_id: Default::default(),
            child_run_id: Default::default(),
            event: Box::new(RuntimeEvent::ModelRetry {
                attempt: 1,
                error: "SECRET_SUBAGENT_ERROR".into(),
                next_delay: Duration::ZERO,
                diagnostic: None,
            }),
        });
        dropped_run.observe(&RuntimeEvent::EventsDropped {
            subscriber_id: 7,
            count: 2,
            from_seq: 1,
            to_seq: 2,
        });
        dropped_run.observe(&RuntimeEvent::ContextCompacted {
            removed_messages: 3,
            summary_tokens: 10,
        });
        drop(dropped_run);

        metrics
            .begin_sdk_run(CallSite::Structured, true)
            .record_outcome_error(RunOutcomeError::Missing);
        metrics
            .begin_sdk_run(CallSite::Structured, true)
            .record_outcome_error(RunOutcomeError::Pending);
        metrics
            .begin_sdk_run(CallSite::Structured, true)
            .record_non_success_outcome(&RunOutcome::Failed {
                error: "SECRET_RAW_ERROR_DO_NOT_RECORD".into(),
                kind: RunFailureKind::Other,
                diagnostic: None,
            });
        metrics
            .begin_sdk_run(CallSite::Structured, true)
            .record_non_success_outcome(&RunOutcome::Aborted {
                reason: Some("SECRET_ABORT_REASON".into()),
                cancel_reason: Some(CancelReason::User),
            });
        metrics
            .begin_sdk_run(CallSite::Structured, true)
            .record_non_success_outcome(&RunOutcome::WaitingForApproval {
                request: PendingRequest {
                    id: "SECRET_REQ_ID".into(),
                    run_id: Default::default(),
                    kind: RequestKind::new("secret"),
                    payload: json!("SECRET_PAYLOAD"),
                    target: RequestTarget::Run,
                },
            });

        let snap = metrics.snapshot();
        let sdk = &snap["sdk_runs"]["murmur-organizer"];
        assert_eq!(sdk["started"], 6);
        assert_eq!(sdk["active"], 0);
        assert_eq!(sdk["outcomes"]["unknown"]["unassessed"], 3);
        assert_eq!(sdk["outcomes"]["failed"]["unassessed"], 1);
        assert_eq!(sdk["outcomes"]["cancelled"]["unassessed"], 1);
        assert_eq!(sdk["outcomes"]["waiting"]["unassessed"], 1);
        assert_eq!(sdk["diagnostics"]["unknown"], 1);
        assert_eq!(sdk["events"]["model_retries"], 0);
        assert_eq!(sdk["events"]["runs_with_gap"], 1);
        assert_eq!(sdk["events"]["compactions"], 1);

        let calls = &snap["model_calls"]["structured"];
        assert_eq!(calls["terminal"]["cancelled"], 2);
        assert_eq!(calls["terminal"]["unknown"], 2);
        assert_eq!(calls["terminal"]["failed"], 2);

        let serialized = snap.to_string();
        for secret in [
            "SECRET_SUBAGENT_ERROR",
            "SECRET_RAW_ERROR_DO_NOT_RECORD",
            "SECRET_ABORT_REASON",
            "SECRET_REQ_ID",
            "SECRET_PAYLOAD",
        ] {
            assert!(!serialized.contains(secret), "leaked {secret}");
        }
    }

    #[test]
    fn publisher_opt_in_atomic_write_ttl_expiry_and_write_error_isolation() {
        // Default off: no background publisher starts without explicit opt-in.
        let default_metrics = Metrics::new(MetricsConfig::default());
        assert!(default_metrics.start_publisher().is_none());

        let base = std::env::temp_dir().join(format!("murmur-metrics-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let snap_file = base.join("snapshot.json");
        assert_eq!(
            inspect_snapshot_file(&snap_file, Duration::from_secs(60), Utc::now()),
            "missing"
        );

        let metrics = Metrics::new(MetricsConfig {
            environment: "test".into(),
            samples: "synthetic",
            publish_enabled: true,
            output_dir: Some(base.clone()),
            emit_log: false,
            period: Duration::from_millis(20),
            expires_at: Some(Utc::now() + chrono::Duration::seconds(3600)),
        });
        let publisher = metrics.start_publisher().expect("opt-in publisher");
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !snap_file.exists() {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        publisher.close().unwrap();

        assert_eq!(
            inspect_snapshot_file(&snap_file, Duration::from_secs(60), Utc::now()),
            "ok"
        );
        assert_eq!(
            inspect_snapshot_file(
                &snap_file,
                Duration::from_secs(60),
                Utc::now() + chrono::Duration::seconds(120),
            ),
            "stale"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&snap_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Expired authorization writes disabled status and stops cleanly.
        let expired_dir = base.join("expired");
        let expired_pub = metrics
            .publish_with_options(
                Some(expired_dir.clone()),
                false,
                Duration::from_millis(15),
                Some(Utc::now() - chrono::Duration::seconds(1)),
            )
            .unwrap();
        expired_pub.close().unwrap();
        assert_eq!(
            inspect_snapshot_file(
                &expired_dir.join("snapshot.json"),
                Duration::from_secs(60),
                Utc::now()
            ),
            "disabled"
        );

        // Failing sink increments write_errors without breaking counters or overwriting a directory.
        let blocked_dir = base.join("blocked");
        fs::create_dir_all(blocked_dir.join("snapshot.json")).unwrap();
        let blocked_pub = metrics
            .publish_with_options(
                Some(blocked_dir.clone()),
                false,
                Duration::from_secs(60),
                None,
            )
            .unwrap();
        assert!(blocked_pub.close().is_err());
        assert_eq!(metrics.snapshot()["write_errors"], 1);
        assert!(blocked_dir.join("snapshot.json").is_dir());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn telemetry_opt_out_is_isolated_from_voice_backflow() {
        let mut headers = axum::http::HeaderMap::new();
        assert!(metrics_allowed(&headers));
        headers.insert("x-murmur-backflow", "0".parse().unwrap());
        assert!(!crate::asr_log::backflow_enabled(&headers));
        assert!(metrics_allowed(&headers));

        headers.insert("x-murmur-telemetry", "0".parse().unwrap());
        assert!(!metrics_allowed(&headers));
        headers.remove("x-murmur-backflow");
        assert!(crate::asr_log::backflow_enabled(&headers));
    }
}
