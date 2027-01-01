use crate::audio::{
    AcousticMetrics, PreprocessOptions, apply_preprocess, inspect_audio, load_audio, pcm16_le_bytes,
};
use crate::manifest::{SampleEntry, resolve_audio_path};
use crate::metrics::{
    StreamingMetrics, TextMetrics, compute_revision_rate, compute_text_metrics,
    compute_text_metrics_with_vocab, detect_draft_residue,
};
use crate::semantic::{SemanticJudge, SemanticMetrics, compute_lexical_semantic};
use galac_voice::{
    Audio, EventKind, Format,
    cloud::{Cloud, ContextMessage, RequestOptions, VadModel},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvalMode {
    Batch,
    Streaming,
    Message,
}

impl EvalMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Batch => "batch",
            Self::Streaming => "streaming",
            Self::Message => "message",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "batch" | "flash" | "sync" => Ok(Self::Batch),
            "streaming" | "stream" => Ok(Self::Streaming),
            "message" | "msg" => Ok(Self::Message),
            other => Err(format!(
                "invalid mode '{other}' (expected: streaming, message, or batch)"
            )),
        }
    }

    pub fn ttft_applicable(&self, opts: &AsrRequestOptions) -> bool {
        match self {
            Self::Batch => false,
            Self::Streaming => true,
            Self::Message => opts.intermediate_results.unwrap_or(false),
        }
    }
}

/// Per-request ASR options mapped onto `galac_voice::cloud::RequestOptions` (v0.4.0).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AsrRequestOptions {
    /// Static inline hotwords (`term -> weight`, e.g. 1..=5 or 50). Stripped from public reports.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vocabulary: BTreeMap<String, i64>,
    /// Optional uniform weight override applied to all entries in `vocabulary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocab_weight: Option<i64>,
    /// ORACLE UPPER-BOUND ONLY: injects each sample's ground-truth `keywords` as instant hotwords.
    /// Never generalize results from this mode to unseen proper nouns.
    #[serde(
        default,
        alias = "auto_vocab_weight",
        skip_serializing_if = "Option::is_none"
    )]
    pub oracle_vocab_weight: Option<i64>,
    /// Precompiled hotword list ID (private ID — masked in public reports).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocabulary_id: Option<String>,
    /// Message mode: `intermediate_result_enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intermediate_results: Option<bool>,
    /// Native polishing / disfluency removal (`disfluency_removal_enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polish: Option<bool>,
    /// Semantic punctuation (`semantic_punctuation_enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_punctuation: Option<bool>,
    /// VAD end-of-sentence silence threshold in ms (`max_sentence_silence`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sentence_silence_ms: Option<u64>,
    /// VAD speech/noise threshold in `-1.0..=1.0` (`speech_noise_threshold`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_noise_threshold: Option<f64>,
    /// Multi-threshold VAD mode (`multi_threshold_mode_enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_threshold_mode: Option<bool>,
    /// Acoustic pickup field mode (`near` -> `near_meeting_16k`, `far` -> `far_field_meeting_16k`, or custom).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_mode: Option<String>,
}

fn default_repeat() -> usize {
    1
}

fn default_run_index() -> usize {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunConfig {
    pub provider: String,
    pub model: String,
    pub mode: EvalMode,
    pub language: String,
    pub preprocess: PreprocessOptions,
    pub use_context: bool,
    #[serde(default)]
    pub global_context: Vec<String>,
    #[serde(default)]
    pub asr_options: AsrRequestOptions,
    #[serde(default)]
    pub extra_options: Value,
    pub pacing: f64,
    #[serde(default = "default_repeat")]
    pub repeat: usize,
    #[serde(default)]
    pub semantic_judge: bool,
    pub mock: bool,
    #[serde(default)]
    pub trace_events: bool,
}

impl RunConfig {
    pub fn ttft_applicable(&self) -> bool {
        self.mode.ttft_applicable(&self.asr_options)
    }

    pub fn has_oracle_leakage(&self) -> bool {
        self.asr_options.oracle_vocab_weight.is_some()
    }

    /// Produces a reproducible, privacy-safe config snapshot with zero private vocabulary terms,
    /// zero private context strings, and zero secret identifiers.
    pub fn sanitized(&self) -> SanitizedRunConfig {
        let context_chars: usize = self.global_context.iter().map(|s| s.chars().count()).sum();
        let extra_option_keys: Vec<String> = match &self.extra_options {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => Vec::new(),
        };
        SanitizedRunConfig {
            provider: self.provider.clone(),
            model: self.model.clone(),
            mode: self.mode,
            language: self.language.clone(),
            ttft_applicable: self.ttft_applicable(),
            preprocess: self.preprocess,
            use_context: self.use_context,
            global_context_entries: self.global_context.len(),
            global_context_chars: context_chars,
            inline_vocabulary_count: self.asr_options.vocabulary.len(),
            vocab_weight: self.asr_options.vocab_weight,
            oracle_vocab_weight: self.asr_options.oracle_vocab_weight,
            oracle_leakage: self.has_oracle_leakage(),
            vocabulary_id_configured: self
                .asr_options
                .vocabulary_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            intermediate_results: self.asr_options.intermediate_results,
            polish: self.asr_options.polish,
            semantic_punctuation: self.asr_options.semantic_punctuation,
            max_sentence_silence_ms: self.asr_options.max_sentence_silence_ms,
            speech_noise_threshold: self.asr_options.speech_noise_threshold,
            multi_threshold_mode: self.asr_options.multi_threshold_mode,
            field_mode: self.asr_options.field_mode.clone(),
            extra_option_keys,
            pacing: self.pacing,
            repeat: self.repeat.max(1),
            semantic_judge: self.semantic_judge,
            mock: self.mock,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SanitizedRunConfig {
    pub provider: String,
    pub model: String,
    pub mode: EvalMode,
    pub language: String,
    pub ttft_applicable: bool,
    pub preprocess: PreprocessOptions,
    pub use_context: bool,
    pub global_context_entries: usize,
    pub global_context_chars: usize,
    pub inline_vocabulary_count: usize,
    #[serde(default)]
    pub vocab_weight: Option<i64>,
    #[serde(default, alias = "auto_vocab_weight")]
    pub oracle_vocab_weight: Option<i64>,
    #[serde(default)]
    pub oracle_leakage: bool,
    pub vocabulary_id_configured: bool,
    pub intermediate_results: Option<bool>,
    pub polish: Option<bool>,
    pub semantic_punctuation: Option<bool>,
    pub max_sentence_silence_ms: Option<u64>,
    pub speech_noise_threshold: Option<f64>,
    pub multi_threshold_mode: Option<bool>,
    pub field_mode: Option<String>,
    pub extra_option_keys: Vec<String>,
    pub pacing: f64,
    #[serde(default = "default_repeat")]
    pub repeat: usize,
    pub semantic_judge: bool,
    pub mock: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SampleResult {
    pub id: String,
    #[serde(default = "default_run_index")]
    pub run_index: usize,
    pub platform: crate::manifest::Platform,
    pub scenario: String,
    pub device: String,
    pub mic: String,
    pub capture_backend: String,
    pub audio_path: String,
    pub reference: String,
    pub hypothesis: String,
    pub streaming_preview: Option<String>,
    pub error: Option<String>,
    pub acoustic: Option<AcousticMetrics>,
    pub text: Option<TextMetrics>,
    #[serde(default)]
    pub semantic: Option<SemanticMetrics>,
    pub latency_ms: u64,
    pub streaming: Option<StreamingMetrics>,
}

pub fn load_env_defaults(repo_root: &Path) {
    let server_env = repo_root.join("server/.env");
    if server_env.is_file() {
        let _ = dotenvy::from_path(&server_env);
    }
    let root_env = repo_root.join(".env");
    if root_env.is_file() {
        let _ = dotenvy::from_path(&root_env);
    }
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

pub fn build_engine(cfg: &RunConfig) -> Result<Cloud, String> {
    let provider = cfg.provider.trim().to_ascii_lowercase();
    let (api_key, api_url) = match provider.as_str() {
        "aliyun" => {
            let key = env_or("DASHSCOPE_API_KEY", "");
            if key.is_empty() {
                return Err(
                    "DASHSCOPE_API_KEY is not set (checked process env and server/.env)".to_owned(),
                );
            }
            let ws = env_or("DASHSCOPE_WORKSPACE_ID", "");
            let host = if ws.is_empty() {
                "dashscope.aliyuncs.com".to_owned()
            } else if ws.contains('.') {
                ws
            } else {
                format!(
                    "{ws}.{}.maas.aliyuncs.com",
                    env_or("DASHSCOPE_REGION", "cn-beijing")
                )
            };
            let url = match cfg.mode {
                EvalMode::Batch => {
                    format!("https://{host}/api/v1/services/aigc/multimodal-generation/generation")
                }
                EvalMode::Streaming | EvalMode::Message => {
                    format!("wss://{host}/api-ws/v1/inference/")
                }
            };
            (key, Some(url))
        }
        "volcengine" => (
            env_or("VOLCENGINE_API_KEY", ""),
            std::env::var("VOLCENGINE_ASR_URL").ok(),
        ),
        "soniox" => (env_or("SONIOX_API_KEY", ""), None),
        "deepgram" => (env_or("DEEPGRAM_API_KEY", ""), None),
        "elevenlabs" => (env_or("ELEVENLABS_API_KEY", ""), None),
        "assemblyai" => (env_or("ASSEMBLYAI_API_KEY", ""), None),
        "speechmatics" => (env_or("SPEECHMATICS_API_KEY", ""), None),
        other => (
            env_or(&format!("{}_API_KEY", other.to_ascii_uppercase()), ""),
            None,
        ),
    };

    if api_key.is_empty() {
        return Err(format!("missing API key for provider '{provider}'"));
    }

    let url_ref = api_url.as_deref();
    match cfg.mode {
        EvalMode::Batch => Cloud::batch(&provider, &cfg.model, &api_key, url_ref),
        EvalMode::Streaming | EvalMode::Message => {
            Cloud::streaming(&provider, &cfg.model, &api_key, url_ref)
        }
    }
    .map_err(|e| {
        format!(
            "failed to build galac-voice Cloud engine {provider}/{} ({}): {e}",
            cfg.model,
            cfg.mode.as_str()
        )
    })
}

pub fn parse_vad_model(field: &str) -> VadModel {
    match field.trim().to_ascii_lowercase().as_str() {
        "near" | "near_field" | "near_meeting_16k" => VadModel::NearMeeting16k,
        "far" | "far_field" | "far_field_meeting_16k" => VadModel::FarFieldMeeting16k,
        _ => VadModel::from(field.trim()),
    }
}

pub struct BuiltRequestOptions {
    pub options: RequestOptions,
    pub prompted_vocab_terms: Vec<String>,
}

/// Builds a `galac_voice::cloud::RequestOptions` for one utterance and returns the exact
/// list of prompted vocabulary terms so scoring can partition In-Vocab vs OOV keywords
/// and audit distractor false-positive bias without ground-truth leakage.
pub fn build_galac_options(cfg: &RunConfig, entry: &SampleEntry) -> BuiltRequestOptions {
    let mut req = RequestOptions::new();

    let lang_trimmed = cfg.language.trim();
    if lang_trimmed.is_empty() || lang_trimmed.eq_ignore_ascii_case("auto") {
        req = req.auto_language();
    } else if lang_trimmed.contains(',') {
        let hints: Vec<String> = lang_trimmed
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if !hints.is_empty() {
            req = req.language_hints(hints);
        }
    } else {
        req = req.language(lang_trimmed);
    }

    let opts = &cfg.asr_options;

    // Static inline hotwords (`vocabulary`), optionally weight-overridden by `vocab_weight`.
    // Only explicit `oracle_vocab_weight` injects per-sample ground-truth `entry.keywords`.
    let mut vocab = BTreeMap::new();
    for (term, weight) in &opts.vocabulary {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            vocab.insert(trimmed.to_owned(), opts.vocab_weight.unwrap_or(*weight));
        }
    }
    if let Some(weight) = opts.oracle_vocab_weight {
        for kw in &entry.keywords {
            let trimmed = kw.trim();
            if !trimmed.is_empty() {
                vocab.entry(trimmed.to_owned()).or_insert(weight);
            }
        }
    }
    let prompted_vocab_terms: Vec<String> = vocab.keys().cloned().collect();
    if !vocab.is_empty() {
        req = req.vocabulary(vocab);
    } else if let Some(vid) = opts
        .vocabulary_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        req = req.vocabulary_id(vid);
    }

    if let Some(v) = opts.intermediate_results {
        req = req.intermediate_result_enabled(v);
    }
    if let Some(v) = opts.polish {
        req = req.disfluency_removal_enabled(v);
    }
    if let Some(v) = opts.semantic_punctuation {
        req = req.extra_option("semantic_punctuation_enabled", Value::Bool(v));
    }
    if let Some(ms) = opts.max_sentence_silence_ms {
        req = req.max_sentence_silence_ms(ms.min(u64::from(u32::MAX)) as u32);
    }
    if let Some(th) = opts.speech_noise_threshold {
        req = req.speech_noise_threshold(th);
    }
    if let Some(v) = opts.multi_threshold_mode {
        req = req.extra_option("multi_threshold_mode_enabled", Value::Bool(v));
    }
    if let Some(field) = opts
        .field_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        req = req.vad_model(parse_vad_model(field));
    }

    if cfg.use_context {
        // Strict anti-leakage rule: never auto-inject `entry.keywords` into context.
        // Only fixed domain/recent-topic `global_context` and explicit `entry.context` are sent.
        let mut lines = Vec::new();
        for c in &cfg.global_context {
            if !c.trim().is_empty() {
                lines.push(c.trim().to_owned());
            }
        }
        for c in &entry.context {
            if !c.trim().is_empty() {
                lines.push(c.trim().to_owned());
            }
        }
        if !lines.is_empty() {
            let joined = lines.join("\n");
            let prompt_text: String = joined.chars().take(400).collect();
            req = req.context([ContextMessage::user(prompt_text)]);
        }
    }

    if let Value::Object(extra_map) = &cfg.extra_options {
        req = req.extra_options(extra_map.iter().map(|(k, v)| (k.clone(), v.clone())));
    }

    BuiltRequestOptions {
        options: req,
        prompted_vocab_terms,
    }
}

async fn score_semantic(
    judge: Option<&SemanticJudge>,
    reference: &str,
    hypothesis: &str,
) -> SemanticMetrics {
    match judge {
        Some(j) => j.score(reference, hypothesis).await,
        None => compute_lexical_semantic(reference, hypothesis),
    }
}

pub async fn evaluate_sample(
    engine: Option<&Cloud>,
    judge: Option<&SemanticJudge>,
    cfg: &RunConfig,
    manifest_path: &Path,
    entry: &SampleEntry,
    run_index: usize,
) -> SampleResult {
    let resolved = resolve_audio_path(manifest_path, &entry.audio_path);
    let raw_audio = match load_audio(&resolved) {
        Ok(a) => a,
        Err(err) => {
            return SampleResult {
                id: entry.id.clone(),
                run_index,
                platform: entry.platform.clone(),
                scenario: entry.scenario.clone(),
                device: entry.device.clone(),
                mic: entry.mic.clone(),
                capture_backend: entry.capture_backend.clone(),
                audio_path: entry.audio_path.clone(),
                reference: entry.reference.clone(),
                hypothesis: String::new(),
                streaming_preview: None,
                error: Some(err),
                acoustic: None,
                text: None,
                semantic: None,
                latency_ms: 0,
                streaming: None,
            };
        }
    };

    let processed = match apply_preprocess(&raw_audio, cfg.preprocess) {
        Ok(a) => a,
        Err(err) => {
            return SampleResult {
                id: entry.id.clone(),
                run_index,
                platform: entry.platform.clone(),
                scenario: entry.scenario.clone(),
                device: entry.device.clone(),
                mic: entry.mic.clone(),
                capture_backend: entry.capture_backend.clone(),
                audio_path: entry.audio_path.clone(),
                reference: entry.reference.clone(),
                hypothesis: String::new(),
                streaming_preview: None,
                error: Some(err),
                acoustic: Some(inspect_audio(&raw_audio.samples)),
                text: None,
                semantic: None,
                latency_ms: 0,
                streaming: None,
            };
        }
    };

    let acoustic = inspect_audio(&processed.samples);
    let built = build_galac_options(cfg, entry);

    if cfg.mock {
        let hyp = entry.reference.clone();
        let text = compute_text_metrics_with_vocab(
            &entry.reference,
            &hyp,
            &entry.keywords,
            &built.prompted_vocab_terms,
        );
        let semantic = compute_lexical_semantic(&entry.reference, &hyp);
        let ttft_applicable = cfg.ttft_applicable();
        let streaming = matches!(cfg.mode, EvalMode::Streaming | EvalMode::Message).then_some(
            StreamingMetrics {
                connect_ms: 12,
                ttft_applicable,
                ttft_ms: ttft_applicable.then_some(120),
                finalize_ms: Some(80),
                total_ms: 200,
                rtf: 0.1,
                partial_events: if ttft_applicable { 3 } else { 0 },
                final_events: 1,
                revision_rate: 0.0,
                partial_vs_final_cer: ttft_applicable.then_some(0.0),
                unique_segment_ids: 1,
                segment_id_drifts: 0,
                uncommitted_drafts_at_finish: 0,
                draft_residue_detected: false,
            },
        );
        return SampleResult {
            id: entry.id.clone(),
            run_index,
            platform: entry.platform.clone(),
            scenario: entry.scenario.clone(),
            device: entry.device.clone(),
            mic: entry.mic.clone(),
            capture_backend: entry.capture_backend.clone(),
            audio_path: entry.audio_path.clone(),
            reference: entry.reference.clone(),
            hypothesis: hyp.clone(),
            streaming_preview: ttft_applicable.then_some(hyp),
            error: None,
            acoustic: Some(acoustic),
            text: Some(text),
            semantic: Some(semantic),
            latency_ms: 200,
            streaming,
        };
    }

    let Some(engine) = engine else {
        return SampleResult {
            id: entry.id.clone(),
            run_index,
            platform: entry.platform.clone(),
            scenario: entry.scenario.clone(),
            device: entry.device.clone(),
            mic: entry.mic.clone(),
            capture_backend: entry.capture_backend.clone(),
            audio_path: entry.audio_path.clone(),
            reference: entry.reference.clone(),
            hypothesis: String::new(),
            streaming_preview: None,
            error: Some("ASR engine not initialized".to_owned()),
            acoustic: Some(acoustic),
            text: None,
            semantic: None,
            latency_ms: 0,
            streaming: None,
        };
    };

    match cfg.mode {
        EvalMode::Batch => {
            let started = Instant::now();
            let audio = Audio {
                bytes: &processed.wav_bytes,
                format: Format::Wav,
            };
            match engine.transcribe(audio, &built.options).await {
                Ok(text_out) => {
                    let latency_ms = started.elapsed().as_millis() as u64;
                    let text = compute_text_metrics_with_vocab(
                        &entry.reference,
                        &text_out,
                        &entry.keywords,
                        &built.prompted_vocab_terms,
                    );
                    let semantic = score_semantic(judge, &entry.reference, &text_out).await;
                    SampleResult {
                        id: entry.id.clone(),
                        run_index,
                        platform: entry.platform.clone(),
                        scenario: entry.scenario.clone(),
                        device: entry.device.clone(),
                        mic: entry.mic.clone(),
                        capture_backend: entry.capture_backend.clone(),
                        audio_path: entry.audio_path.clone(),
                        reference: entry.reference.clone(),
                        hypothesis: text_out,
                        streaming_preview: None,
                        error: None,
                        acoustic: Some(acoustic),
                        text: Some(text),
                        semantic: Some(semantic),
                        latency_ms,
                        streaming: None,
                    }
                }
                Err(err) => SampleResult {
                    id: entry.id.clone(),
                    run_index,
                    platform: entry.platform.clone(),
                    scenario: entry.scenario.clone(),
                    device: entry.device.clone(),
                    mic: entry.mic.clone(),
                    capture_backend: entry.capture_backend.clone(),
                    audio_path: entry.audio_path.clone(),
                    reference: entry.reference.clone(),
                    hypothesis: String::new(),
                    streaming_preview: None,
                    error: Some(err.to_string()),
                    acoustic: Some(acoustic),
                    text: None,
                    semantic: None,
                    latency_ms: started.elapsed().as_millis() as u64,
                    streaming: None,
                },
            }
        }
        EvalMode::Streaming | EvalMode::Message => {
            run_streaming_sample(
                engine,
                judge,
                cfg,
                entry,
                run_index,
                &processed.samples,
                acoustic,
                &built.options,
                &built.prompted_vocab_terms,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_streaming_sample(
    engine: &Cloud,
    judge: Option<&SemanticJudge>,
    cfg: &RunConfig,
    entry: &SampleEntry,
    run_index: usize,
    samples: &[i16],
    acoustic: AcousticMetrics,
    options: &RequestOptions,
    prompted_vocab_terms: &[String],
) -> SampleResult {
    let connect_start = Instant::now();
    let mut session_res = None;
    for attempt in 0..2 {
        match tokio::time::timeout(
            Duration::from_secs(15),
            engine.transcribe_stream(Format::Pcm16Le, options),
        )
        .await
        {
            Ok(Ok(s)) => {
                session_res = Some(Ok(s));
                break;
            }
            Ok(Err(err)) => {
                let retryable = err.retryable() || matches!(err, galac_voice::AsrError::Provider);
                if attempt == 0 && retryable {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    continue;
                }
                session_res = Some(Err(format!("transcribe_stream failed: {err}")));
                break;
            }
            Err(_) => {
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    continue;
                }
                session_res = Some(Err("transcribe_stream timed out".to_owned()));
                break;
            }
        }
    }
    let mut session = match session_res.unwrap() {
        Ok(s) => s,
        Err(err_msg) => {
            return SampleResult {
                id: entry.id.clone(),
                run_index,
                platform: entry.platform.clone(),
                scenario: entry.scenario.clone(),
                device: entry.device.clone(),
                mic: entry.mic.clone(),
                capture_backend: entry.capture_backend.clone(),
                audio_path: entry.audio_path.clone(),
                reference: entry.reference.clone(),
                hypothesis: String::new(),
                streaming_preview: None,
                error: Some(err_msg),
                acoustic: Some(acoustic),
                text: None,
                semantic: None,
                latency_ms: connect_start.elapsed().as_millis() as u64,
                streaming: None,
            };
        }
    };
    let connect_ms = connect_start.elapsed().as_millis() as u64;

    let pcm = pcm16_le_bytes(samples);
    let pacing = cfg.pacing;
    // 60 ms frame @ 16 kHz PCM16 = 960 samples = 1920 bytes (matching Murmur Opus transport).
    let frame_bytes = 1920usize;
    let frame_interval = if pacing > 0.0 {
        Some(Duration::from_secs_f64(0.060 / pacing))
    } else {
        None
    };

    struct CommittedSeg {
        partial: Option<String>,
        final_text: String,
    }

    let ttft_applicable = cfg.ttft_applicable();
    let mut committed_segs: Vec<CommittedSeg> = Vec::new();
    let mut committed_ids: HashSet<String> = HashSet::new();
    let mut seen_seg_ids: HashSet<String> = HashSet::new();
    let mut active_seg_id: Option<String> = None;
    let mut active_partial: Option<String> = None;
    let mut first_partial: Option<String> = None;
    let mut segment_id_drifts = 0usize;
    let mut partial_events = 0usize;
    let mut final_events = 0usize;
    let mut partial_snapshots: Vec<String> = Vec::new();
    let mut first_audio_at: Option<Instant> = None;
    let mut finish_at: Option<Instant> = None;
    let mut first_token_at: Option<Instant> = None;
    let mut stream_err: Option<String> = None;

    let mut offset = 0usize;
    let mut input_done = false;
    let deadline = tokio::time::sleep(Duration::from_secs(180));
    tokio::pin!(deadline);
    // Persistent interval prevents incoming partial events from resetting the frame pacing timer.
    let mut frame_ticker = frame_interval.map(|d| {
        let mut iv = tokio::time::interval(d);
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
        iv
    });

    let mut on_event = |kind: EventKind| -> bool {
        let committed = matches!(kind, EventKind::Final { .. });
        match kind {
            EventKind::Partial { segment, text } | EventKind::Final { segment, text } => {
                if cfg.trace_events {
                    let label = segment.as_deref().unwrap_or("<none>");
                    let kind_s = if committed { "Final" } else { "Partial" };
                    eprintln!(
                        "    [event {}] {kind_s} seg={label} text={text:?}",
                        entry.id
                    );
                }
                if let Some(ref id) = segment {
                    seen_seg_ids.insert(id.clone());
                    if committed_ids.contains(id) {
                        return false;
                    }
                    if let Some(ref prev_id) = active_seg_id
                        && prev_id != id
                    {
                        segment_id_drifts += 1;
                    }
                }
                if committed {
                    final_events += 1;
                } else {
                    partial_events += 1;
                    if first_partial.is_none() && !text.trim().is_empty() {
                        first_partial = Some(text.clone());
                    }
                }
                if ttft_applicable && first_token_at.is_none() && !text.trim().is_empty() {
                    first_token_at = Some(Instant::now());
                }
                if committed {
                    if let Some(id) = segment {
                        committed_ids.insert(id);
                    }
                    let partial = active_partial.take();
                    active_seg_id = None;
                    committed_segs.push(CommittedSeg {
                        partial,
                        final_text: text,
                    });
                } else {
                    active_seg_id = segment;
                    active_partial = Some(text);
                    let mut snap: String = committed_segs
                        .iter()
                        .map(|s| s.final_text.as_str())
                        .collect();
                    if let Some(draft) = &active_partial {
                        snap.push_str(draft);
                    }
                    partial_snapshots.push(snap);
                }
                false
            }
            EventKind::Finished => true,
            EventKind::Failed(err) => {
                stream_err = Some(err.to_string());
                true
            }
        }
    };

    loop {
        if !input_done {
            tokio::select! {
                biased;
                _ = &mut deadline => {
                    stream_err = Some("streaming recognition timed out".to_owned());
                    session.cancel();
                    break;
                }
                ev = session.next_event() => {
                    match ev {
                        Some(ev) => {
                            if on_event(ev.kind) {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = async {
                    if let Some(iv) = frame_ticker.as_mut() {
                        iv.tick().await;
                    }
                } => {
                    if offset < pcm.len() {
                        let end = (offset + frame_bytes).min(pcm.len());
                        if first_audio_at.is_none() {
                            first_audio_at = Some(Instant::now());
                        }
                        if let Err(err) = session.push(&pcm[offset..end]).await {
                            stream_err = Some(format!("push frame failed: {err}"));
                            break;
                        }
                        offset = end;
                    }
                    if offset >= pcm.len() {
                        input_done = true;
                        finish_at = Some(Instant::now());
                        session.finish_input();
                    }
                }
            }
        } else {
            tokio::select! {
                _ = &mut deadline => {
                    stream_err = Some("streaming recognition timed out".to_owned());
                    session.cancel();
                    break;
                }
                ev = session.next_event() => {
                    match ev {
                        Some(ev) => {
                            if on_event(ev.kind) {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    }

    let done_at = Instant::now();
    let ttft_ms = if ttft_applicable {
        match (first_audio_at, first_token_at) {
            (Some(a), Some(t)) if t >= a => Some(t.duration_since(a).as_millis() as u64),
            _ => None,
        }
    } else {
        None
    };
    let finalize_ms = finish_at
        .filter(|&f| done_at >= f)
        .map(|f| done_at.duration_since(f).as_millis() as u64);
    let total_ms = connect_start.elapsed().as_millis() as u64;
    let rtf = if acoustic.duration_ms == 0 {
        0.0
    } else {
        total_ms as f64 / acoustic.duration_ms as f64
    };

    let uncommitted_drafts_at_finish = usize::from(active_partial.is_some());
    let mut hypothesis: String = committed_segs
        .iter()
        .map(|s| s.final_text.as_str())
        .collect();
    if let Some(draft) = &active_partial {
        hypothesis.push_str(draft);
    }
    let mut streaming_preview: String = committed_segs
        .iter()
        .map(|s| s.partial.as_deref().unwrap_or(&s.final_text))
        .collect();
    if let Some(draft) = &active_partial {
        streaming_preview.push_str(draft);
    }

    let partial_vs_final_cer =
        (ttft_applicable && !streaming_preview.is_empty() && !hypothesis.is_empty())
            .then(|| compute_text_metrics(&hypothesis, &streaming_preview, &[]).cer);

    let draft_residue_detected = detect_draft_residue(first_partial.as_deref(), &hypothesis);

    let streaming_metrics = StreamingMetrics {
        connect_ms,
        ttft_applicable,
        ttft_ms,
        finalize_ms,
        total_ms,
        rtf,
        partial_events,
        final_events,
        revision_rate: compute_revision_rate(&partial_snapshots),
        partial_vs_final_cer,
        unique_segment_ids: seen_seg_ids.len(),
        segment_id_drifts,
        uncommitted_drafts_at_finish,
        draft_residue_detected,
    };

    let (text, semantic) = if stream_err.is_none() {
        let tm = compute_text_metrics_with_vocab(
            &entry.reference,
            &hypothesis,
            &entry.keywords,
            prompted_vocab_terms,
        );
        let sm = score_semantic(judge, &entry.reference, &hypothesis).await;
        (Some(tm), Some(sm))
    } else {
        (None, None)
    };

    SampleResult {
        id: entry.id.clone(),
        run_index,
        platform: entry.platform.clone(),
        scenario: entry.scenario.clone(),
        device: entry.device.clone(),
        mic: entry.mic.clone(),
        capture_backend: entry.capture_backend.clone(),
        audio_path: entry.audio_path.clone(),
        reference: entry.reference.clone(),
        hypothesis,
        streaming_preview: ttft_applicable.then_some(streaming_preview),
        error: stream_err,
        acoustic: Some(acoustic),
        text,
        semantic,
        latency_ms: total_ms,
        streaming: Some(streaming_metrics),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Platform;

    fn sample() -> SampleEntry {
        SampleEntry {
            id: "s1".into(),
            platform: Platform::Macos,
            audio_path: "audio/s1.wav".into(),
            reference: "测试".into(),
            scenario: "jargon".into(),
            device: "MacBook".into(),
            mic: "built-in".into(),
            capture_backend: "cpal".into(),
            os_version: String::new(),
            speaker: String::new(),
            keywords: vec!["Murmur".into(), "Orchest".into()],
            context: vec!["PRIVATE_CONTEXT_HINT".into()],
            notes: String::new(),
            recorded_at: String::new(),
        }
    }

    #[test]
    fn builds_galac_voice_request_options_without_leaking_keywords_by_default() {
        let mut vocab = BTreeMap::new();
        vocab.insert("念念".into(), 5);
        let cfg = RunConfig {
            provider: "aliyun".into(),
            model: "qwen-audio-3.1-asr-flash-message".into(),
            mode: EvalMode::Message,
            language: "zh,en".into(),
            preprocess: PreprocessOptions::default(),
            use_context: true,
            global_context: vec!["SECRET_GLOBAL_CONTEXT".into()],
            asr_options: AsrRequestOptions {
                vocabulary: vocab.clone(),
                vocab_weight: Some(50),
                oracle_vocab_weight: None,
                vocabulary_id: None,
                intermediate_results: Some(false),
                polish: Some(true),
                semantic_punctuation: Some(true),
                max_sentence_silence_ms: Some(800),
                speech_noise_threshold: Some(-0.2),
                multi_threshold_mode: Some(true),
                field_mode: Some("near".into()),
            },
            extra_options: Value::Null,
            pacing: 1.0,
            repeat: 3,
            semantic_judge: false,
            mock: true,
            trace_events: false,
        };
        assert!(!cfg.ttft_applicable());
        assert!(!cfg.has_oracle_leakage());
        assert_eq!(parse_vad_model("near"), VadModel::NearMeeting16k);
        assert_eq!(parse_vad_model("far"), VadModel::FarFieldMeeting16k);

        let built = build_galac_options(&cfg, &sample());
        // Without oracle_vocab_weight, sample keywords ("Murmur", "Orchest") must NOT be injected!
        assert_eq!(built.prompted_vocab_terms, vec!["念念"]);
        let debug_str = format!("{:?}", built.options);
        assert!(debug_str.contains("NearMeeting16k"));
        assert!(debug_str.contains("vocabulary_count: 1"));
        assert!(debug_str.contains("context_count: 1"));
        assert!(!debug_str.contains("SECRET_GLOBAL_CONTEXT"));
        assert!(!debug_str.contains("念念"));

        // Explicit oracle mode injects per-sample keywords and marks oracle_leakage = true.
        let mut oracle_cfg = cfg.clone();
        oracle_cfg.asr_options.oracle_vocab_weight = Some(5);
        assert!(oracle_cfg.has_oracle_leakage());
        let oracle_built = build_galac_options(&oracle_cfg, &sample());
        assert_eq!(oracle_built.prompted_vocab_terms.len(), 3);
        let sanitized_oracle = oracle_cfg.sanitized();
        assert!(sanitized_oracle.oracle_leakage);

        let sanitized = serde_json::to_string(&cfg.sanitized()).unwrap();
        assert!(!sanitized.contains("SECRET_GLOBAL_CONTEXT"));
        assert!(!sanitized.contains("念念"));
    }
}
