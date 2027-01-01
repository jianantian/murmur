mod audio;
mod manifest;
mod metrics;
mod report;
mod runner;
mod semantic;

use audio::{PreprocessOptions, inspect_audio, load_audio, transcode_to_wav16k};
use chrono::Utc;
use clap::{Parser, Subcommand};
use galac_voice::{AgcConfig, capture};
use manifest::{
    Platform, SampleEntry, load_dataset, load_script, resolve_audio_path, upsert_manifest_entry,
};
use report::{
    SuiteGroupPublicSummary, SuitePublicSummary, build_report, print_terminal_summary,
    render_comparison_markdown, render_markdown, render_public_markdown,
    render_suite_public_markdown,
};
use runner::{
    AsrRequestOptions, EvalMode, RunConfig, build_engine, evaluate_sample, load_env_defaults,
};
use semantic::SemanticJudge;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Parser)]
#[command(
    name = "asr-eval",
    about = "Murmur multi-platform (iOS / macOS / Android) ASR evaluation framework"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize platform-separated dataset directories under debug/asr-eval/datasets/
    Init {
        #[arg(long, default_value = "debug/asr-eval")]
        dir: PathBuf,
    },
    /// Interactively record a macOS evaluation dataset using galac-voice capture (exact Murmur pipeline)
    Record {
        #[arg(long, default_value = "tools/asr-eval/prompts/starter-script-zh.json")]
        script: PathBuf,
        #[arg(long, default_value = "debug/asr-eval/datasets")]
        datasets: PathBuf,
        #[arg(long)]
        scenarios: Option<String>,
        #[arg(long)]
        ids: Option<String>,
        #[arg(long, default_value = "MacBook")]
        device: String,
        #[arg(long, default_value = "built-in")]
        mic: String,
        #[arg(long, default_value = "cpal")]
        backend: String,
        #[arg(long, default_value = "owner")]
        speaker: String,
        #[arg(long)]
        agc: bool,
    },
    /// Import recorded audio files (e.g. iOS Voice Memos .m4a/.wav/.caf) into a platform dataset
    Import {
        #[arg(long)]
        platform: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value = "tools/asr-eval/prompts/starter-script-zh.json")]
        script: PathBuf,
        #[arg(long, default_value = "debug/asr-eval/datasets")]
        datasets: PathBuf,
        #[arg(long)]
        id: Option<String>,
        /// Map imported files in chronological order to these comma-separated script IDs (no renaming needed on iPhone!)
        #[arg(long)]
        order_ids: Option<String>,
        #[arg(long)]
        reference: Option<String>,
        #[arg(long)]
        scenario: Option<String>,
        #[arg(long, default_value = "")]
        device: String,
        #[arg(long, default_value = "built-in")]
        mic: String,
        #[arg(long, default_value = "ios_voice_memo")]
        backend: String,
        #[arg(long, default_value = "")]
        os_version: String,
        #[arg(long, default_value = "owner")]
        speaker: String,
    },
    /// Synthesize a macOS `say` smoke dataset under platform=synthetic to verify the harness end-to-end
    Synth {
        #[arg(long, default_value = "tools/asr-eval/prompts/starter-script-zh.json")]
        script: PathBuf,
        #[arg(long, default_value = "debug/asr-eval/datasets")]
        datasets: PathBuf,
        #[arg(long, default_value_t = 5)]
        limit: usize,
        #[arg(long, default_value = "Tingting")]
        voice: String,
    },
    /// Inspect acoustic health (RMS, SNR, clipping, Silero VAD onset/tail) without calling any ASR API
    Inspect {
        dataset: PathBuf,
        #[arg(long)]
        platform: Option<String>,
    },
    /// Run ASR evaluation over a dataset (supports Streaming, Message, and sync Batch Flash modes)
    Run {
        dataset: PathBuf,
        #[arg(long)]
        platform: Option<String>,
        /// Recognition mode: streaming, message, or batch
        #[arg(long, default_value = "streaming")]
        mode: String,
        #[arg(long, default_value = "aliyun")]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        /// Language hint: `auto`, `zh`, or `zh,en`
        #[arg(long, default_value = "zh")]
        language: String,
        /// JSON object file mapping hotword -> weight (e.g. {"Murmur": 5, "念念": 5})
        #[arg(long)]
        vocab_file: Option<PathBuf>,
        /// Uniform weight override applied to all entries in `--vocab-file` (e.g. 5 or 50)
        #[arg(long)]
        vocab_weight: Option<i64>,
        /// ORACLE UPPER-BOUND ONLY: inject each sample's ground-truth keywords as hotwords
        #[arg(long, alias = "auto-vocab-weight")]
        oracle_vocab_weight: Option<i64>,
        /// Precompiled DashScope vocabulary ID
        #[arg(long)]
        vocabulary_id: Option<String>,
        #[arg(long)]
        use_context: bool,
        #[arg(long, default_value = "tools/asr-eval/prompts/starter-script-zh.json")]
        context_script: PathBuf,
        /// Message mode: enable/disable intermediate streaming results (`intermediate_result_enabled`)
        #[arg(long)]
        intermediate_results: Option<bool>,
        /// Native polishing / disfluency removal (`disfluency_removal_enabled`)
        #[arg(long)]
        polish: Option<bool>,
        /// Semantic punctuation (`semantic_punctuation_enabled`)
        #[arg(long)]
        semantic_punctuation: Option<bool>,
        /// VAD end-of-sentence silence threshold in ms (`max_sentence_silence`)
        #[arg(long)]
        max_sentence_silence_ms: Option<u64>,
        /// VAD speech/noise threshold in -1.0..=1.0 (`speech_noise_threshold`)
        #[arg(long, allow_hyphen_values = true)]
        speech_noise_threshold: Option<f64>,
        /// Multi-threshold VAD mode (`multi_threshold_mode_enabled`)
        #[arg(long)]
        multi_threshold_mode: Option<bool>,
        /// Pickup field mode: `near` or `far`
        #[arg(long)]
        field_mode: Option<String>,
        /// Extra JSON object merged into provider ASR options
        #[arg(long)]
        options: Option<String>,
        #[arg(long)]
        agc: bool,
        #[arg(long)]
        opus: bool,
        #[arg(long, default_value_t = 1.0)]
        pacing: f64,
        /// Repeat the dataset N times to stabilize P95/Max tail-latency percentiles on small datasets
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// Enable LLM semantic fidelity judge (uses DEEPSEEK_API_KEY from server/.env)
        #[arg(long)]
        semantic_judge: bool,
        #[arg(long)]
        mock: bool,
        #[arg(long)]
        trace_events: bool,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "debug/asr-eval/runs")]
        out_dir: PathBuf,
    },
    /// Run a reproducible multi-group experiment suite JSON and emit sanitized public comparison reports
    Suite {
        /// Suite definition JSON (e.g. tools/asr-eval/prompts/suite-qwen31-matrix.json)
        suite_file: PathBuf,
        /// Manifest JSONL file or datasets directory
        dataset: PathBuf,
        #[arg(long)]
        platform: Option<String>,
        /// Comma-separated subset of group names to run
        #[arg(long)]
        groups: Option<String>,
        #[arg(long, default_value = "tools/asr-eval/prompts/starter-script-zh.json")]
        context_script: PathBuf,
        /// Override the static vocabulary file for vocab-enabled suite groups (never applied to no-vocab control groups)
        #[arg(long)]
        vocab_file: Option<PathBuf>,
        #[arg(long, default_value_t = 1.0)]
        pacing: f64,
        /// Repeat each group N times to stabilize P95/Max tail-latency percentiles
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        #[arg(long)]
        semantic_judge: bool,
        #[arg(long)]
        mock: bool,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "debug/asr-eval/runs")]
        out_dir: PathBuf,
    },
    /// Compare two run JSON files (baseline vs candidate) by platform and scenario
    Compare {
        baseline: PathBuf,
        candidate: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SuiteFile {
    version: u32,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    baseline_group: Option<String>,
    groups: Vec<SuiteGroupSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SuiteGroupSpec {
    name: String,
    #[serde(default)]
    description: String,
    mode: String,
    #[serde(default = "default_provider")]
    provider: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default = "default_lang")]
    language: String,
    #[serde(default)]
    use_context: bool,
    #[serde(default)]
    vocab_file: Option<PathBuf>,
    #[serde(default)]
    vocab_weight: Option<i64>,
    #[serde(default, alias = "auto_vocab_weight")]
    oracle_vocab_weight: Option<i64>,
    #[serde(default)]
    vocabulary_id: Option<String>,
    #[serde(default)]
    intermediate_results: Option<bool>,
    #[serde(default)]
    polish: Option<bool>,
    #[serde(default)]
    semantic_punctuation: Option<bool>,
    #[serde(default)]
    max_sentence_silence_ms: Option<u64>,
    #[serde(default)]
    speech_noise_threshold: Option<f64>,
    #[serde(default)]
    multi_threshold_mode: Option<bool>,
    #[serde(default)]
    field_mode: Option<String>,
    #[serde(default)]
    agc: bool,
    #[serde(default)]
    opus: bool,
    #[serde(default)]
    extra_options: Value,
}

fn default_provider() -> String {
    "aliyun".to_owned()
}

fn default_lang() -> String {
    "zh".to_owned()
}

fn default_model_for(provider: &str, mode: EvalMode) -> &'static str {
    match (provider, mode) {
        ("aliyun", EvalMode::Batch) => "qwen-audio-3.1-asr-flash",
        ("aliyun", EvalMode::Streaming) => "qwen-audio-3.1-asr-flash-streaming",
        ("aliyun", EvalMode::Message) => "qwen-audio-3.1-asr-flash-message",
        ("volcengine", EvalMode::Streaming | EvalMode::Message) => "seed-asr-realtime-2.0",
        ("soniox", EvalMode::Streaming | EvalMode::Message) => "stt-rt-v5",
        ("deepgram", EvalMode::Streaming | EvalMode::Message) => "nova-3",
        ("elevenlabs", EvalMode::Streaming | EvalMode::Message) => "scribe-v2-realtime",
        _ => "qwen-audio-3.1-asr-flash",
    }
}

fn load_vocab_file(path: &Path) -> Result<BTreeMap<String, i64>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read vocab file {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid vocab JSON {}: {e}", path.display()))
}

fn repo_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("server/Cargo.toml").is_file() {
        return cwd;
    }
    if cwd.ends_with("tools/asr-eval")
        && let Some(root) = cwd.parent().and_then(Path::parent)
    {
        return root.to_path_buf();
    }
    cwd
}

fn resolve_path(root: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() || p.exists() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let cli = Cli::parse();
    let root = repo_root();
    load_env_defaults(&root);

    match cli.command {
        Commands::Init { dir } => cmd_init(&resolve_path(&root, &dir)),
        Commands::Record {
            script,
            datasets,
            scenarios,
            ids,
            device,
            mic,
            backend,
            speaker,
            agc,
        } => {
            cmd_record(
                &resolve_path(&root, &script),
                &resolve_path(&root, &datasets),
                scenarios,
                ids,
                device,
                mic,
                backend,
                speaker,
                agc,
            )
            .await
        }
        Commands::Import {
            platform,
            input,
            script,
            datasets,
            id,
            order_ids,
            reference,
            scenario,
            device,
            mic,
            backend,
            os_version,
            speaker,
        } => cmd_import(
            &Platform::parse(&platform)?,
            &resolve_path(&root, &input),
            &resolve_path(&root, &script),
            &resolve_path(&root, &datasets),
            id,
            order_ids,
            reference,
            scenario,
            device,
            mic,
            backend,
            os_version,
            speaker,
        ),
        Commands::Synth {
            script,
            datasets,
            limit,
            voice,
        } => cmd_synth(
            &resolve_path(&root, &script),
            &resolve_path(&root, &datasets),
            limit,
            &voice,
        ),
        Commands::Inspect { dataset, platform } => {
            let filter = platform.as_deref().map(Platform::parse).transpose()?;
            cmd_inspect(&resolve_path(&root, &dataset), filter.as_ref())
        }
        Commands::Run {
            dataset,
            platform,
            mode,
            provider,
            model,
            language,
            vocab_file,
            vocab_weight,
            oracle_vocab_weight,
            vocabulary_id,
            use_context,
            context_script,
            intermediate_results,
            polish,
            semantic_punctuation,
            max_sentence_silence_ms,
            speech_noise_threshold,
            multi_threshold_mode,
            field_mode,
            options,
            agc,
            opus,
            pacing,
            repeat,
            semantic_judge,
            mock,
            trace_events,
            name,
            out_dir,
        } => {
            let filter = platform.as_deref().map(Platform::parse).transpose()?;
            let mode = EvalMode::parse(&mode)?;
            let model = model.unwrap_or_else(|| default_model_for(&provider, mode).to_owned());
            let extra_options = match options {
                Some(raw) => serde_json::from_str::<Value>(&raw)
                    .map_err(|e| format!("invalid --options JSON: {e}"))?,
                None => Value::Null,
            };
            let global_context = if use_context {
                let sp = resolve_path(&root, &context_script);
                if sp.is_file() {
                    load_script(&sp)?.default_context
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            let vocabulary = match vocab_file {
                Some(vf) => load_vocab_file(&resolve_path(&root, &vf))?,
                None => BTreeMap::new(),
            };
            let cfg = RunConfig {
                provider,
                model,
                mode,
                language,
                preprocess: PreprocessOptions {
                    agc,
                    opus_roundtrip: opus,
                },
                use_context,
                global_context,
                asr_options: AsrRequestOptions {
                    vocabulary,
                    vocab_weight,
                    oracle_vocab_weight,
                    vocabulary_id,
                    intermediate_results,
                    polish,
                    semantic_punctuation,
                    max_sentence_silence_ms,
                    speech_noise_threshold,
                    multi_threshold_mode,
                    field_mode,
                },
                extra_options,
                pacing,
                repeat: repeat.max(1),
                semantic_judge,
                mock,
                trace_events,
            };
            let _ = cmd_run(
                &resolve_path(&root, &dataset),
                filter.as_ref(),
                cfg,
                name,
                &resolve_path(&root, &out_dir),
            )
            .await?;
            Ok(())
        }
        Commands::Suite {
            suite_file,
            dataset,
            platform,
            groups,
            context_script,
            vocab_file,
            pacing,
            repeat,
            semantic_judge,
            mock,
            name,
            out_dir,
        } => {
            let filter = platform.as_deref().map(Platform::parse).transpose()?;
            cmd_suite(
                &root,
                &resolve_path(&root, &suite_file),
                &resolve_path(&root, &dataset),
                filter.as_ref(),
                groups,
                &resolve_path(&root, &context_script),
                vocab_file.map(|p| resolve_path(&root, &p)).as_deref(),
                pacing,
                repeat.max(1),
                semantic_judge,
                mock,
                name,
                &resolve_path(&root, &out_dir),
            )
            .await
        }
        Commands::Compare {
            baseline,
            candidate,
            out,
        } => cmd_compare(
            &resolve_path(&root, &baseline),
            &resolve_path(&root, &candidate),
            out.map(|p| resolve_path(&root, &p)).as_deref(),
        ),
    }
}

fn cmd_init(base_dir: &Path) -> Result<(), String> {
    for sub in [
        "datasets/ios/audio",
        "datasets/macos/audio",
        "datasets/android/audio",
        "runs",
    ] {
        std::fs::create_dir_all(base_dir.join(sub))
            .map_err(|e| format!("failed to create {sub}: {e}"))?;
    }
    println!(
        "Initialized ASR evaluation workspace at {}",
        base_dir.display()
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn cmd_record(
    script_path: &Path,
    datasets_root: &Path,
    scenarios: Option<String>,
    ids: Option<String>,
    device: String,
    mic: String,
    backend: String,
    speaker: String,
    agc: bool,
) -> Result<(), String> {
    let script = load_script(script_path)?;
    let scenario_filter: Option<Vec<String>> = scenarios.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect()
    });
    let id_filter: Option<Vec<String>> = ids.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect()
    });

    let items: Vec<_> = script
        .items
        .into_iter()
        .filter(|it| {
            scenario_filter
                .as_ref()
                .is_none_or(|f| f.iter().any(|s| s == &it.scenario))
                && id_filter
                    .as_ref()
                    .is_none_or(|f| f.iter().any(|i| i == &it.id))
        })
        .collect();

    if items.is_empty() {
        return Err("no script items matched the provided filters".to_owned());
    }

    let mac_dir = datasets_root.join("macos");
    let audio_dir = mac_dir.join("audio");
    std::fs::create_dir_all(&audio_dir)
        .map_err(|e| format!("failed to create {}: {e}", audio_dir.display()))?;
    let manifest_path = mac_dir.join("manifest.jsonl");

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();

    println!(
        "=== Interactive macOS Recording ({} items, backend={}, agc={}) ===",
        items.len(),
        backend,
        agc
    );
    println!("Commands at prompt: [Enter]=start recording, s=skip, q=quit\n");

    for (idx, item) in items.iter().enumerate() {
        loop {
            println!(
                "[{}/{}] id={}  scenario={}",
                idx + 1,
                items.len(),
                item.id,
                item.scenario
            );
            if !item.instruction.is_empty() {
                println!("  指引: {}", item.instruction);
            }
            println!("  请朗读: 「{}」", item.reference);
            print!("  按 Enter 开始录音 (s 跳过 / q 退出): ");
            let _ = io::stdout().flush();

            line.clear();
            reader
                .read_line(&mut line)
                .map_err(|e| format!("stdin read error: {e}"))?;
            match line.trim().to_ascii_lowercase().as_str() {
                "q" | "quit" => return Ok(()),
                "s" | "skip" => {
                    println!("  已跳过。\n");
                    break;
                }
                _ => {}
            }

            let rec = if agc {
                capture::start_with_agc(|| true, None, AgcConfig::default()).await
            } else {
                capture::start_with_pcm(|| true, None).await
            }
            .map_err(|e| format!("microphone capture failed: {e}"))?;

            print!("  🔴 录音中... 说完按 Enter 结束: ");
            let _ = io::stdout().flush();
            line.clear();
            reader
                .read_line(&mut line)
                .map_err(|e| format!("stdin read error: {e}"))?;

            let wav = rec
                .stop()
                .await
                .map_err(|e| format!("stop recording failed: {e}"))?;
            let samples = audio::read_pcm16_from_wav(&wav)?;
            let metrics = inspect_audio(&samples);
            println!(
                "  ✅ 已录制 {:.2}s | active_rms={} dBFS | snr={} dB | lead={}ms | warnings={:?}",
                metrics.duration_ms as f64 / 1000.0,
                metrics
                    .active_rms_dbfs
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_else(|| "-".into()),
                metrics
                    .est_snr_db
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_else(|| "-".into()),
                metrics
                    .leading_silence_ms
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".into()),
                metrics.warnings,
            );

            print!("  保存此条？[Enter]=保存 / r=重录 / s=丢弃跳过: ");
            let _ = io::stdout().flush();
            line.clear();
            reader
                .read_line(&mut line)
                .map_err(|e| format!("stdin read error: {e}"))?;
            match line.trim().to_ascii_lowercase().as_str() {
                "r" | "retry" => {
                    println!("  重新录制...\n");
                    continue;
                }
                "s" | "skip" => {
                    println!("  已丢弃。\n");
                    break;
                }
                _ => {
                    let rel_audio = format!("audio/{}.wav", item.id);
                    let dst = mac_dir.join(&rel_audio);
                    std::fs::write(&dst, wav.as_slice())
                        .map_err(|e| format!("failed to write {}: {e}", dst.display()))?;
                    let entry = SampleEntry {
                        id: item.id.clone(),
                        platform: Platform::Macos,
                        audio_path: rel_audio,
                        reference: item.reference.clone(),
                        scenario: item.scenario.clone(),
                        device: device.clone(),
                        mic: mic.clone(),
                        capture_backend: if agc {
                            format!("{backend}+agc")
                        } else {
                            backend.clone()
                        },
                        os_version: macos_version(),
                        speaker: speaker.clone(),
                        keywords: item.keywords.clone(),
                        context: Vec::new(),
                        notes: item.instruction.clone(),
                        recorded_at: Utc::now().to_rfc3339(),
                    };
                    upsert_manifest_entry(&manifest_path, entry)?;
                    println!("  已写入 {}\n", manifest_path.display());
                    break;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_import(
    platform: &Platform,
    input: &Path,
    script_path: &Path,
    datasets_root: &Path,
    explicit_id: Option<String>,
    order_ids: Option<String>,
    explicit_ref: Option<String>,
    explicit_scenario: Option<String>,
    device: String,
    mic: String,
    backend: String,
    os_version: String,
    speaker: String,
) -> Result<(), String> {
    let script_map: HashMap<String, manifest::ScriptItem> = if script_path.is_file() {
        load_script(script_path)?
            .items
            .into_iter()
            .map(|it| (it.id.clone(), it))
            .collect()
    } else {
        HashMap::new()
    };

    let mut files = Vec::new();
    if input.is_file() {
        files.push(input.to_path_buf());
    } else if input.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(input)
            .map_err(|e| format!("failed to read {}: {e}", input.display()))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "wav" | "m4a" | "caf" | "aac" | "mp3" | "ogg" | "opus" | "flac"
                        )
                    })
            })
            .collect();
        entries.sort();
        files.extend(entries);
    } else {
        return Err(format!("input path does not exist: {}", input.display()));
    }

    if files.is_empty() {
        return Err(format!(
            "no supported audio files found in {}",
            input.display()
        ));
    }

    let ordered_id_list: Option<Vec<String>> = order_ids.map(|raw| {
        raw.split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    });

    if let Some(ref ids) = ordered_id_list {
        files.sort_by_key(|p| {
            let ts = std::fs::metadata(p)
                .ok()
                .and_then(|m| m.created().or_else(|_| m.modified()).ok());
            (ts, p.file_name().map(|n| n.to_os_string()))
        });
        if files.len() != ids.len() {
            return Err(format!(
                "file count ({}) does not match --order-ids count ({})",
                files.len(),
                ids.len()
            ));
        }
    }

    let plat_dir = datasets_root.join(platform.as_str());
    let audio_dir = plat_dir.join("audio");
    std::fs::create_dir_all(&audio_dir)
        .map_err(|e| format!("failed to create {}: {e}", audio_dir.display()))?;
    let manifest_path = plat_dir.join("manifest.jsonl");

    let mut imported = 0usize;
    for (idx, file) in files.iter().enumerate() {
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("invalid file name: {}", file.display()))?
            .to_owned();
        let sample_id = if let Some(ref ids) = ordered_id_list {
            ids[idx].clone()
        } else if explicit_id.is_some() && input.is_file() {
            explicit_id.clone().unwrap()
        } else {
            stem
        };
        let matched = script_map.get(&sample_id);
        let reference = explicit_ref
            .clone()
            .or_else(|| matched.map(|m| m.reference.clone()))
            .ok_or_else(|| {
                format!(
                    "no reference text for '{sample_id}' (name file `<script_id>.m4a` or pass --reference)"
                )
            })?;
        let scenario = explicit_scenario
            .clone()
            .or_else(|| matched.map(|m| m.scenario.clone()))
            .unwrap_or_else(|| "general".to_owned());
        let keywords = matched.map(|m| m.keywords.clone()).unwrap_or_default();

        let rel_audio = format!("audio/{sample_id}.wav");
        let dst = plat_dir.join(&rel_audio);
        transcode_to_wav16k(file, &dst)?;
        let loaded = load_audio(&dst)?;
        let metrics = inspect_audio(&loaded.samples);

        let entry = SampleEntry {
            id: sample_id.clone(),
            platform: platform.clone(),
            audio_path: rel_audio,
            reference,
            scenario: scenario.clone(),
            device: device.clone(),
            mic: mic.clone(),
            capture_backend: backend.clone(),
            os_version: os_version.clone(),
            speaker: speaker.clone(),
            keywords,
            context: Vec::new(),
            notes: format!(
                "imported from {}",
                file.file_name().unwrap_or_default().to_string_lossy()
            ),
            recorded_at: Utc::now().to_rfc3339(),
        };
        upsert_manifest_entry(&manifest_path, entry)?;
        println!(
            "Imported [{platform}] {sample_id} ({scenario}) -> {:.2}s, active_rms={:.1} dBFS, warnings={:?}",
            metrics.duration_ms as f64 / 1000.0,
            metrics.active_rms_dbfs.unwrap_or(metrics.rms_dbfs),
            metrics.warnings
        );
        imported += 1;
    }

    println!(
        "\nImported {imported} file(s) into {}",
        manifest_path.display()
    );
    Ok(())
}

fn cmd_synth(
    script_path: &Path,
    datasets_root: &Path,
    limit: usize,
    voice: &str,
) -> Result<(), String> {
    let script = load_script(script_path)?;
    let synth_dir = datasets_root.join("synthetic");
    let audio_dir = synth_dir.join("audio");
    std::fs::create_dir_all(&audio_dir)
        .map_err(|e| format!("failed to create {}: {e}", audio_dir.display()))?;
    let manifest_path = synth_dir.join("manifest.jsonl");

    let items: Vec<_> = if limit == 0 {
        script.items
    } else {
        script.items.into_iter().take(limit).collect()
    };

    for item in items {
        let rel_audio = format!("audio/{}.wav", item.id);
        let dst = synth_dir.join(&rel_audio);
        let status = Command::new("say")
            .args([
                "-v",
                voice,
                "--file-format=WAVE",
                "--data-format=LEI16@16000",
                "-o",
            ])
            .arg(&dst)
            .arg(&item.reference)
            .status()
            .map_err(|e| format!("failed to run macOS `say`: {e}"))?;
        if !status.success() {
            return Err(format!("macOS `say -v {voice}` failed for {}", item.id));
        }
        let loaded = load_audio(&dst)?;
        let metrics = inspect_audio(&loaded.samples);
        let entry = SampleEntry {
            id: item.id.clone(),
            platform: Platform::Synthetic,
            audio_path: rel_audio,
            reference: item.reference,
            scenario: item.scenario.clone(),
            device: "macos-say-tts".to_owned(),
            mic: "synthetic".to_owned(),
            capture_backend: format!("tts_say_{voice}"),
            os_version: macos_version(),
            speaker: voice.to_owned(),
            keywords: item.keywords,
            context: Vec::new(),
            notes: "synthetic smoke sample (do not mix with real ios/macos baselines)".to_owned(),
            recorded_at: Utc::now().to_rfc3339(),
        };
        upsert_manifest_entry(&manifest_path, entry)?;
        println!(
            "Synthesized [synthetic] {} ({}) -> {:.2}s, active_rms={:.1} dBFS",
            item.id,
            item.scenario,
            metrics.duration_ms as f64 / 1000.0,
            metrics.active_rms_dbfs.unwrap_or(metrics.rms_dbfs),
        );
    }

    println!("\nSynthetic manifest ready: {}", manifest_path.display());
    Ok(())
}

fn cmd_inspect(dataset: &Path, filter: Option<&Platform>) -> Result<(), String> {
    let items = load_dataset(dataset, filter)?;
    if items.is_empty() {
        return Err("dataset contains zero matching samples".to_owned());
    }
    println!(
        "{:<10} {:<16} {:<15} {:>7} {:>9} {:>8} {:>7} {:>7}  Warnings",
        "Platform", "ID", "Scenario", "Dur(s)", "Act dBFS", "SNR dB", "Lead", "Trail"
    );
    println!("{}", "-".repeat(104));

    let mut warn_count = 0usize;
    for (manifest_path, entry) in &items {
        let p = resolve_audio_path(manifest_path, &entry.audio_path);
        match load_audio(&p) {
            Ok(loaded) => {
                let m = inspect_audio(&loaded.samples);
                if !m.warnings.is_empty() {
                    warn_count += 1;
                }
                println!(
                    "{:<10} {:<16} {:<15} {:>7.2} {:>9} {:>8} {:>5}ms {:>5}ms  {}",
                    entry.platform.as_str(),
                    entry.id,
                    entry.scenario,
                    m.duration_ms as f64 / 1000.0,
                    m.active_rms_dbfs
                        .map(|v| format!("{v:.1}"))
                        .unwrap_or_else(|| "-".into()),
                    m.est_snr_db
                        .map(|v| format!("{v:.1}"))
                        .unwrap_or_else(|| "-".into()),
                    m.leading_silence_ms.unwrap_or(0),
                    m.trailing_silence_ms.unwrap_or(0),
                    m.warnings.join(", "),
                );
            }
            Err(err) => {
                warn_count += 1;
                println!(
                    "{:<10} {:<16} {:<15} {:>7} {:>9} {:>8} {:>7} {:>7}  LOAD_ERROR: {}",
                    entry.platform.as_str(),
                    entry.id,
                    entry.scenario,
                    "-",
                    "-",
                    "-",
                    "-",
                    "-",
                    err
                );
            }
        }
    }
    println!(
        "\nInspected {} sample(s); {} sample(s) with acoustic warnings.",
        items.len(),
        warn_count
    );
    Ok(())
}

async fn cmd_run(
    dataset: &Path,
    filter: Option<&Platform>,
    cfg: RunConfig,
    name: Option<String>,
    out_dir: &Path,
) -> Result<report::RunReport, String> {
    let items = load_dataset(dataset, filter)?;
    if items.is_empty() {
        return Err("dataset contains zero matching samples".to_owned());
    }

    let engine = if cfg.mock {
        None
    } else {
        Some(build_engine(&cfg)?)
    };
    let judge = if cfg.semantic_judge && !cfg.mock {
        Some(SemanticJudge::from_env()?)
    } else {
        None
    };

    let run_id = name.unwrap_or_else(|| {
        format!(
            "{}-{}-{}",
            Utc::now().format("%Y%m%d-%H%M%S"),
            cfg.mode.as_str(),
            cfg.model.replace('/', "_")
        )
    });

    let repeat = cfg.repeat.max(1);
    let total_evals = items.len() * repeat;
    let oracle_tag = if cfg.has_oracle_leakage() {
        " [ORACLE UPPER-BOUND]"
    } else {
        ""
    };
    println!(
        "Running ASR eval `{}`{} on {} sample(s) x {} repeat(s) [{}/{} ({}), lang={}, pacing={:.2}x, ctx={}, static_vocab={}@{:?}, oracle_w={:?}, inter={:?}, polish={:?}, agc={}]...",
        run_id,
        oracle_tag,
        items.len(),
        repeat,
        cfg.provider,
        cfg.model,
        cfg.mode.as_str(),
        cfg.language,
        cfg.pacing,
        cfg.use_context,
        cfg.asr_options.vocabulary.len(),
        cfg.asr_options.vocab_weight,
        cfg.asr_options.oracle_vocab_weight,
        cfg.asr_options.intermediate_results,
        cfg.asr_options.polish,
        cfg.preprocess.agc,
    );

    let mut results = Vec::with_capacity(total_evals);
    let mut progress = 0usize;
    for run_index in 1..=repeat {
        for (manifest_path, entry) in &items {
            progress += 1;
            let res = evaluate_sample(
                engine.as_ref(),
                judge.as_ref(),
                &cfg,
                manifest_path,
                entry,
                run_index,
            )
            .await;
            let rep_tag = if repeat > 1 {
                format!(" r{run_index}")
            } else {
                String::new()
            };
            if let Some(err) = &res.error {
                println!(
                    "  [{}/{}] [{}] {}{} -> ERROR: {}",
                    progress, total_evals, entry.platform, entry.id, rep_tag, err
                );
            } else if let Some(t) = &res.text {
                let sem = res
                    .semantic
                    .as_ref()
                    .map(|s| format!(" SEM={:.1}%", s.score * 100.0))
                    .unwrap_or_default();
                let tail = res
                    .streaming
                    .as_ref()
                    .and_then(|s| s.finalize_ms)
                    .map(|ms| format!(" fin={ms}ms"))
                    .unwrap_or_default();
                let fp = if t.distractor_false_positives > 0 {
                    format!(" FP={}", t.distractor_false_positives)
                } else {
                    String::new()
                };
                println!(
                    "  [{}/{}] [{}] {}{} -> CER={:.2}% MER={:.2}%{}{}{} ({}ms) | {}",
                    progress,
                    total_evals,
                    entry.platform,
                    entry.id,
                    rep_tag,
                    t.cer * 100.0,
                    t.mer * 100.0,
                    sem,
                    fp,
                    tail,
                    res.latency_ms,
                    t.diff_preview
                );
            }
            results.push(res);
        }
    }

    let report = build_report(run_id.clone(), dataset.display().to_string(), cfg, results);
    print_terminal_summary(&report);

    let run_dir = out_dir.join(&run_id);
    std::fs::create_dir_all(&run_dir)
        .map_err(|e| format!("failed to create {}: {e}", run_dir.display()))?;

    let write_file = |name: &str, body: String| -> Result<PathBuf, String> {
        let p = run_dir.join(name);
        std::fs::write(&p, body).map_err(|e| format!("failed to write {}: {e}", p.display()))?;
        Ok(p)
    };

    let json_path = write_file(
        "run.json",
        serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize run report: {e}"))?,
    )?;
    let md_path = write_file("report.md", render_markdown(&report))?;
    let cfg_path = write_file(
        "experiment-config.json",
        serde_json::to_string_pretty(&report.config.sanitized())
            .map_err(|e| format!("failed to serialize sanitized config: {e}"))?,
    )?;
    let pub_json_path = write_file(
        "public-summary.json",
        serde_json::to_string_pretty(&report.to_public())
            .map_err(|e| format!("failed to serialize public summary: {e}"))?,
    )?;
    let pub_md_path = write_file("public-report.md", render_public_markdown(&report))?;

    println!("\nSaved run artifacts:");
    println!("  - Private JSON:      {}", json_path.display());
    println!("  - Private Markdown:  {}", md_path.display());
    println!("  - Repro Config:      {}", cfg_path.display());
    println!("  - Public JSON:       {}", pub_json_path.display());
    println!("  - Public Markdown:   {}", pub_md_path.display());
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
async fn cmd_suite(
    root: &Path,
    suite_path: &Path,
    dataset: &Path,
    filter: Option<&Platform>,
    groups_arg: Option<String>,
    context_script: &Path,
    vocab_file: Option<&Path>,
    pacing: f64,
    repeat: usize,
    semantic_judge: bool,
    mock: bool,
    name: Option<String>,
    out_dir: &Path,
) -> Result<(), String> {
    let raw = std::fs::read_to_string(suite_path)
        .map_err(|e| format!("failed to read suite {}: {e}", suite_path.display()))?;
    let suite: SuiteFile = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid suite JSON {}: {e}", suite_path.display()))?;

    let group_filter: Option<Vec<String>> = groups_arg.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect()
    });
    let selected: Vec<SuiteGroupSpec> = suite
        .groups
        .into_iter()
        .filter(|g| {
            group_filter
                .as_ref()
                .is_none_or(|f| f.iter().any(|x| x == &g.name))
        })
        .collect();
    if selected.is_empty() {
        return Err("no suite groups matched --groups filter".to_owned());
    }

    let default_context = if context_script.is_file() {
        load_script(context_script)?.default_context
    } else {
        Vec::new()
    };
    let inline_vocab = match vocab_file {
        Some(vf) => load_vocab_file(vf)?,
        None => BTreeMap::new(),
    };

    let suite_id =
        name.unwrap_or_else(|| format!("{}-{}", Utc::now().format("%Y%m%d-%H%M%S"), suite.name));
    let suite_dir = out_dir.join(&suite_id);
    std::fs::create_dir_all(&suite_dir)
        .map_err(|e| format!("failed to create {}: {e}", suite_dir.display()))?;

    let mut group_reports: Vec<(String, String, report::RunReport)> = Vec::new();
    for spec in selected {
        let mode = EvalMode::parse(&spec.mode)?;
        let model = spec
            .model
            .clone()
            .unwrap_or_else(|| default_model_for(&spec.provider, mode).to_owned());
        // Never contaminate no-vocab control groups with CLI `--vocab-file`: only apply
        // `--vocab-file` as an override on groups that explicitly declare `vocab_file`.
        let group_vocab = if let Some(ref spec_vf) = spec.vocab_file {
            if !inline_vocab.is_empty() {
                inline_vocab.clone()
            } else {
                load_vocab_file(&resolve_path(root, spec_vf))?
            }
        } else {
            BTreeMap::new()
        };
        let cfg = RunConfig {
            provider: spec.provider.clone(),
            model,
            mode,
            language: spec.language.clone(),
            preprocess: PreprocessOptions {
                agc: spec.agc,
                opus_roundtrip: spec.opus,
            },
            use_context: spec.use_context,
            global_context: if spec.use_context {
                default_context.clone()
            } else {
                Vec::new()
            },
            asr_options: AsrRequestOptions {
                vocabulary: group_vocab,
                vocab_weight: spec.vocab_weight,
                oracle_vocab_weight: spec.oracle_vocab_weight,
                vocabulary_id: spec.vocabulary_id.clone(),
                intermediate_results: spec.intermediate_results,
                polish: spec.polish,
                semantic_punctuation: spec.semantic_punctuation,
                max_sentence_silence_ms: spec.max_sentence_silence_ms,
                speech_noise_threshold: spec.speech_noise_threshold,
                multi_threshold_mode: spec.multi_threshold_mode,
                field_mode: spec.field_mode.clone(),
            },
            extra_options: spec.extra_options.clone(),
            pacing,
            repeat: repeat.max(1),
            semantic_judge,
            mock,
            trace_events: false,
        };
        let rep = cmd_run(dataset, filter, cfg, Some(spec.name.clone()), &suite_dir).await?;
        group_reports.push((spec.name, spec.description, rep));
    }

    let public_summary = SuitePublicSummary {
        suite_id: suite_id.clone(),
        suite_name: suite.name,
        created_at: Utc::now().to_rfc3339(),
        baseline_group: suite.baseline_group.clone(),
        groups: group_reports
            .iter()
            .map(|(g, desc, rep)| SuiteGroupPublicSummary {
                group: g.clone(),
                description: desc.clone(),
                report: rep.to_public(),
            })
            .collect(),
    };

    let pub_md = render_suite_public_markdown(&public_summary);
    let pub_md_path = suite_dir.join("suite-public-report.md");
    let pub_json_path = suite_dir.join("suite-public-summary.json");
    std::fs::write(&pub_md_path, &pub_md)
        .map_err(|e| format!("failed to write {}: {e}", pub_md_path.display()))?;
    std::fs::write(
        &pub_json_path,
        serde_json::to_string_pretty(&public_summary)
            .map_err(|e| format!("failed to serialize suite summary: {e}"))?,
    )
    .map_err(|e| format!("failed to write {}: {e}", pub_json_path.display()))?;

    // Also emit pairwise private diffs against baseline_group when present.
    if let Some(ref base_name) = suite.baseline_group
        && let Some((_, _, base_rep)) = group_reports.iter().find(|(g, _, _)| g == base_name)
    {
        for (g, _, cand_rep) in &group_reports {
            if g == base_name {
                continue;
            }
            let diff_md = render_comparison_markdown(base_rep, cand_rep);
            let _ = std::fs::write(
                suite_dir.join(format!("diff-{base_name}-vs-{g}.md")),
                diff_md,
            );
        }
    }

    println!("\n{pub_md}");
    println!("Saved suite public summary:");
    println!("  - Public Markdown: {}", pub_md_path.display());
    println!("  - Public JSON:     {}", pub_json_path.display());
    Ok(())
}

fn cmd_compare(base_path: &Path, cand_path: &Path, out: Option<&Path>) -> Result<(), String> {
    let base: report::RunReport = serde_json::from_str(
        &std::fs::read_to_string(base_path)
            .map_err(|e| format!("failed to read {}: {e}", base_path.display()))?,
    )
    .map_err(|e| format!("invalid baseline JSON {}: {e}", base_path.display()))?;

    let cand: report::RunReport = serde_json::from_str(
        &std::fs::read_to_string(cand_path)
            .map_err(|e| format!("failed to read {}: {e}", cand_path.display()))?,
    )
    .map_err(|e| format!("invalid candidate JSON {}: {e}", cand_path.display()))?;

    let md = render_comparison_markdown(&base, &cand);
    println!("{md}");
    if let Some(out_path) = out {
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        std::fs::write(out_path, &md)
            .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
        println!("Saved comparison report to {}", out_path.display());
    }
    Ok(())
}

fn macos_version() -> String {
    Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| format!("macOS {}", String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_in_suite_and_history_vocab_enforce_anti_leakage_invariants() {
        let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir
            .parent()
            .and_then(Path::parent)
            .expect("tools/asr-eval sits two levels under repo root");

        let script = load_script(&crate_dir.join("prompts/starter-script-zh.json")).unwrap();
        let vocab = load_vocab_file(&crate_dir.join("prompts/history-vocab-50.json")).unwrap();
        assert_eq!(vocab.len(), 50, "simulated history vocab must hold 50 terms");

        // Ensure history vocab covers some recurring terms while holding out unseen OOV proper nouns.
        let vocab_lower: std::collections::HashSet<String> =
            vocab.keys().map(|k| k.to_ascii_lowercase()).collect();
        let mut in_vocab = 0usize;
        let mut oov = 0usize;
        for item in &script.items {
            for kw in &item.keywords {
                if vocab_lower.contains(&kw.to_ascii_lowercase()) {
                    in_vocab += 1;
                } else {
                    oov += 1;
                }
            }
        }
        assert!(in_vocab >= 8, "expected recurring in-vocab terms, got {in_vocab}");
        assert!(oov >= 30, "expected substantial unseen OOV holdout, got {oov}");

        let suite_raw =
            std::fs::read_to_string(crate_dir.join("prompts/suite-qwen31-matrix.json")).unwrap();
        let suite: SuiteFile = serde_json::from_str(&suite_raw).unwrap();
        assert!(
            suite
                .groups
                .iter()
                .any(|g| g.name == "message_intermediate_polish"
                    && g.vocab_file.is_none()
                    && g.oracle_vocab_weight.is_none()
                    && !g.use_context
                    && g.polish == Some(true)),
            "suite must include clean single-variable polish ablation without vocab/context"
        );
        for g in &suite.groups {
            if g.oracle_vocab_weight.is_some() {
                assert!(
                    g.name.starts_with("oracle_"),
                    "oracle group '{}' must be explicitly prefixed with `oracle_`",
                    g.name
                );
            }
            if let Some(ref vf) = g.vocab_file {
                assert!(
                    resolve_path(root, vf).is_file(),
                    "group '{}' references missing vocab_file {}",
                    g.name,
                    vf.display()
                );
            }
        }
    }
}
