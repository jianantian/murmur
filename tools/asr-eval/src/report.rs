use crate::metrics::{EditCounts, percentile_u64};
use crate::runner::{RunConfig, SampleResult, SanitizedRunConfig};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SummaryStats {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub empty_transcripts: usize,
    pub micro_cer: f64,
    pub macro_cer: f64,
    pub micro_mer: f64,
    pub raw_cer: f64,
    pub avg_punct_delta: f64,
    pub exact_match_rate: f64,
    pub keyword_hits: usize,
    pub keyword_total: usize,
    pub keyword_recall: Option<f64>,
    #[serde(default)]
    pub in_vocab_keyword_hits: usize,
    #[serde(default)]
    pub in_vocab_keyword_total: usize,
    #[serde(default)]
    pub in_vocab_keyword_recall: Option<f64>,
    #[serde(default)]
    pub oov_keyword_hits: usize,
    #[serde(default)]
    pub oov_keyword_total: usize,
    #[serde(default)]
    pub oov_keyword_recall: Option<f64>,
    #[serde(default)]
    pub distractor_false_positives: usize,
    #[serde(default)]
    pub distractor_fp_samples: usize,
    #[serde(default)]
    pub avg_semantic_fidelity: Option<f64>,
    #[serde(default)]
    pub meaning_preserved_rate: Option<f64>,
    #[serde(default)]
    pub semantic_scorer: String,
    pub head_drop_rate: f64,
    pub tail_drop_rate: f64,
    pub cer_counts: EditCounts,
    pub mer_counts: EditCounts,
    pub avg_duration_ms: f64,
    pub avg_active_rms_dbfs: Option<f64>,
    pub avg_snr_db: Option<f64>,
    pub acoustic_warning_samples: usize,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    #[serde(default)]
    pub latency_max_ms: Option<u64>,
    #[serde(default = "default_true")]
    pub ttft_applicable: bool,
    pub ttft_p50_ms: Option<u64>,
    pub ttft_p95_ms: Option<u64>,
    #[serde(default)]
    pub ttft_max_ms: Option<u64>,
    pub finalize_p50_ms: Option<u64>,
    pub finalize_p95_ms: Option<u64>,
    #[serde(default)]
    pub finalize_max_ms: Option<u64>,
    /// Sanitized scenario label and duration of the slowest tail finalize outlier (no sample ID/text).
    #[serde(default)]
    pub worst_finalize_scenario: Option<String>,
    pub avg_revision_rate: Option<f64>,
    #[serde(default)]
    pub total_segment_id_drifts: usize,
    #[serde(default)]
    pub draft_residue_samples: usize,
    #[serde(default)]
    pub uncommitted_draft_samples: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunReport {
    pub run_id: String,
    pub created_at: String,
    pub dataset_path: String,
    pub config: RunConfig,
    pub overall: SummaryStats,
    pub by_platform: BTreeMap<String, SummaryStats>,
    pub by_platform_scenario: BTreeMap<String, SummaryStats>,
    pub by_platform_backend: BTreeMap<String, SummaryStats>,
    pub results: Vec<SampleResult>,
}

/// Strictly sanitized public report structure: contains ZERO audio paths, ZERO transcripts,
/// ZERO diff snippets, ZERO private vocabulary terms, and ZERO private context prompts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublicRunReport {
    pub run_id: String,
    pub created_at: String,
    pub config: SanitizedRunConfig,
    pub overall: SummaryStats,
    pub by_platform: BTreeMap<String, SummaryStats>,
    pub by_platform_scenario: BTreeMap<String, SummaryStats>,
    pub by_platform_backend: BTreeMap<String, SummaryStats>,
}

impl RunReport {
    pub fn to_public(&self) -> PublicRunReport {
        PublicRunReport {
            run_id: self.run_id.clone(),
            created_at: self.created_at.clone(),
            config: self.config.sanitized(),
            overall: self.overall.clone(),
            by_platform: self.by_platform.clone(),
            by_platform_scenario: self.by_platform_scenario.clone(),
            by_platform_backend: self.by_platform_backend.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SuiteGroupPublicSummary {
    pub group: String,
    pub description: String,
    pub report: PublicRunReport,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SuitePublicSummary {
    pub suite_id: String,
    pub suite_name: String,
    pub created_at: String,
    pub baseline_group: Option<String>,
    pub groups: Vec<SuiteGroupPublicSummary>,
}

pub fn summarize(results: &[&SampleResult], ttft_applicable: bool) -> SummaryStats {
    let mut stats = SummaryStats {
        total: results.len(),
        ttft_applicable,
        ..Default::default()
    };
    if results.is_empty() {
        return stats;
    }

    let mut cer_sum = 0.0;
    let mut raw_cer_sum = 0.0;
    let mut punct_sum = 0.0;
    let mut exact_matches = 0usize;
    let mut head_drops = 0usize;
    let mut tail_drops = 0usize;

    let mut sem_sum = 0.0;
    let mut sem_preserved = 0usize;
    let mut sem_cnt = 0usize;

    let mut dur_sum = 0.0;
    let mut dur_cnt = 0usize;
    let mut rms_sum = 0.0;
    let mut rms_cnt = 0usize;
    let mut snr_sum = 0.0;
    let mut snr_cnt = 0usize;

    let mut latencies = Vec::new();
    let mut ttfts = Vec::new();
    let mut finalizes = Vec::new();
    let mut worst_finalize: Option<(u64, String)> = None;
    let mut rev_sum = 0.0;
    let mut rev_cnt = 0usize;

    for r in results {
        if let Some(a) = &r.acoustic {
            dur_sum += a.duration_ms as f64;
            dur_cnt += 1;
            if let Some(active) = a.active_rms_dbfs {
                rms_sum += active;
                rms_cnt += 1;
            }
            if let Some(snr) = a.est_snr_db {
                snr_sum += snr;
                snr_cnt += 1;
            }
            if !a.warnings.is_empty() {
                stats.acoustic_warning_samples += 1;
            }
        }

        if r.error.is_some() {
            stats.failed += 1;
            continue;
        }
        stats.succeeded += 1;
        if r.hypothesis.trim().is_empty() {
            stats.empty_transcripts += 1;
        }
        latencies.push(r.latency_ms);

        if let Some(t) = &r.text {
            stats.cer_counts.accumulate(&t.cer_counts);
            stats.mer_counts.accumulate(&t.mer_counts);
            cer_sum += t.cer;
            raw_cer_sum += t.raw_cer;
            punct_sum += t.punct_delta;
            if t.exact_match {
                exact_matches += 1;
            }
            stats.keyword_hits += t.keyword_hits;
            stats.keyword_total += t.keyword_total;
            stats.in_vocab_keyword_hits += t.in_vocab_keyword_hits;
            stats.in_vocab_keyword_total += t.in_vocab_keyword_total;
            stats.oov_keyword_hits += t.oov_keyword_hits;
            stats.oov_keyword_total += t.oov_keyword_total;
            stats.distractor_false_positives += t.distractor_false_positives;
            if t.distractor_false_positives > 0 {
                stats.distractor_fp_samples += 1;
            }
            if t.head_dropped {
                head_drops += 1;
            }
            if t.tail_dropped {
                tail_drops += 1;
            }
        }

        if let Some(sem) = &r.semantic {
            sem_sum += sem.score;
            if sem.meaning_preserved {
                sem_preserved += 1;
            }
            if stats.semantic_scorer.is_empty() {
                stats.semantic_scorer = sem.scorer.clone();
            }
            sem_cnt += 1;
        }

        if let Some(s) = &r.streaming {
            if ttft_applicable && let Some(ttft) = s.ttft_ms {
                ttfts.push(ttft);
            }
            if let Some(fin) = s.finalize_ms {
                finalizes.push(fin);
                if worst_finalize
                    .as_ref()
                    .is_none_or(|(best_ms, _)| fin > *best_ms)
                {
                    worst_finalize = Some((fin, r.scenario.clone()));
                }
            }
            rev_sum += s.revision_rate;
            rev_cnt += 1;
            stats.total_segment_id_drifts += s.segment_id_drifts;
            if s.draft_residue_detected {
                stats.draft_residue_samples += 1;
            }
            if s.uncommitted_drafts_at_finish > 0 {
                stats.uncommitted_draft_samples += 1;
            }
        }
    }

    let ok = stats.succeeded;
    if ok > 0 {
        stats.micro_cer = stats.cer_counts.rate();
        stats.macro_cer = cer_sum / ok as f64;
        stats.micro_mer = stats.mer_counts.rate();
        stats.raw_cer = raw_cer_sum / ok as f64;
        stats.avg_punct_delta = punct_sum / ok as f64;
        stats.exact_match_rate = exact_matches as f64 / ok as f64;
        stats.head_drop_rate = head_drops as f64 / ok as f64;
        stats.tail_drop_rate = tail_drops as f64 / ok as f64;
    }
    if stats.keyword_total > 0 {
        stats.keyword_recall = Some(stats.keyword_hits as f64 / stats.keyword_total as f64);
    }
    if stats.in_vocab_keyword_total > 0 {
        stats.in_vocab_keyword_recall =
            Some(stats.in_vocab_keyword_hits as f64 / stats.in_vocab_keyword_total as f64);
    }
    if stats.oov_keyword_total > 0 {
        stats.oov_keyword_recall =
            Some(stats.oov_keyword_hits as f64 / stats.oov_keyword_total as f64);
    }
    if sem_cnt > 0 {
        stats.avg_semantic_fidelity = Some(sem_sum / sem_cnt as f64);
        stats.meaning_preserved_rate = Some(sem_preserved as f64 / sem_cnt as f64);
    }
    if dur_cnt > 0 {
        stats.avg_duration_ms = dur_sum / dur_cnt as f64;
    }
    if rms_cnt > 0 {
        stats.avg_active_rms_dbfs = Some(rms_sum / rms_cnt as f64);
    }
    if snr_cnt > 0 {
        stats.avg_snr_db = Some(snr_sum / snr_cnt as f64);
    }
    stats.latency_p50_ms = percentile_u64(&latencies, 0.50);
    stats.latency_p95_ms = percentile_u64(&latencies, 0.95);
    stats.latency_max_ms = latencies.iter().copied().max();
    stats.ttft_p50_ms = if ttft_applicable {
        percentile_u64(&ttfts, 0.50)
    } else {
        None
    };
    stats.ttft_p95_ms = if ttft_applicable {
        percentile_u64(&ttfts, 0.95)
    } else {
        None
    };
    stats.ttft_max_ms = if ttft_applicable {
        ttfts.iter().copied().max()
    } else {
        None
    };
    stats.finalize_p50_ms = percentile_u64(&finalizes, 0.50);
    stats.finalize_p95_ms = percentile_u64(&finalizes, 0.95);
    stats.finalize_max_ms = finalizes.iter().copied().max();
    stats.worst_finalize_scenario = worst_finalize.map(|(ms, sc)| format!("{sc} ({ms}ms)"));
    if rev_cnt > 0 {
        stats.avg_revision_rate = Some(rev_sum / rev_cnt as f64);
    }
    stats
}

pub fn build_report(
    run_id: String,
    dataset_path: String,
    config: RunConfig,
    results: Vec<SampleResult>,
) -> RunReport {
    let ttft_applicable = config.ttft_applicable();
    let refs: Vec<&SampleResult> = results.iter().collect();
    let overall = summarize(&refs, ttft_applicable);

    let mut platform_groups: BTreeMap<String, Vec<&SampleResult>> = BTreeMap::new();
    let mut ps_groups: BTreeMap<String, Vec<&SampleResult>> = BTreeMap::new();
    let mut pb_groups: BTreeMap<String, Vec<&SampleResult>> = BTreeMap::new();

    for r in &results {
        let p = r.platform.as_str().to_owned();
        platform_groups.entry(p.clone()).or_default().push(r);
        ps_groups
            .entry(format!("{p} / {}", r.scenario))
            .or_default()
            .push(r);
        let backend = if r.capture_backend.is_empty() {
            "unspecified"
        } else {
            r.capture_backend.as_str()
        };
        let mic = if r.mic.is_empty() {
            "default"
        } else {
            r.mic.as_str()
        };
        pb_groups
            .entry(format!("{p} / {backend} ({mic})"))
            .or_default()
            .push(r);
    }

    let by_platform = platform_groups
        .into_iter()
        .map(|(k, v)| (k, summarize(&v, ttft_applicable)))
        .collect();
    let by_platform_scenario = ps_groups
        .into_iter()
        .map(|(k, v)| (k, summarize(&v, ttft_applicable)))
        .collect();
    let by_platform_backend = pb_groups
        .into_iter()
        .map(|(k, v)| (k, summarize(&v, ttft_applicable)))
        .collect();

    RunReport {
        run_id,
        created_at: Utc::now().to_rfc3339(),
        dataset_path,
        config,
        overall,
        by_platform,
        by_platform_scenario,
        by_platform_backend,
        results,
    }
}

fn fmt_pct(v: f64) -> String {
    format!("{:.2}%", v * 100.0)
}

fn fmt_opt_pct(v: Option<f64>) -> String {
    v.map(fmt_pct).unwrap_or_else(|| "-".to_owned())
}

fn fmt_opt_ms(v: Option<u64>) -> String {
    v.map(|ms| format!("{ms}ms"))
        .unwrap_or_else(|| "-".to_owned())
}

fn fmt_ttft_pair(s: &SummaryStats) -> String {
    if !s.ttft_applicable {
        "N/A".to_owned()
    } else {
        format!(
            "{} / {}",
            fmt_opt_ms(s.ttft_p50_ms),
            fmt_opt_ms(s.ttft_p95_ms)
        )
    }
}

fn fmt_opt_db(v: Option<f64>) -> String {
    v.map(|d| format!("{d:.1}"))
        .unwrap_or_else(|| "-".to_owned())
}

fn fmt_kw_breakdown(s: &SummaryStats) -> String {
    let all = fmt_opt_pct(s.keyword_recall);
    if s.in_vocab_keyword_total == 0 && s.oov_keyword_total == 0 {
        return all;
    }
    format!(
        "{all} ({} / {})",
        fmt_opt_pct(s.in_vocab_keyword_recall),
        fmt_opt_pct(s.oov_keyword_recall)
    )
}

fn fmt_tail_triple(s: &SummaryStats) -> String {
    let p50 = s.finalize_p50_ms.or(s.latency_p50_ms);
    let p95 = s.finalize_p95_ms.or(s.latency_p95_ms);
    let max = s.finalize_max_ms.or(s.latency_max_ms);
    format!(
        "{} / {} / {}",
        fmt_opt_ms(p50),
        fmt_opt_ms(p95),
        fmt_opt_ms(max)
    )
}

fn fmt_fp_bias(s: &SummaryStats) -> String {
    if s.distractor_false_positives == 0 {
        "0".to_owned()
    } else {
        format!(
            "{} ({}s)",
            s.distractor_false_positives, s.distractor_fp_samples
        )
    }
}

fn render_stats_table(title: &str, rows: &[(&str, &SummaryStats)]) -> String {
    let mut out = format!("## {title}\n\n");
    out.push_str("| Slice | N (ok/fail) | CER | MER | KW Rec (InV/OOV) | FP Bias | Sem Fidelity | H/T Drop | Active dBFS | SNR dB | TTFT P50/P95 | Tail(Fin) P50/P95/Max | Worst Tail | Residue/Drifts |\n");
    out.push_str("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :---: |\n");
    for (name, s) in rows {
        out.push_str(&format!(
            "| {} | {} ({}/{}) | {} | {} | {} | {} | {} | {} / {} | {} | {} | {} | {} | {} | {} / {} |\n",
            name,
            s.total,
            s.succeeded,
            s.failed,
            fmt_pct(s.micro_cer),
            fmt_pct(s.micro_mer),
            fmt_kw_breakdown(s),
            fmt_fp_bias(s),
            fmt_opt_pct(s.avg_semantic_fidelity),
            fmt_pct(s.head_drop_rate),
            fmt_pct(s.tail_drop_rate),
            fmt_opt_db(s.avg_active_rms_dbfs),
            fmt_opt_db(s.avg_snr_db),
            fmt_ttft_pair(s),
            fmt_tail_triple(s),
            s.worst_finalize_scenario.as_deref().unwrap_or("-"),
            s.draft_residue_samples,
            s.total_segment_id_drifts,
        ));
    }
    out.push('\n');
    out
}

fn render_sanitized_header(
    md: &mut String,
    run_id: &str,
    created_at: &str,
    cfg: &SanitizedRunConfig,
) {
    md.push_str(&format!("# ASR Eval Report — `{run_id}`\n\n"));
    md.push_str(&format!(
        "- **Created**: {created_at}\n- **Engine**: `{}/{}` (`{}`)\n- **Language**: `{}` | **TTFT Applicable**: `{}` | **Pacing**: `{:.2}x` | **Repeat**: `{}` | **Context**: `{} ({} chars)` | **Hotwords**: `static={}, weight={:?}, oracle_w={:?}, vocab_id={}`\n- **Switches**: `intermediate={:?}`, `polish={:?}`, `semantic_punc={:?}`, `silence_ms={:?}`, `noise_th={:?}`, `field={:?}` | **Preprocess**: `agc={}`, `opus24k={}`\n\n",
        cfg.provider,
        cfg.model,
        cfg.mode.as_str(),
        cfg.language,
        cfg.ttft_applicable,
        cfg.pacing,
        cfg.repeat,
        cfg.use_context,
        cfg.global_context_chars,
        cfg.inline_vocabulary_count,
        cfg.vocab_weight,
        cfg.oracle_vocab_weight,
        cfg.vocabulary_id_configured,
        cfg.intermediate_results,
        cfg.polish,
        cfg.semantic_punctuation,
        cfg.max_sentence_silence_ms,
        cfg.speech_noise_threshold,
        cfg.field_mode,
        cfg.preprocess.agc,
        cfg.preprocess.opus_roundtrip,
    ));
    if cfg.oracle_leakage {
        md.push_str("> **ORACLE WARNING**: This run injected per-utterance ground-truth `keywords` as hotwords (`oracle_vocab_weight`). Metrics reflect a theoretical upper bound only and MUST NOT be generalized to unseen proper nouns.\n\n");
    }
    if (cfg.pacing - 1.0).abs() > 1e-6 && cfg.mode != crate::runner::EvalMode::Batch {
        md.push_str(&format!(
            "> **Pacing Note**: Stream pacing was `{:.2}x` (non-1.0x). Fast-forwarding audio can inflate `Tail(Fin)` latency on long utterances; use `--pacing 1.0` for latency benchmarking.\n\n",
            cfg.pacing
        ));
    }
}

/// Sanitized public Markdown report: excludes audio paths, raw transcripts, diffs, and private vocabularies.
pub fn render_public_markdown(report: &RunReport) -> String {
    let pub_rep = report.to_public();
    let mut md = String::new();
    render_sanitized_header(
        &mut md,
        &pub_rep.run_id,
        &pub_rep.created_at,
        &pub_rep.config,
    );
    md.push_str("> **Privacy Notice**: Public sanitized report. Contains aggregate metrics and non-sensitive switches only — no user audio paths, transcripts, diffs, or private vocabulary/context strings.\n\n");
    let min_platform_n = pub_rep
        .by_platform
        .values()
        .map(|s| s.succeeded)
        .filter(|&n| n > 0)
        .min()
        .unwrap_or(pub_rep.overall.succeeded);
    if min_platform_n > 0 && min_platform_n < 20 {
        md.push_str(&format!(
            "> **Sample-Size Note**: Smallest platform slice has `N = {}` (< 20), so `P95` effectively equals `Max` (single-sample outlier). Use `--repeat 3` or more for stable tail percentiles.\n\n",
            min_platform_n
        ));
    }

    md.push_str(&render_stats_table("Overall", &[("ALL", &pub_rep.overall)]));

    let plat_rows: Vec<(&str, &SummaryStats)> = pub_rep
        .by_platform
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    md.push_str(&render_stats_table("By Platform", &plat_rows));

    let ps_rows: Vec<(&str, &SummaryStats)> = pub_rep
        .by_platform_scenario
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    md.push_str(&render_stats_table("By Platform × Scenario", &ps_rows));

    let pb_rows: Vec<(&str, &SummaryStats)> = pub_rep
        .by_platform_backend
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    md.push_str(&render_stats_table(
        "By Platform × Capture Backend",
        &pb_rows,
    ));

    md
}

/// Private detailed Markdown report (saved under gitignored `debug/asr-eval/runs/`).
pub fn render_markdown(report: &RunReport) -> String {
    let mut md = render_public_markdown(report);

    let mut sorted: Vec<&SampleResult> = report.results.iter().collect();
    sorted.sort_by(|a, b| {
        let sa = if a.error.is_some() {
            f64::INFINITY
        } else {
            a.text.as_ref().map_or(0.0, |t| t.cer)
        };
        let sb = if b.error.is_some() {
            f64::INFINITY
        } else {
            b.text.as_ref().map_or(0.0, |t| t.cer)
        };
        sb.total_cmp(&sa)
    });

    md.push_str("## Sample Breakdown (Private — Worst First)\n\n");
    md.push_str("| Platform | ID | Run | Scenario | CER | MER | KW | FP | Sem | TTFT | Tail(Fin) | Warnings | Diff / Error |\n");
    md.push_str("| :--- | :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :--- |\n");
    for r in sorted {
        let warnings = r
            .acoustic
            .as_ref()
            .map(|a| a.warnings.join(", "))
            .unwrap_or_default();
        let ttft_s = r
            .streaming
            .as_ref()
            .and_then(|s| s.ttft_ms)
            .map(|v| format!("{v}ms"))
            .unwrap_or_else(|| "-".to_owned());
        let tail_s = r
            .streaming
            .as_ref()
            .and_then(|s| s.finalize_ms)
            .map(|v| format!("{v}ms"))
            .unwrap_or_else(|| format!("{}ms", r.latency_ms));
        if let Some(err) = &r.error {
            md.push_str(&format!(
                "| {} | `{}` | {} | {} | ERR | ERR | - | - | - | {} | {} | {} | `{}` |\n",
                r.platform,
                r.id,
                r.run_index,
                r.scenario,
                ttft_s,
                tail_s,
                warnings,
                err.replace('|', "\\|")
            ));
        } else if let Some(t) = &r.text {
            let kw = if t.keyword_total > 0 {
                format!("{}/{}", t.keyword_hits, t.keyword_total)
            } else {
                "-".to_owned()
            };
            let fp = if t.distractor_false_positives > 0 {
                format!(
                    "{} ({})",
                    t.distractor_false_positives,
                    t.intruded_vocab_terms.join(",")
                )
            } else {
                "0".to_owned()
            };
            let sem = r
                .semantic
                .as_ref()
                .map(|s| fmt_pct(s.score))
                .unwrap_or_else(|| "-".to_owned());
            md.push_str(&format!(
                "| {} | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                r.platform,
                r.id,
                r.run_index,
                r.scenario,
                fmt_pct(t.cer),
                fmt_pct(t.mer),
                kw,
                fp.replace('|', "\\|"),
                sem,
                ttft_s,
                tail_s,
                warnings,
                t.diff_preview.replace('|', "\\|"),
            ));
        }
    }
    md
}

pub fn render_suite_public_markdown(suite: &SuitePublicSummary) -> String {
    let mut md = format!(
        "# ASR Experiment Suite (Public Sanitized) — `{}`\n\n",
        suite.suite_id
    );
    md.push_str(&format!(
        "- **Suite**: `{}`\n- **Created**: {}\n- **Baseline Group**: `{}`\n- **Privacy**: Aggregate metrics & reproducible switches only (no audio paths, raw transcripts, diffs, or private vocabularies).\n\n",
        suite.suite_name,
        suite.created_at,
        suite.baseline_group.as_deref().unwrap_or("-"),
    ));

    let any_oracle = suite.groups.iter().any(|g| g.report.config.oracle_leakage);
    if any_oracle {
        md.push_str("> **ORACLE WARNING**: Groups marked `[ORACLE]` inject per-utterance ground-truth `keywords` as hotwords and measure a theoretical upper bound only — never infer unseen proper-noun (OOV) generalization from `[ORACLE]` rows.\n\n");
    }
    if let Some(first) = suite.groups.first() {
        let c = &first.report.config;
        if (c.pacing - 1.0).abs() > 1e-6 {
            md.push_str(&format!(
                "> **Pacing Note**: Suite ran at `{:.2}x` pacing. For unbiased `Tail(Fin)` latency benchmarking, use `--pacing 1.0`.\n\n",
                c.pacing
            ));
        }
        let min_platform_n = first
            .report
            .by_platform
            .values()
            .map(|s| s.succeeded)
            .filter(|&n| n > 0)
            .min()
            .unwrap_or(first.report.overall.succeeded);
        if min_platform_n > 0 && min_platform_n < 20 {
            md.push_str(&format!(
                "> **Sample-Size Note**: Smallest platform slice has `N = {}` per group (< 20), so `P95 == Max` (single-sample outlier). Use `--repeat 3..5` for stable P95 tail percentiles.\n\n",
                min_platform_n
            ));
        }
    }

    let render_group_table = |md: &mut String, title: &str, platform: Option<&str>| {
        md.push_str(&format!("## {title}\n\n"));
        md.push_str("| Group | Mode | Lang | Switches | N (ok/fail) | CER | MER | KW Rec (InV/OOV) | FP Bias | Sem Fidelity | TTFT P50/P95 | Tail(Fin) P50/P95/Max | Worst Tail | Residue/Drifts |\n");
        md.push_str("| :--- | :---: | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :---: |\n");
        for g in &suite.groups {
            let s = match platform {
                Some(p) => match g.report.by_platform.get(p) {
                    Some(stats) => stats,
                    None => continue,
                },
                None => &g.report.overall,
            };
            let c = &g.report.config;
            let mut flags = Vec::new();
            if c.oracle_leakage {
                flags.push("[ORACLE]".to_owned());
            }
            if c.inline_vocabulary_count > 0 || c.oracle_vocab_weight.is_some() {
                match (
                    c.inline_vocabulary_count,
                    c.vocab_weight,
                    c.oracle_vocab_weight,
                ) {
                    (n, Some(vw), Some(ow)) if n > 0 => {
                        flags.push(format!("vocab({n}@{vw}+oracle@{ow})"))
                    }
                    (n, None, Some(ow)) if n > 0 => flags.push(format!("vocab({n}+oracle@{ow})")),
                    (_, _, Some(ow)) => flags.push(format!("vocab(oracle@{ow})")),
                    (n, Some(vw), None) => flags.push(format!("vocab({n}@{vw})")),
                    (n, None, None) => flags.push(format!("vocab({n})")),
                }
            }
            if c.use_context {
                flags.push("ctx".to_owned());
            }
            if c.preprocess.agc {
                flags.push("agc".to_owned());
            }
            if c.preprocess.opus_roundtrip {
                flags.push("opus".to_owned());
            }
            if let Some(ir) = c.intermediate_results {
                flags.push(format!("inter={ir}"));
            }
            if let Some(pol) = c.polish {
                flags.push(format!("polish={pol}"));
            }
            if let Some(sp) = c.semantic_punctuation {
                flags.push(format!("sem_punc={sp}"));
            }
            if let Some(ms) = c.max_sentence_silence_ms {
                flags.push(format!("sil={ms}ms"));
            }
            if let Some(th) = c.speech_noise_threshold {
                flags.push(format!("noise={th}"));
            }
            if let Some(ref fm) = c.field_mode {
                flags.push(format!("field={fm}"));
            }
            let flag_str = if flags.is_empty() {
                "default".to_owned()
            } else {
                flags.join(", ")
            };
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} ({}/{}) | {} | {} | {} | {} | {} | {} | {} | {} | {} / {} |\n",
                g.group,
                c.mode.as_str(),
                c.language,
                flag_str,
                s.total,
                s.succeeded,
                s.failed,
                fmt_pct(s.micro_cer),
                fmt_pct(s.micro_mer),
                fmt_kw_breakdown(s),
                fmt_fp_bias(s),
                fmt_opt_pct(s.avg_semantic_fidelity),
                fmt_ttft_pair(s),
                fmt_tail_triple(s),
                s.worst_finalize_scenario.as_deref().unwrap_or("-"),
                s.draft_residue_samples,
                s.total_segment_id_drifts,
            ));
        }
        md.push('\n');
    };

    render_group_table(&mut md, "Overall Comparison", None);

    let mut platforms: Vec<String> = suite
        .groups
        .iter()
        .flat_map(|g| g.report.by_platform.keys().cloned())
        .collect();
    platforms.sort();
    platforms.dedup();
    for p in platforms {
        render_group_table(&mut md, &format!("Platform: `{p}`"), Some(&p));
    }
    md
}

pub fn print_terminal_summary(report: &RunReport) {
    println!(
        "\n=== ASR Eval: {} ({}/{} [{}], lang={}, ctx={}, agc={}, opus={}) ===",
        report.run_id,
        report.config.provider,
        report.config.model,
        report.config.mode.as_str(),
        report.config.language,
        report.config.use_context,
        report.config.preprocess.agc,
        report.config.preprocess.opus_roundtrip,
    );
    println!(
        "{:<22} {:>7} {:>8} {:>8} {:>8} {:>8} {:>9} {:>9}",
        "Slice", "N", "CER", "MER", "KW Rec", "Sem Fid", "TTFT P50", "Tail P50"
    );
    println!("{}", "-".repeat(90));

    let print_row = |label: &str, s: &SummaryStats| {
        let ttft = if !s.ttft_applicable {
            "N/A".to_owned()
        } else {
            fmt_opt_ms(s.ttft_p50_ms)
        };
        println!(
            "{:<22} {:>3}/{:<3} {:>8} {:>8} {:>8} {:>8} {:>9} {:>9}",
            label,
            s.succeeded,
            s.total,
            fmt_pct(s.micro_cer),
            fmt_pct(s.micro_mer),
            fmt_opt_pct(s.keyword_recall),
            fmt_opt_pct(s.avg_semantic_fidelity),
            ttft,
            fmt_opt_ms(s.finalize_p50_ms.or(s.latency_p50_ms)),
        );
    };

    print_row("OVERALL", &report.overall);
    for (p, s) in &report.by_platform {
        print_row(&format!("platform:{p}"), s);
    }
    for (ps, s) in &report.by_platform_scenario {
        print_row(ps, s);
    }
}

pub fn render_comparison_markdown(base: &RunReport, cand: &RunReport) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# ASR A/B Comparison: `{}` → `{}`\n\n",
        base.run_id, cand.run_id
    ));
    md.push_str(&format!(
        "- **Baseline**: `{}/{}` ({}, lang={}, ctx={}, agc={}, opus={})\n",
        base.config.provider,
        base.config.model,
        base.config.mode.as_str(),
        base.config.language,
        base.config.use_context,
        base.config.preprocess.agc,
        base.config.preprocess.opus_roundtrip,
    ));
    md.push_str(&format!(
        "- **Candidate**: `{}/{}` ({}, lang={}, ctx={}, agc={}, opus={})\n\n",
        cand.config.provider,
        cand.config.model,
        cand.config.mode.as_str(),
        cand.config.language,
        cand.config.use_context,
        cand.config.preprocess.agc,
        cand.config.preprocess.opus_roundtrip,
    ));

    let fmt_delta_pp = |a: f64, b: f64| -> String {
        let pp = (b - a) * 100.0;
        format!("{pp:+.2}pp")
    };
    let fmt_delta_ms = |a: Option<u64>, b: Option<u64>| -> String {
        match (a, b) {
            (Some(x), Some(y)) => format!("{:+}ms", y as i64 - x as i64),
            _ => "N/A".to_owned(),
        }
    };

    md.push_str("## Summary Delta (Negative ΔCER / ΔMER is Better)\n\n");
    md.push_str("| Slice | Base CER | Cand CER | ΔCER | ΔMER | ΔKW Recall | ΔSem Fid | ΔTTFT P50 | ΔTail P50 |\n");
    md.push_str("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |\n");

    let mut push_delta = |label: &str, a: &SummaryStats, b: &SummaryStats| {
        let kw_delta = match (a.keyword_recall, b.keyword_recall) {
            (Some(x), Some(y)) => fmt_delta_pp(x, y),
            _ => "-".to_owned(),
        };
        let sem_delta = match (a.avg_semantic_fidelity, b.avg_semantic_fidelity) {
            (Some(x), Some(y)) => fmt_delta_pp(x, y),
            _ => "-".to_owned(),
        };
        let ttft_delta = if a.ttft_applicable && b.ttft_applicable {
            fmt_delta_ms(a.ttft_p50_ms, b.ttft_p50_ms)
        } else {
            "N/A".to_owned()
        };
        md.push_str(&format!(
            "| {} | {} | {} | **{}** | {} | {} | {} | {} | {} |\n",
            label,
            fmt_pct(a.micro_cer),
            fmt_pct(b.micro_cer),
            fmt_delta_pp(a.micro_cer, b.micro_cer),
            fmt_delta_pp(a.micro_mer, b.micro_mer),
            kw_delta,
            sem_delta,
            ttft_delta,
            fmt_delta_ms(
                a.finalize_p50_ms.or(a.latency_p50_ms),
                b.finalize_p50_ms.or(b.latency_p50_ms)
            ),
        ));
    };

    push_delta("OVERALL", &base.overall, &cand.overall);
    for (p, a) in &base.by_platform {
        if let Some(b) = cand.by_platform.get(p) {
            push_delta(&format!("platform:{p}"), a, b);
        }
    }
    for (ps, a) in &base.by_platform_scenario {
        if let Some(b) = cand.by_platform_scenario.get(ps) {
            push_delta(ps, a, b);
        }
    }
    md.push('\n');

    let base_map: HashMap<(String, String, usize), &SampleResult> = base
        .results
        .iter()
        .map(|r| ((r.platform.as_str().to_owned(), r.id.clone(), r.run_index), r))
        .collect();
    let mut diffs: Vec<(&SampleResult, &SampleResult, f64)> = Vec::new();
    for c in &cand.results {
        if let Some(&b) =
            base_map.get(&(c.platform.as_str().to_owned(), c.id.clone(), c.run_index))
            && let (Some(bt), Some(ct)) = (&b.text, &c.text)
        {
            let delta = ct.cer - bt.cer;
            if delta.abs() > 1e-6 {
                diffs.push((b, c, delta));
            }
        }
    }
    diffs.sort_by(|a, b| a.2.total_cmp(&b.2));

    let improved: Vec<_> = diffs.iter().filter(|d| d.2 < 0.0).take(10).collect();
    let regressed: Vec<_> = diffs.iter().rev().filter(|d| d.2 > 0.0).take(10).collect();

    if !improved.is_empty() {
        md.push_str("## Improved Samples\n\n");
        md.push_str("| Platform | ID | ΔCER | Baseline Diff | Candidate Diff |\n");
        md.push_str("| :--- | :--- | :---: | :--- | :--- |\n");
        for (b, c, delta) in improved {
            md.push_str(&format!(
                "| {} | `{}` | {:+.2}pp | {} | {} |\n",
                c.platform,
                c.id,
                delta * 100.0,
                b.text.as_ref().unwrap().diff_preview.replace('|', "\\|"),
                c.text.as_ref().unwrap().diff_preview.replace('|', "\\|"),
            ));
        }
        md.push('\n');
    }

    if !regressed.is_empty() {
        md.push_str("## Regressed Samples\n\n");
        md.push_str("| Platform | ID | ΔCER | Baseline Diff | Candidate Diff |\n");
        md.push_str("| :--- | :--- | :---: | :--- | :--- |\n");
        for (b, c, delta) in regressed {
            md.push_str(&format!(
                "| {} | `{}` | {:+.2}pp | {} | {} |\n",
                c.platform,
                c.id,
                delta * 100.0,
                b.text.as_ref().unwrap().diff_preview.replace('|', "\\|"),
                c.text.as_ref().unwrap().diff_preview.replace('|', "\\|"),
            ));
        }
        md.push('\n');
    }

    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::PreprocessOptions;
    use crate::manifest::Platform;
    use crate::metrics::compute_text_metrics_with_vocab;
    use crate::runner::{AsrRequestOptions, EvalMode};
    use crate::semantic::compute_lexical_semantic;

    #[test]
    fn public_report_strips_all_private_audio_transcripts_and_vocab() {
        let mut vocab = BTreeMap::new();
        vocab.insert("SECRET_PRIVATE_HOTWORD".into(), 50);
        vocab.insert("SECRET_DISTRACTOR".into(), 50);
        let cfg = RunConfig {
            provider: "aliyun".into(),
            model: "qwen-audio-3.1-asr-flash-message".into(),
            mode: EvalMode::Message,
            language: "zh,en".into(),
            preprocess: PreprocessOptions::default(),
            use_context: true,
            global_context: vec!["SECRET_CONTEXT_PROMPT".into()],
            asr_options: AsrRequestOptions {
                vocabulary: vocab,
                vocab_weight: Some(50),
                oracle_vocab_weight: None,
                vocabulary_id: Some("SECRET_VOCAB_ID_123".into()),
                intermediate_results: Some(false),
                polish: Some(true),
                ..Default::default()
            },
            extra_options: serde_json::Value::Null,
            pacing: 1.0,
            repeat: 1,
            semantic_judge: false,
            mock: true,
            trace_events: false,
        };
        let reference = "SECRET_REFERENCE_TEXT";
        let hypothesis = "SECRET_HYPOTHESIS_TEXT SECRET_DISTRACTOR";
        let res = SampleResult {
            id: "s1".into(),
            run_index: 1,
            platform: Platform::Ios,
            scenario: "quiet".into(),
            device: "iPhone".into(),
            mic: "built-in".into(),
            capture_backend: "ios_voice_memo".into(),
            audio_path: "/Users/private/SECRET_AUDIO.wav".into(),
            reference: reference.into(),
            hypothesis: hypothesis.into(),
            streaming_preview: None,
            error: None,
            acoustic: None,
            text: Some(compute_text_metrics_with_vocab(
                reference,
                hypothesis,
                &[],
                &["SECRET_PRIVATE_HOTWORD".into(), "SECRET_DISTRACTOR".into()],
            )),
            semantic: Some(compute_lexical_semantic(reference, hypothesis)),
            latency_ms: 420,
            streaming: None,
        };
        let report = build_report(
            "privacy-test".into(),
            "/Users/private/SECRET_DATASET_DIR".into(),
            cfg,
            vec![res],
        );

        let pub_md = render_public_markdown(&report);
        let pub_json = serde_json::to_string(&report.to_public()).unwrap();
        for secret in [
            "SECRET_PRIVATE_HOTWORD",
            "SECRET_DISTRACTOR",
            "SECRET_CONTEXT_PROMPT",
            "SECRET_VOCAB_ID_123",
            "SECRET_REFERENCE_TEXT",
            "SECRET_HYPOTHESIS_TEXT",
            "SECRET_AUDIO.wav",
            "SECRET_DATASET_DIR",
        ] {
            assert!(!pub_md.contains(secret), "public markdown leaked {secret}");
            assert!(!pub_json.contains(secret), "public json leaked {secret}");
        }
        assert_eq!(report.overall.distractor_false_positives, 1);
        assert!(
            pub_md.contains("N/A"),
            "final-only mode must render TTFT as N/A"
        );
    }
}
