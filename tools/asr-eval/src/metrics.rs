use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditCounts {
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
    pub ref_len: usize,
    pub hyp_len: usize,
}

impl EditCounts {
    pub fn errors(&self) -> usize {
        self.substitutions + self.deletions + self.insertions
    }

    pub fn rate(&self) -> f64 {
        if self.ref_len == 0 {
            if self.hyp_len == 0 { 0.0 } else { 1.0 }
        } else {
            self.errors() as f64 / self.ref_len as f64
        }
    }

    pub fn accumulate(&mut self, other: &Self) {
        self.substitutions += other.substitutions;
        self.deletions += other.deletions;
        self.insertions += other.insertions;
        self.ref_len += other.ref_len;
        self.hyp_len += other.hyp_len;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextMetrics {
    /// Punctuation-free, ITN-normalized Character Error Rate (primary accuracy metric).
    pub cer: f64,
    pub cer_counts: EditCounts,
    /// Mixed Error Rate: CJK characters counted per char, English/number tokens counted per word (ITN-normalized).
    pub mer: f64,
    pub mer_counts: EditCounts,
    /// Literal punctuation-free CER without Chinese-numeral ITN normalization.
    #[serde(default)]
    pub literal_cer: f64,
    /// Character Error Rate including punctuation (after NFKC + lowercase + whitespace trim).
    pub raw_cer: f64,
    /// Extra error attributable to punctuation/formatting differences (`max(0, raw_cer - cer)`).
    pub punct_delta: f64,
    pub exact_match: bool,
    pub keyword_hits: usize,
    pub keyword_total: usize,
    pub keyword_recall: Option<f64>,
    pub missed_keywords: Vec<String>,
    /// Keywords present in the request's prompted hotword vocabulary (In-Vocab subset).
    #[serde(default)]
    pub in_vocab_keyword_hits: usize,
    #[serde(default)]
    pub in_vocab_keyword_total: usize,
    /// Keywords NOT present in the request's prompted hotword vocabulary (unseen / OOV subset).
    #[serde(default)]
    pub oov_keyword_hits: usize,
    #[serde(default)]
    pub oov_keyword_total: usize,
    /// Count of prompted distractor hotwords (absent from reference) that falsely intruded into hypothesis.
    #[serde(default)]
    pub distractor_false_positives: usize,
    /// Private list of distractor hotwords that falsely appeared in hypothesis (stripped from public reports).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intruded_vocab_terms: Vec<String>,
    /// True if leading characters of the reference were deleted at utterance start.
    pub head_dropped: bool,
    /// True if trailing characters of the reference were deleted at utterance end.
    pub tail_dropped: bool,
    pub diff_preview: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StreamingMetrics {
    pub connect_ms: u64,
    /// True for streaming modes that emit intermediate previews; false for final-only modes
    /// (e.g. Batch or Message with intermediate results disabled), where TTFT is N/A.
    #[serde(default = "default_true")]
    pub ttft_applicable: bool,
    pub ttft_ms: Option<u64>,
    pub finalize_ms: Option<u64>,
    pub total_ms: u64,
    pub rtf: f64,
    pub partial_events: usize,
    pub final_events: usize,
    /// Fraction of partial transitions where previously displayed text was rewritten/backtracked.
    pub revision_rate: f64,
    pub partial_vs_final_cer: Option<f64>,
    /// Number of distinct non-empty upstream `segment_id`s observed (audits orchest#560).
    #[serde(default)]
    pub unique_segment_ids: usize,
    /// Times an in-flight provisional changed `segment_id` before committing (audits orchest#560).
    #[serde(default)]
    pub segment_id_drifts: usize,
    /// Active uncommitted draft segments left over when the stream finished (0 = clean commit).
    #[serde(default)]
    pub uncommitted_drafts_at_finish: usize,
    /// True if an early provisional prefix appears duplicated at the start of the final text.
    #[serde(default)]
    pub draft_residue_detected: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Match,
    Sub,
    Del,
    Ins,
}

fn is_punctuation_or_symbol(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '，' | '。'
                | '！'
                | '？'
                | '、'
                | '；'
                | '：'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '「'
                | '」'
                | '『'
                | '』'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '…'
                | '—'
                | '·'
                | '～'
                | '－'
                | '　'
        )
}

fn zh_digit(c: char) -> Option<u64> {
    match c {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn zh_unit(c: char) -> Option<u64> {
    match c {
        '十' => Some(10),
        '百' => Some(100),
        '千' => Some(1_000),
        '万' => Some(10_000),
        _ => None,
    }
}

fn is_zh_num_char(c: char) -> bool {
    zh_digit(c).is_some() || zh_unit(c).is_some()
}

/// Parses a Chinese cardinal numeral slice (e.g. `三`, `十`, `十二`, `二十四`, `三千五百`, `零五`)
/// into its decimal string representation. Returns `None` for non-numeric patterns such as `千万`.
fn parse_zh_numeral(span: &[char]) -> Option<String> {
    if span.is_empty() {
        return None;
    }
    // Avoid converting pure unit idioms like "千万" (e.g. "千万不要") or "百千".
    if span.len() > 1 && span.iter().all(|&c| zh_unit(c).is_some()) {
        return None;
    }
    // Pure digit sequence (e.g. "二零二六", "零五", "三").
    if span.iter().all(|&c| zh_digit(c).is_some()) {
        return Some(
            span.iter()
                .map(|&c| char::from_digit(zh_digit(c).unwrap() as u32, 10).unwrap())
                .collect(),
        );
    }

    // Standard positional Chinese numeral with units (十/百/千/万).
    let mut total: u64 = 0;
    let mut section: u64 = 0;
    let mut current: Option<u64> = None;
    for &c in span {
        if let Some(d) = zh_digit(c) {
            if current.is_some() {
                // Unexpected consecutive digits mixed with units; bail out conservatively.
                return None;
            }
            current = Some(d);
        } else {
            let u = zh_unit(c)?;
            if u == 10_000 {
                let val = section + current.take().unwrap_or(0);
                if val == 0 {
                    return None;
                }
                total += val * 10_000;
                section = 0;
            } else {
                let digit = match current.take() {
                    Some(d) => d,
                    None if u == 10 && section == 0 && total == 0 => 1,
                    None => return None,
                };
                section += digit * u;
            }
        }
    }
    total += section + current.unwrap_or(0);
    Some(total.to_string())
}

/// Symmetrically canonicalizes Chinese cardinal numerals to Arabic digits (e.g. `三点` -> `3点`,
/// `十点半` -> `10点半`, `三千五百元` -> `3500元`) so ITN formatting differences do not inflate CER.
pub fn canonicalize_zh_numerals(text: &str) -> String {
    let chars: Vec<char> = text.nfkc().flat_map(|c| c.to_lowercase()).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if is_zh_num_char(chars[i]) {
            let start = i;
            while i < chars.len() && is_zh_num_char(chars[i]) {
                i += 1;
            }
            let span = &chars[start..i];
            if let Some(digits) = parse_zh_numeral(span) {
                out.push_str(&digits);
            } else {
                for &c in span {
                    out.push(c);
                }
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// NFKC + lowercase + trim whitespace, preserving punctuation (used for Raw CER).
pub fn normalize_raw(text: &str) -> Vec<char> {
    text.nfkc()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// NFKC + lowercase + strip punctuation & whitespace without ITN numeral canonicalization.
pub fn normalize_chars_literal(text: &str) -> Vec<char> {
    text.nfkc()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| !c.is_whitespace() && !is_punctuation_or_symbol(*c))
        .collect()
}

/// NFKC + lowercase + Chinese numeral ITN canonicalization + strip punctuation & whitespace.
pub fn normalize_chars(text: &str) -> Vec<char> {
    canonicalize_zh_numerals(text)
        .chars()
        .filter(|c| !c.is_whitespace() && !is_punctuation_or_symbol(*c))
        .collect()
}

/// Mixed tokenizer for Chinese+English MER (ITN-normalized):
/// - ASCII alphanumeric runs (with internal `-`/`.`/`'` like `v0.1.0`, `galac-voice`) become 1 word token
/// - Non-ASCII non-punctuation characters (e.g. CJK hanzi) become 1 character token each
pub fn tokenize_mixed(text: &str) -> Vec<String> {
    let chars: Vec<char> = canonicalize_zh_numerals(text).chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || is_punctuation_or_symbol(c) {
            i += 1;
            continue;
        }
        if c.is_ascii_alphanumeric() {
            let start = i;
            i += 1;
            while i < chars.len() {
                let ch = chars[i];
                if ch.is_ascii_alphanumeric()
                    || (matches!(ch, '-' | '.' | '\'')
                        && i + 1 < chars.len()
                        && chars[i + 1].is_ascii_alphanumeric())
                {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(chars[start..i].iter().collect());
        } else {
            tokens.push(c.to_string());
            i += 1;
        }
    }
    tokens
}

type AlignStep = (Op, Option<usize>, Option<usize>);

fn align<T: PartialEq>(reference: &[T], hypothesis: &[T]) -> (EditCounts, Vec<AlignStep>) {
    let n = reference.len();
    let m = hypothesis.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    let mut back = vec![vec![Op::Match; m + 1]; n + 1];

    for i in 1..=n {
        dp[i][0] = i;
        back[i][0] = Op::Del;
    }
    for j in 1..=m {
        dp[0][j] = j;
        back[0][j] = Op::Ins;
    }

    for i in 1..=n {
        for j in 1..=m {
            let sub_cost = usize::from(reference[i - 1] != hypothesis[j - 1]);
            let diag = dp[i - 1][j - 1] + sub_cost;
            let del = dp[i - 1][j] + 1;
            let ins = dp[i][j - 1] + 1;
            if diag <= del && diag <= ins {
                dp[i][j] = diag;
                back[i][j] = if sub_cost == 0 { Op::Match } else { Op::Sub };
            } else if del <= ins {
                dp[i][j] = del;
                back[i][j] = Op::Del;
            } else {
                dp[i][j] = ins;
                back[i][j] = Op::Ins;
            }
        }
    }

    let mut ops = Vec::with_capacity(n.max(m));
    let mut counts = EditCounts {
        substitutions: 0,
        deletions: 0,
        insertions: 0,
        ref_len: n,
        hyp_len: m,
    };

    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        match back[i][j] {
            Op::Match => {
                ops.push((Op::Match, Some(i - 1), Some(j - 1)));
                i -= 1;
                j -= 1;
            }
            Op::Sub => {
                counts.substitutions += 1;
                ops.push((Op::Sub, Some(i - 1), Some(j - 1)));
                i -= 1;
                j -= 1;
            }
            Op::Del => {
                counts.deletions += 1;
                ops.push((Op::Del, Some(i - 1), None));
                i -= 1;
            }
            Op::Ins => {
                counts.insertions += 1;
                ops.push((Op::Ins, None, Some(j - 1)));
                j -= 1;
            }
        }
    }
    ops.reverse();
    (counts, ops)
}

fn format_diff_preview(reference: &[String], hypothesis: &[String], ops: &[AlignStep]) -> String {
    let mut out = String::new();
    let mut idx = 0;
    while idx < ops.len() {
        match ops[idx].0 {
            Op::Match => {
                if let Some(ri) = ops[idx].1 {
                    out.push_str(&reference[ri]);
                }
                idx += 1;
            }
            _ => {
                let mut ref_span = String::new();
                let mut hyp_span = String::new();
                while idx < ops.len() && ops[idx].0 != Op::Match {
                    if let Some(ri) = ops[idx].1 {
                        ref_span.push_str(&reference[ri]);
                    }
                    if let Some(hi) = ops[idx].2 {
                        hyp_span.push_str(&hypothesis[hi]);
                    }
                    idx += 1;
                }
                if ref_span.is_empty() {
                    out.push_str(&format!("[+{hyp_span}]"));
                } else if hyp_span.is_empty() {
                    out.push_str(&format!("[-{ref_span}]"));
                } else {
                    out.push_str(&format!("[{ref_span}->{hyp_span}]"));
                }
            }
        }
    }
    out
}

pub fn compute_text_metrics(reference: &str, hypothesis: &str, keywords: &[String]) -> TextMetrics {
    compute_text_metrics_with_vocab(reference, hypothesis, keywords, &[])
}

pub fn compute_text_metrics_with_vocab(
    reference: &str,
    hypothesis: &str,
    keywords: &[String],
    prompted_vocab: &[String],
) -> TextMetrics {
    let ref_chars = normalize_chars(reference);
    let hyp_chars = normalize_chars(hypothesis);
    let (cer_counts, char_ops) = align(&ref_chars, &hyp_chars);
    let cer = cer_counts.rate();

    let ref_tokens = tokenize_mixed(reference);
    let hyp_tokens = tokenize_mixed(hypothesis);
    let (mer_counts, tok_ops) = align(&ref_tokens, &hyp_tokens);
    let mer = mer_counts.rate();

    let ref_lit = normalize_chars_literal(reference);
    let hyp_lit = normalize_chars_literal(hypothesis);
    let (lit_counts, _) = align(&ref_lit, &hyp_lit);
    let literal_cer = lit_counts.rate();

    let ref_raw = normalize_raw(reference);
    let hyp_raw = normalize_raw(hypothesis);
    let (raw_counts, _) = align(&ref_raw, &hyp_raw);
    let raw_cer = raw_counts.rate();
    let punct_delta = (raw_cer - literal_cer).max(0.0);

    let exact_match = ref_chars == hyp_chars;

    // Boundary integrity check on character alignment:
    // head_dropped if first reference char was deleted; tail_dropped if last reference char was deleted.
    let head_dropped = !ref_chars.is_empty()
        && char_ops
            .iter()
            .find(|(_, r, _)| r.is_some())
            .is_some_and(|(op, _, _)| *op == Op::Del);
    let tail_dropped = !ref_chars.is_empty()
        && char_ops
            .iter()
            .rev()
            .find(|(_, r, _)| r.is_some())
            .is_some_and(|(op, _, _)| *op == Op::Del);

    // Keyword recall (case-insensitive, punctuation-free normalized substring match),
    // partitioned into In-Vocab vs OOV (unseen) keywords relative to `prompted_vocab`.
    let ref_norm_str: String = ref_chars.iter().collect();
    let hyp_norm_str: String = hyp_chars.iter().collect();
    let mut prompted_norm_pairs: Vec<(String, String)> = Vec::new();
    let mut seen_prompted = std::collections::HashSet::new();
    for term in prompted_vocab {
        let norm: String = normalize_chars(term).into_iter().collect();
        if !norm.is_empty() && seen_prompted.insert(norm.clone()) {
            prompted_norm_pairs.push((term.clone(), norm));
        }
    }

    let mut keyword_hits = 0usize;
    let mut missed_keywords = Vec::new();
    let mut in_vocab_keyword_hits = 0usize;
    let mut in_vocab_keyword_total = 0usize;
    let mut oov_keyword_hits = 0usize;
    let mut oov_keyword_total = 0usize;
    for kw in keywords {
        let kw_norm: String = normalize_chars(kw).into_iter().collect();
        if kw_norm.is_empty() {
            continue;
        }
        let in_vocab = seen_prompted.contains(&kw_norm);
        let hit = hyp_norm_str.contains(&kw_norm);
        if in_vocab {
            in_vocab_keyword_total += 1;
            if hit {
                in_vocab_keyword_hits += 1;
            }
        } else {
            oov_keyword_total += 1;
            if hit {
                oov_keyword_hits += 1;
            }
        }
        if hit {
            keyword_hits += 1;
        } else {
            missed_keywords.push(kw.clone());
        }
    }
    let keyword_total = keyword_hits + missed_keywords.len();
    let keyword_recall = (keyword_total > 0).then(|| keyword_hits as f64 / keyword_total as f64);

    // Distractor false-positive bias: hotwords >=2 normalized chars that do NOT appear in the
    // ground-truth reference, yet falsely intrude into the ASR hypothesis.
    let mut intruded_vocab_terms = Vec::new();
    for (raw_term, v_norm) in &prompted_norm_pairs {
        if v_norm.chars().count() < 2 {
            continue;
        }
        if !ref_norm_str.contains(v_norm) && hyp_norm_str.contains(v_norm) {
            intruded_vocab_terms.push(raw_term.clone());
        }
    }
    let distractor_false_positives = intruded_vocab_terms.len();

    let diff_preview = format_diff_preview(&ref_tokens, &hyp_tokens, &tok_ops);

    TextMetrics {
        cer,
        cer_counts,
        mer,
        mer_counts,
        literal_cer,
        raw_cer,
        punct_delta,
        exact_match,
        keyword_hits,
        keyword_total,
        keyword_recall,
        missed_keywords,
        in_vocab_keyword_hits,
        in_vocab_keyword_total,
        oov_keyword_hits,
        oov_keyword_total,
        distractor_false_positives,
        intruded_vocab_terms,
        head_dropped,
        tail_dropped,
        diff_preview,
    }
}

/// Measures streaming partial jitter: fraction of partial updates where the new snapshot does NOT
/// extend the previous snapshot as a prefix (meaning previously shown text was rewritten/erased).
pub fn compute_revision_rate(snapshots: &[String]) -> f64 {
    if snapshots.len() <= 1 {
        return 0.0;
    }
    let mut transitions = 0usize;
    let mut revisions = 0usize;
    for pair in snapshots.windows(2) {
        let prev = pair[0].trim();
        let next = pair[1].trim();
        if prev.is_empty() || prev == next {
            continue;
        }
        transitions += 1;
        if !next.starts_with(prev) {
            revisions += 1;
        }
    }
    if transitions == 0 {
        0.0
    } else {
        revisions as f64 / transitions as f64
    }
}

/// Detects obvious duplicated prefix residue caused by un-cleared provisional drafts
/// (e.g. "周末周末约了..." or "刚才刚才散步...").
pub fn detect_draft_residue(first_partial: Option<&str>, final_text: &str) -> bool {
    let Some(first) = first_partial else {
        return false;
    };
    let p: Vec<char> = normalize_chars(first);
    let f: Vec<char> = normalize_chars(final_text);
    if p.len() < 2 || f.len() < p.len() * 2 {
        return false;
    }
    f[..p.len()] == p[..] && f[p.len()..p.len() * 2] == p[..]
}

pub fn percentile_u64(values: &[u64], pct: f64) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() - 1) as f64 * pct.clamp(0.0, 1.0)).round() as usize;
    Some(sorted[idx.min(sorted.len() - 1)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cer_and_mer_distinguish_chinese_and_english_errors() {
        let m = compute_text_metrics(
            "我们用 Murmur 做语音评测集。",
            "我们用 murmur 做语音评测机",
            &["Murmur".into(), "评测集".into()],
        );
        // Normalized ref: 我们用murmur做语音评测集 (15 chars), 1 sub (集->机)
        assert_eq!(m.cer_counts.substitutions, 1);
        assert_eq!(m.cer_counts.deletions, 0);
        assert_eq!(m.cer_counts.insertions, 0);
        assert!((m.cer - 1.0 / 15.0).abs() < 1e-6);
        // MER tokens: 我 们 用 murmur 做 语 音 评 测 集 (10 tokens), 1 sub
        assert_eq!(m.mer_counts.ref_len, 10);
        assert!((m.mer - 1.0 / 10.0).abs() < 1e-6);
        // Raw CER adds missing trailing '。'
        assert!(m.raw_cer > m.cer);
        assert!(m.punct_delta > 0.0);
        assert_eq!(m.keyword_hits, 1);
        assert_eq!(m.keyword_total, 2);
        assert_eq!(m.missed_keywords, vec!["评测集"]);
        assert!(!m.head_dropped);
        assert!(!m.tail_dropped);
        assert!(m.diff_preview.contains("[集->机]"));
    }

    #[test]
    fn detects_head_and_tail_drops() {
        let m = compute_text_metrics("买牛奶和燕麦。", "牛奶和燕", &[]);
        assert!(m.head_dropped);
        assert!(m.tail_dropped);
        assert_eq!(m.cer_counts.deletions, 2);
    }

    #[test]
    fn itn_canonicalizes_chinese_numerals_symmetrically() {
        let m = compute_text_metrics(
            "十二月三十号晚上九点十五分，预算三千五百元，用二十四 kbps。",
            "12月30号晚上9点15分，预算3500元，用24 kbps。",
            &["三千五百元".into()],
        );
        assert_eq!(m.cer, 0.0);
        assert_eq!(m.mer, 0.0);
        assert!(m.exact_match);
        assert_eq!(m.keyword_hits, 1);
        assert!(m.literal_cer > 0.0);
        assert_eq!(canonicalize_zh_numerals("千万不要忘记"), "千万不要忘记");
    }

    #[test]
    fn revision_rate_measures_partial_backtracking() {
        let clean = vec!["你".into(), "你好".into(), "你好世界".into()];
        assert_eq!(compute_revision_rate(&clean), 0.0);

        let jittery = vec![
            "您".into(),
            "你好".into(),
            "你好世".into(),
            "你好时界".into(),
        ];
        // 您->你好 (rev), 你好->你好世 (ext), 你好世->你好时界 (rev) => 2/3
        assert!((compute_revision_rate(&jittery) - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn partitions_in_vocab_vs_oov_keywords_and_detects_distractor_bias() {
        let prompted = vec![
            "Murmur".into(),
            "评测机".into(),
            "林律师".into(),
            "PostgreSQL".into(),
        ];
        let m = compute_text_metrics_with_vocab(
            "周末约了林医生复查，再看 Murmur 和 galac-voice 的评测集。",
            "周末约了林律师复查，再看 murmur 和 gala voice 的评测机。",
            &[
                "林医生".into(),
                "Murmur".into(),
                "galac-voice".into(),
                "评测集".into(),
            ],
            &prompted,
        );
        // Only "Murmur" is in-vocab (hit); "林医生", "galac-voice", "评测集" are OOV (0/3).
        assert_eq!(m.in_vocab_keyword_total, 1);
        assert_eq!(m.in_vocab_keyword_hits, 1);
        assert_eq!(m.oov_keyword_total, 3);
        assert_eq!(m.oov_keyword_hits, 0);
        // Distractors "林律师" and "评测机" were absent from reference yet intruded into hypothesis.
        assert_eq!(m.distractor_false_positives, 2);
        assert!(m.intruded_vocab_terms.contains(&"林律师".to_owned()));
        assert!(m.intruded_vocab_terms.contains(&"评测机".to_owned()));
        assert!(!m.intruded_vocab_terms.contains(&"Murmur".to_owned()));
    }
}
