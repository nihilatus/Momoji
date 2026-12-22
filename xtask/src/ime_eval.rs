//! Offline Open-Set IME quantitative blind benchmark (`cargo xtask ime-eval`).
//!
//! Evaluates the exact unmodified `ViterbiKkcEngine` in cold-start mode
//! (`UserDictionaryStore` opened on an empty temporary directory) against a real-assets Mozc dictionary
//! and a ruby-derived TSV corpus with atomic `(surface, yomi)` gold spans.
//! Reports Top-1 / Top-5 candidate coverage, dual input modes (`sentence` vs
//! `clause_nopunct`), cluster-robust 95% confidence intervals, and a
//! 6-category mechanistic error taxonomy grounded directly in dictionary and
//! `id.def` lookups.

use momoji::ime::mozc_dict::{DictToken, KkcDictionary, MozcMmapDictionary};
use momoji::ime::user_dict::UserDictionaryStore;
use momoji::ime::viterbi::ViterbiKkcEngine;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_EXAMPLES_PER_CATEGORY: usize = 15;
const MIN_CLAUSE_NOPUNCT_CHARS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
struct GoldSpan {
    surface: String,
    yomi: String,
}

#[derive(Debug, Clone)]
struct EvalRow {
    id: String,
    #[allow(dead_code)] // retained for TSV fidelity and future per-work export
    work_id: String,
    author: String,
    title: String,
    source: String,
    audit_subset: bool,
    flags: String,
    spans: Vec<GoldSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum ErrorCategory {
    Segmentation,
    KanaKanjiStyle,
    MissingWordOrOov,
    MissingPos,
    HomophoneSamePos,
    CandidatePruningOrRerank,
}

impl ErrorCategory {
    const ALL: [Self; 6] = [
        Self::Segmentation,
        Self::KanaKanjiStyle,
        Self::MissingWordOrOov,
        Self::MissingPos,
        Self::HomophoneSamePos,
        Self::CandidatePruningOrRerank,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Segmentation => "segmentation",
            Self::KanaKanjiStyle => "kana_kanji_style",
            Self::MissingWordOrOov => "missing_word_or_oov",
            Self::MissingPos => "missing_pos",
            Self::HomophoneSamePos => "homophone_same_pos",
            Self::CandidatePruningOrRerank => "candidate_pruning_or_rerank",
        }
    }

    fn label_zh(self) -> &'static str {
        match self {
            Self::Segmentation => "切分／邊界錯誤 (`segmentation`)",
            Self::KanaKanjiStyle => "表記ゆれ：假名↔漢字／送假名 (`kana_kanji_style`)",
            Self::MissingWordOrOov => "辭典缺詞／固有名詞／當て字 (`missing_word_or_oov`)",
            Self::MissingPos => "缺詞性／跨品詞 POS 偏置 (`missing_pos`)",
            Self::HomophoneSamePos => "同品詞同音異義詞 (`homophone_same_pos`)",
            Self::CandidatePruningOrRerank => "候選剪枝／重排異常 (`candidate_pruning_or_rerank`)",
        }
    }
}

#[derive(Debug, Clone)]
struct ErrorRecord {
    id: String,
    audit_subset: bool,
    author: String,
    title: String,
    flags: String,
    category: ErrorCategory,
    clause_yomi: String,
    pred: String,
    gold: String,
    cand_rank: Option<usize>,
    top5: Vec<String>,
    diag: String,
    sentence_yomi: String,
    sentence_pred: String,
    sentence_gold: String,
    misaligned_clauses: usize,
    resize_top5_hit: bool,
}

#[derive(Debug, Default)]
struct ModeStats {
    items: usize,
    exact_raw: usize,
    exact_practical: usize,
    gold_chars: usize,
    edit_raw: usize,
    edit_practical: usize,
    edit_top5_oracle: usize,
    // Per-item pairs for ratio-estimator cluster-robust 95% CI
    item_errors_raw: Vec<(usize, usize)>,
    item_errors_practical: Vec<(usize, usize)>,
    // Clause-level stats
    total_clauses: usize,
    aligned_clauses: usize,
    top1_hits: usize,
    top5_hits: usize,
    top10_hits: usize,
    top30_hits: usize,
    top1_error_clauses: usize,
    top1_error_top5_rescued: usize,
    non_style_error_clauses: usize,
    non_style_error_top5_rescued: usize,
    misaligned_groups: usize,
    misaligned_group_resize_top5_ok: usize,
    errors: Vec<ErrorRecord>,
    by_author: BTreeMap<(String, String), AuthorStats>,
}

#[derive(Debug, Default)]
struct AuthorStats {
    sentences: usize,
    gold_chars: usize,
    edit_raw: usize,
    edit_practical: usize,
    total_clauses: usize,
    top1_hits: usize,
    top5_hits: usize,
}

struct CliArgs {
    corpus: PathBuf,
    assets_dir: PathBuf,
    id_def: PathBuf,
    report: PathBuf,
    errors: PathBuf,
}

pub fn run_cli(args: &[String]) {
    let mut cfg = CliArgs {
        corpus: PathBuf::from("target/ime-eval/aozora_open_set.tsv"),
        assets_dir: PathBuf::from("target/momoji-assets/ime"),
        id_def: PathBuf::from("target/asset-cache/mozc/id.def"),
        report: PathBuf::from("target/ime-eval/report.md"),
        errors: PathBuf::from("target/ime-eval/error_cases.tsv"),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                print_help();
                return;
            }
            "--corpus" if i + 1 < args.len() => {
                cfg.corpus = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--assets-dir" if i + 1 < args.len() => {
                cfg.assets_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--id-def" if i + 1 < args.len() => {
                cfg.id_def = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--report" if i + 1 < args.len() => {
                cfg.report = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--errors" if i + 1 < args.len() => {
                cfg.errors = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            other => {
                eprintln!("[ime-eval] unknown or incomplete argument: {other}");
                print_help();
                std::process::exit(2);
            }
        }
    }

    let dict_path = cfg.assets_dir.join("momoji_mozc.bin");
    let conn_path = cfg.assets_dir.join("momoji_conn.bin");
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).unwrap_or_else(|e| {
        eprintln!(
            "[ime-eval] failed opening Mozc assets at {}: {e}",
            cfg.assets_dir.display()
        );
        std::process::exit(1);
    });
    let id_def = load_id_def(&cfg.id_def);
    let rows = load_corpus_tsv(&cfg.corpus).unwrap_or_else(|e| {
        eprintln!(
            "[ime-eval] failed loading corpus {}: {e}",
            cfg.corpus.display()
        );
        std::process::exit(1);
    });

    let empty_dict_dir = make_empty_cold_start_dir().unwrap_or_else(|e| {
        eprintln!("[ime-eval] failed creating temp cold-start dict dir: {e}");
        std::process::exit(1);
    });
    let user_store = UserDictionaryStore::open(&empty_dict_dir.path);
    assert_eq!(user_store.user_word_count(), 0);
    assert_eq!(user_store.learned_count(), 0);
    assert_eq!(user_store.bigram_count(), 0);
    let engine = ViterbiKkcEngine::new(Box::new(dict), user_store);

    let t0 = Instant::now();
    let sentence_all = evaluate_rows(&engine, &id_def, &rows, EvalMode::Sentence, |_| true);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let sentence_audit = evaluate_rows(&engine, &id_def, &rows, EvalMode::Sentence, |r| {
        r.audit_subset
    });
    let sentence_clean = evaluate_rows(&engine, &id_def, &rows, EvalMode::Sentence, |r| {
        !has_flag(&r.flags, "katakana_ruby") && !has_flag(&r.flags, "possible_ateji")
    });
    let mut sources: Vec<String> = rows
        .iter()
        .map(|r| r.source.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    sources.sort();
    let by_source: Vec<(String, ModeStats)> = if sources.len() > 1 {
        sources
            .into_iter()
            .map(|src| {
                let src_cmp = src.clone();
                let st = evaluate_rows(&engine, &id_def, &rows, EvalMode::Sentence, |r| {
                    r.source == src_cmp
                });
                (src, st)
            })
            .collect()
    } else {
        Vec::new()
    };
    let clause_nopunct = evaluate_rows(&engine, &id_def, &rows, EvalMode::ClauseNoPunct, |_| true);

    let report_md = render_report_markdown(
        &cfg,
        &rows,
        !id_def.is_empty(),
        elapsed_ms,
        &sentence_all,
        &sentence_audit,
        &sentence_clean,
        &by_source,
        &clause_nopunct,
    );
    write_text_file(&cfg.report, &report_md).unwrap_or_else(|e| {
        eprintln!(
            "[ime-eval] failed writing report {}: {e}",
            cfg.report.display()
        );
        std::process::exit(1);
    });

    let errors_tsv = render_errors_tsv(&sentence_all.errors);
    write_text_file(&cfg.errors, &errors_tsv).unwrap_or_else(|e| {
        eprintln!(
            "[ime-eval] failed writing errors TSV {}: {e}",
            cfg.errors.display()
        );
        std::process::exit(1);
    });

    let (raw_acc, raw_ci) = ratio_acc_and_ci95(&sentence_all.item_errors_raw);
    let (prac_acc, prac_ci) = ratio_acc_and_ci95(&sentence_all.item_errors_practical);
    let (np_raw_acc, np_raw_ci) = ratio_acc_and_ci95(&clause_nopunct.item_errors_raw);
    let (np_prac_acc, np_prac_ci) = ratio_acc_and_ci95(&clause_nopunct.item_errors_practical);
    eprintln!(
        "[ime-eval] evaluated {} sentences ({} chars, {} clauses) in {:.1} ms",
        sentence_all.items, sentence_all.gold_chars, sentence_all.total_clauses, elapsed_ms
    );
    eprintln!(
        "[ime-eval] sentence:       raw={:.2}% (±{:.2}%)  practical={:.2}% (±{:.2}%)  clause_top1={:.2}%  clause_top5={:.2}%",
        raw_acc * 100.0,
        raw_ci * 100.0,
        prac_acc * 100.0,
        prac_ci * 100.0,
        pct(sentence_all.top1_hits, sentence_all.total_clauses),
        pct(sentence_all.top5_hits, sentence_all.total_clauses),
    );
    eprintln!(
        "[ime-eval] clause_nopunct: raw={:.2}% (±{:.2}%)  practical={:.2}% (±{:.2}%)  clause_top1={:.2}%  clause_top5={:.2}%",
        np_raw_acc * 100.0,
        np_raw_ci * 100.0,
        np_prac_acc * 100.0,
        np_prac_ci * 100.0,
        pct(clause_nopunct.top1_hits, clause_nopunct.total_clauses),
        pct(clause_nopunct.top5_hits, clause_nopunct.total_clauses),
    );
    eprintln!(
        "[ime-eval] wrote {} and {}",
        cfg.report.display(),
        cfg.errors.display()
    );
}

fn print_help() {
    eprintln!("Usage: cargo run --release -p xtask -- ime-eval [options]");
    eprintln!("  --corpus <path>      Input 10-column TSV corpus");
    eprintln!("  --assets-dir <path>  Directory with momoji_mozc.bin and momoji_conn.bin");
    eprintln!("  --id-def <path>      Optional Mozc id.def for POS names");
    eprintln!("  --report <path>      Output Markdown report path");
    eprintln!("  --errors <path>      Output error cases TSV path");
}

struct TempDictDir {
    path: PathBuf,
}

impl Drop for TempDictDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_empty_cold_start_dir() -> std::io::Result<TempDictDir> {
    let dir = std::env::temp_dir().join(format!("momoji-ime-eval-cold-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(TempDictDir { path: dir })
}

fn write_text_file(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, content)
}

fn load_id_def(path: &Path) -> HashMap<usize, String> {
    let mut map = HashMap::new();
    let Ok(content) = fs::read_to_string(path) else {
        eprintln!(
            "[ime-eval] note: id.def not found at {}; POS names will use numeric IDs",
            path.display()
        );
        return map;
    };
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(id_s), Some(pos_s)) = (parts.next(), parts.next()) {
            if let Ok(id) = id_s.parse::<usize>() {
                map.insert(id, pos_s.to_string());
            }
        }
    }
    map
}

fn top_level_pos(pos_str: &str) -> &str {
    pos_str.split(',').next().unwrap_or(pos_str)
}

fn major_pos(pos_str: &str) -> &str {
    let mut commas = pos_str.match_indices(',').map(|(i, _)| i);
    let _first = commas.next();
    if let Some(second) = commas.next() {
        &pos_str[..second]
    } else {
        pos_str
    }
}

fn parse_spans_field(raw: &str) -> Result<Vec<GoldSpan>, String> {
    let mut spans = Vec::new();
    for part in raw.split('|') {
        let (surf, yomi) = part
            .split_once('=')
            .ok_or_else(|| format!("malformed span entry: {part:?}"))?;
        if surf.is_empty() || yomi.is_empty() {
            return Err(format!("empty surface/yomi in span: {part:?}"));
        }
        spans.push(GoldSpan {
            surface: surf.to_string(),
            yomi: yomi.to_string(),
        });
    }
    if spans.is_empty() {
        return Err("empty spans field".to_string());
    }
    Ok(spans)
}

fn load_corpus_tsv(path: &Path) -> Result<Vec<EvalRow>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 10 {
            return Err(format!(
                "line {} expected 10 TSV columns, got {}",
                idx + 1,
                cols.len()
            ));
        }
        let spans = parse_spans_field(cols[9]).map_err(|e| format!("line {}: {e}", idx + 1))?;
        let recon_yomi: String = spans.iter().map(|s| s.yomi.as_str()).collect();
        let recon_surf: String = spans.iter().map(|s| s.surface.as_str()).collect();
        if recon_yomi != cols[7] {
            return Err(format!(
                "line {} ({}): spans yomi mismatch",
                idx + 1,
                cols[0]
            ));
        }
        if recon_surf != cols[8] {
            return Err(format!(
                "line {} ({}): spans surface mismatch",
                idx + 1,
                cols[0]
            ));
        }
        let audit_subset = match cols[5] {
            "1" => true,
            "0" => false,
            other => return Err(format!("line {}: invalid audit_subset {other:?}", idx + 1)),
        };
        rows.push(EvalRow {
            id: cols[0].to_string(),
            work_id: cols[1].to_string(),
            author: cols[2].to_string(),
            title: cols[3].to_string(),
            source: cols[4].to_string(),
            audit_subset,
            flags: cols[6].to_string(),
            spans,
        });
    }
    Ok(rows)
}

fn has_flag(flags: &str, needle: &str) -> bool {
    flags.split(',').any(|f| f == needle)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    Sentence,
    ClauseNoPunct,
}

fn build_eval_items(row: &EvalRow, mode: EvalMode) -> Vec<(String, String, Vec<GoldSpan>)> {
    match mode {
        EvalMode::Sentence => {
            let mut slice = row.spans.as_slice();
            if slice.len() >= 2
                && slice
                    .first()
                    .is_some_and(|s| s.surface == "「" && s.yomi == "「")
                && slice
                    .last()
                    .is_some_and(|s| s.surface == "」" && s.yomi == "」")
            {
                slice = &slice[1..slice.len() - 1];
            }
            let yomi: String = slice.iter().map(|s| s.yomi.as_str()).collect();
            let surface: String = slice.iter().map(|s| s.surface.as_str()).collect();
            vec![(yomi, surface, slice.to_vec())]
        }
        EvalMode::ClauseNoPunct => {
            let mut out = Vec::new();
            let mut cur: Vec<GoldSpan> = Vec::new();
            let flush = |cur: &mut Vec<GoldSpan>,
                         out: &mut Vec<(String, String, Vec<GoldSpan>)>| {
                if cur.is_empty() {
                    return;
                }
                let surface: String = cur.iter().map(|s| s.surface.as_str()).collect();
                if surface.chars().count() >= MIN_CLAUSE_NOPUNCT_CHARS {
                    let yomi: String = cur.iter().map(|s| s.yomi.as_str()).collect();
                    out.push((yomi, surface, std::mem::take(cur)));
                } else {
                    cur.clear();
                }
            };
            for span in &row.spans {
                if matches!(
                    span.surface.as_str(),
                    "、" | "。" | "！" | "？" | "「" | "」"
                ) {
                    flush(&mut cur, &mut out);
                } else {
                    cur.push(span.clone());
                }
            }
            flush(&mut cur, &mut out);
            out
        }
    }
}

fn evaluate_rows<F>(
    engine: &ViterbiKkcEngine,
    id_def: &HashMap<usize, String>,
    rows: &[EvalRow],
    mode: EvalMode,
    predicate: F,
) -> ModeStats
where
    F: Fn(&EvalRow) -> bool,
{
    let mut stats = ModeStats::default();
    for row in rows {
        if !predicate(row) {
            continue;
        }
        let author_key = (row.author.clone(), row.title.clone());
        let items = build_eval_items(row, mode);
        if mode == EvalMode::Sentence {
            stats
                .by_author
                .entry(author_key.clone())
                .or_default()
                .sentences += 1;
        }
        for (idx, (yomi, gold_surface, spans)) in items.into_iter().enumerate() {
            let item_id = if mode == EvalMode::Sentence {
                row.id.clone()
            } else {
                format!("{}_c{}", row.id, idx + 1)
            };
            let clauses = engine.convert_sentence(&yomi);
            let pred_surface: String = clauses.iter().map(|c| c.current_surface()).collect();
            let gold_chars = gold_surface.chars().count();
            let edit_raw = levenshtein_chars(&pred_surface, &gold_surface);

            let (boundary_to_span, _offsets) = span_boundary_map(&spans);
            let mut practical_surface = String::with_capacity(pred_surface.len());
            let mut oracle_top5_surface = String::with_capacity(pred_surface.len());
            let mut item_total_clauses = 0usize;
            let mut item_top1 = 0usize;
            let mut item_top5 = 0usize;

            let mut byte_pos = 0usize;
            let mut c_idx = 0usize;
            while c_idx < clauses.len() {
                let c_start = byte_pos;
                let c_end = c_start + clauses[c_idx].yomi.len();
                let start_span = boundary_to_span.get(&c_start).copied();
                let end_span = boundary_to_span.get(&c_end).copied();

                if let (Some(s_start), Some(s_end)) = (start_span, end_span) {
                    let clause = &clauses[c_idx];
                    let clause_gold_spans = &spans[s_start..s_end];
                    let clause_gold: String = clause_gold_spans
                        .iter()
                        .map(|s| s.surface.as_str())
                        .collect();
                    let clause_pred = clause.current_surface();
                    let rank = clause
                        .candidates
                        .iter()
                        .position(|c| c.surface == clause_gold);

                    stats.total_clauses += 1;
                    stats.aligned_clauses += 1;
                    item_total_clauses += 1;
                    if rank == Some(0) {
                        stats.top1_hits += 1;
                        item_top1 += 1;
                    }
                    if rank.is_some_and(|r| r < 5) {
                        stats.top5_hits += 1;
                        item_top5 += 1;
                    }
                    if rank.is_some_and(|r| r < 10) {
                        stats.top10_hits += 1;
                    }
                    if rank.is_some() {
                        stats.top30_hits += 1;
                    }

                    let best_top5 = clause
                        .candidates
                        .iter()
                        .take(5)
                        .min_by_key(|c| levenshtein_chars(&c.surface, &clause_gold))
                        .map(|c| c.surface.as_str())
                        .unwrap_or(clause_pred);
                    oracle_top5_surface.push_str(best_top5);

                    if clause_pred == clause_gold {
                        practical_surface.push_str(clause_pred);
                    } else {
                        let cand_surfaces: Vec<&str> = clause
                            .candidates
                            .iter()
                            .map(|c| c.surface.as_str())
                            .collect();
                        let (cat, diag) = classify_aligned_clause_error(
                            clause_gold_spans,
                            &clause.yomi,
                            clause_pred,
                            &cand_surfaces,
                            &clause_gold,
                            &row.flags,
                            engine.dictionary.as_ref(),
                            id_def,
                        );
                        stats.top1_error_clauses += 1;
                        let rescued = rank.is_some_and(|r| r < 5);
                        if rescued {
                            stats.top1_error_top5_rescued += 1;
                        }
                        if cat != ErrorCategory::KanaKanjiStyle {
                            stats.non_style_error_clauses += 1;
                            if rescued {
                                stats.non_style_error_top5_rescued += 1;
                            }
                            practical_surface.push_str(clause_pred);
                        } else {
                            practical_surface.push_str(&clause_gold);
                        }
                        stats.errors.push(ErrorRecord {
                            id: item_id.clone(),
                            audit_subset: row.audit_subset,
                            author: row.author.clone(),
                            title: row.title.clone(),
                            flags: row.flags.clone(),
                            category: cat,
                            clause_yomi: clause.yomi.clone(),
                            pred: clause_pred.to_string(),
                            gold: clause_gold,
                            cand_rank: rank,
                            top5: clause
                                .candidates
                                .iter()
                                .take(5)
                                .map(|c| c.surface.clone())
                                .collect(),
                            diag,
                            sentence_yomi: yomi.clone(),
                            sentence_pred: pred_surface.clone(),
                            sentence_gold: gold_surface.clone(),
                            misaligned_clauses: 0,
                            resize_top5_hit: rescued,
                        });
                    }

                    byte_pos = c_end;
                    c_idx += 1;
                } else {
                    // Merge consecutive clauses until both boundaries align to gold spans.
                    let group_start_byte = c_start;
                    let group_start_idx = c_idx;
                    let mut group_end_byte = c_end;
                    c_idx += 1;
                    while c_idx < clauses.len() && !boundary_to_span.contains_key(&group_end_byte) {
                        group_end_byte += clauses[c_idx].yomi.len();
                        c_idx += 1;
                    }
                    let group_clauses = &clauses[group_start_idx..c_idx];
                    let n_group = group_clauses.len();
                    let group_yomi: String =
                        group_clauses.iter().map(|c| c.yomi.as_str()).collect();
                    let group_pred: String =
                        group_clauses.iter().map(|c| c.current_surface()).collect();
                    let group_gold_spans = match (
                        boundary_to_span.get(&group_start_byte).copied(),
                        boundary_to_span.get(&group_end_byte).copied(),
                    ) {
                        (Some(gs), Some(ge)) => &spans[gs..ge],
                        _ => &[][..],
                    };
                    let group_gold: String = group_gold_spans
                        .iter()
                        .map(|s| s.surface.as_str())
                        .collect();

                    stats.total_clauses += n_group;
                    item_total_clauses += n_group;
                    stats.top1_error_clauses += n_group;
                    stats.non_style_error_clauses += n_group;
                    stats.misaligned_groups += 1;

                    let resize_ok = oracle_resize_top5_reachable(engine, group_gold_spans);
                    if resize_ok {
                        stats.misaligned_group_resize_top5_ok += 1;
                    }

                    practical_surface.push_str(&group_pred);
                    oracle_top5_surface.push_str(&group_pred);

                    let first_top5: Vec<String> = group_clauses
                        .first()
                        .map(|c| {
                            c.candidates
                                .iter()
                                .take(5)
                                .map(|k| k.surface.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    let boundary_desc = group_clauses
                        .iter()
                        .map(|c| format!("{}→{}", c.yomi, c.current_surface()))
                        .collect::<Vec<_>>()
                        .join(" | ");
                    stats.errors.push(ErrorRecord {
                        id: item_id.clone(),
                        audit_subset: row.audit_subset,
                        author: row.author.clone(),
                        title: row.title.clone(),
                        flags: row.flags.clone(),
                        category: ErrorCategory::Segmentation,
                        clause_yomi: group_yomi,
                        pred: group_pred,
                        gold: group_gold,
                        cand_rank: None,
                        top5: first_top5,
                        diag: format!(
                            "misaligned_clauses={n_group}; resize_top5={resize_ok}; split=[{boundary_desc}]"
                        ),
                        sentence_yomi: yomi.clone(),
                        sentence_pred: pred_surface.clone(),
                        sentence_gold: gold_surface.clone(),
                        misaligned_clauses: n_group,
                        resize_top5_hit: resize_ok,
                    });

                    byte_pos = group_end_byte;
                }
            }

            let edit_practical = levenshtein_chars(&practical_surface, &gold_surface);
            let edit_top5 = levenshtein_chars(&oracle_top5_surface, &gold_surface);

            stats.items += 1;
            if edit_raw == 0 {
                stats.exact_raw += 1;
            }
            if edit_practical == 0 {
                stats.exact_practical += 1;
            }
            stats.gold_chars += gold_chars;
            stats.edit_raw += edit_raw;
            stats.edit_practical += edit_practical;
            stats.edit_top5_oracle += edit_top5;
            stats.item_errors_raw.push((edit_raw, gold_chars));
            stats
                .item_errors_practical
                .push((edit_practical, gold_chars));

            if mode == EvalMode::Sentence {
                let a = stats.by_author.entry(author_key.clone()).or_default();
                a.gold_chars += gold_chars;
                a.edit_raw += edit_raw;
                a.edit_practical += edit_practical;
                a.total_clauses += item_total_clauses;
                a.top1_hits += item_top1;
                a.top5_hits += item_top5;
            }
        }
    }
    stats
}

fn oracle_resize_top5_reachable(engine: &ViterbiKkcEngine, gold_spans: &[GoldSpan]) -> bool {
    if gold_spans.is_empty() {
        return false;
    }
    let mut checked_any = false;
    for span in gold_spans {
        if !contains_kanji(&span.surface) && !contains_katakana(&span.surface) {
            continue;
        }
        checked_any = true;
        let sub = engine.convert_sentence(&span.yomi);
        if sub.len() == 1 {
            let hit = sub[0]
                .candidates
                .iter()
                .take(5)
                .any(|c| c.surface == span.surface);
            if !hit {
                return false;
            }
        } else {
            let joined: String = sub.iter().map(|c| c.current_surface()).collect();
            if joined != span.surface {
                return false;
            }
        }
    }
    checked_any
}

fn span_boundary_map(spans: &[GoldSpan]) -> (HashMap<usize, usize>, Vec<usize>) {
    let mut map = HashMap::with_capacity(spans.len() + 1);
    let mut offsets = Vec::with_capacity(spans.len() + 1);
    let mut pos = 0usize;
    for (idx, span) in spans.iter().enumerate() {
        map.insert(pos, idx);
        offsets.push(pos);
        pos += span.yomi.len();
    }
    map.insert(pos, spans.len());
    offsets.push(pos);
    (map, offsets)
}

fn strip_common_affixes<'a>(pred: &'a str, gold: &'a str) -> (&'a str, &'a str) {
    let p_chars: Vec<(usize, char)> = pred.char_indices().collect();
    let g_chars: Vec<(usize, char)> = gold.char_indices().collect();
    let mut pre = 0usize;
    while pre < p_chars.len() && pre < g_chars.len() && p_chars[pre].1 == g_chars[pre].1 {
        pre += 1;
    }
    let mut suf = 0usize;
    while suf < p_chars.len() - pre
        && suf < g_chars.len() - pre
        && p_chars[p_chars.len() - 1 - suf].1 == g_chars[g_chars.len() - 1 - suf].1
    {
        suf += 1;
    }
    let p_start = p_chars.get(pre).map(|(i, _)| *i).unwrap_or(pred.len());
    let p_end = if suf == 0 {
        pred.len()
    } else {
        p_chars[p_chars.len() - suf].0
    };
    let g_start = g_chars.get(pre).map(|(i, _)| *i).unwrap_or(gold.len());
    let g_end = if suf == 0 {
        gold.len()
    } else {
        g_chars[g_chars.len() - suf].0
    };
    (&pred[p_start..p_end], &gold[g_start..g_end])
}

fn is_hiragana_char(ch: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&ch) || ch == 'ー' || ch == 'ゔ'
}

fn is_katakana_char(ch: char) -> bool {
    ('\u{30A1}'..='\u{30F6}').contains(&ch) || ch == 'ヴ'
}

fn is_kanji_char(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch) || matches!(ch, '々' | 'ヶ' | '〆')
}

fn contains_kanji(s: &str) -> bool {
    s.chars().any(is_kanji_char)
}

fn contains_katakana(s: &str) -> bool {
    s.chars().any(is_katakana_char)
}

fn is_kana_kanji_style_variation(pred: &str, gold: &str) -> bool {
    let (p_core, g_core) = strip_common_affixes(pred, gold);
    if p_core.is_empty() && g_core.is_empty() {
        return false;
    }
    // Katakana vs Kanji/Hiragana (e.g. フル vs 降る, ハズレ vs 外れ) is NEVER style noise.
    if contains_katakana(p_core) || contains_katakana(g_core) {
        return false;
    }
    // Case A: okurigana-only variation — stripping hiragana leaves the same non-empty kanji core.
    let p_kanji: String = p_core.chars().filter(|c| !is_hiragana_char(*c)).collect();
    let g_kanji: String = g_core.chars().filter(|c| !is_hiragana_char(*c)).collect();
    if !p_kanji.is_empty() && p_kanji == g_kanji {
        return true;
    }
    let p_all_kanji: String = pred.chars().filter(|c| !is_hiragana_char(*c)).collect();
    let g_all_kanji: String = gold.chars().filter(|c| !is_hiragana_char(*c)).collect();
    if !p_all_kanji.is_empty() && p_all_kanji == g_all_kanji {
        return true;
    }
    // Case B: one side is pure hiragana and the other contains kanji (and no punctuation).
    let p_pure_hira = !p_core.is_empty() && p_core.chars().all(is_hiragana_char);
    let g_pure_hira = !g_core.is_empty() && g_core.chars().all(is_hiragana_char);
    let p_has_kanji = contains_kanji(p_core);
    let g_has_kanji = contains_kanji(g_core);
    (p_pure_hira && g_has_kanji) || (g_pure_hira && p_has_kanji)
}

fn peel_matching_affix_spans(
    gold_spans: &[GoldSpan],
    pred: &str,
) -> (usize, usize, String, String, String) {
    let mut start_idx = 0usize;
    let mut end_idx = gold_spans.len();
    let mut pred_slice = pred;

    while start_idx < end_idx {
        let sp = &gold_spans[start_idx];
        if sp.surface == sp.yomi && pred_slice.starts_with(&sp.surface) {
            pred_slice = &pred_slice[sp.surface.len()..];
            start_idx += 1;
        } else {
            break;
        }
    }
    while end_idx > start_idx {
        let sp = &gold_spans[end_idx - 1];
        if sp.surface == sp.yomi && pred_slice.ends_with(&sp.surface) {
            pred_slice = &pred_slice[..pred_slice.len() - sp.surface.len()];
            end_idx -= 1;
        } else {
            break;
        }
    }

    let sliced = &gold_spans[start_idx..end_idx];
    let diff_yomi: String = sliced.iter().map(|s| s.yomi.as_str()).collect();
    let diff_gold: String = sliced.iter().map(|s| s.surface.as_str()).collect();
    if diff_yomi.is_empty() {
        let full_yomi: String = gold_spans.iter().map(|s| s.yomi.as_str()).collect();
        let full_gold: String = gold_spans.iter().map(|s| s.surface.as_str()).collect();
        return (0, gold_spans.len(), full_yomi, pred.to_string(), full_gold);
    }
    (
        start_idx,
        end_idx,
        diff_yomi,
        pred_slice.to_string(),
        diff_gold,
    )
}

fn format_pos_summary(tokens: &[&DictToken], id_def: &HashMap<usize, String>) -> String {
    let mut seen = BTreeMap::<String, i32>::new();
    for tok in tokens {
        let label = id_def
            .get(&tok.lid)
            .map(|s| format!("{}({})", major_pos(s), tok.lid))
            .unwrap_or_else(|| format!("{}", tok.lid));
        let entry = seen.entry(label).or_insert(tok.cost);
        if tok.cost < *entry {
            *entry = tok.cost;
        }
    }
    seen.into_iter()
        .map(|(lbl, cost)| format!("{lbl}:{cost}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn classify_pair_with_tokens(
    gold_toks: &[&DictToken],
    pred_toks: &[&DictToken],
    gold_surface_part: &str,
    pred_surface_part: &str,
    gold_in_top30: bool,
    id_def: &HashMap<usize, String>,
    context: &str,
) -> (ErrorCategory, String) {
    let gold_lids: HashSet<usize> = gold_toks.iter().map(|t| t.lid).collect();
    let pred_lids: HashSet<usize> = pred_toks.iter().map(|t| t.lid).collect();
    let lids_disjoint = gold_lids.is_disjoint(&pred_lids);

    let (major_disjoint, top_disjoint) = if id_def.is_empty() {
        (lids_disjoint, lids_disjoint)
    } else {
        let g_maj: HashSet<&str> = gold_toks
            .iter()
            .filter_map(|t| id_def.get(&t.lid).map(|s| major_pos(s)))
            .collect();
        let p_maj: HashSet<&str> = pred_toks
            .iter()
            .filter_map(|t| id_def.get(&t.lid).map(|s| major_pos(s)))
            .collect();
        let maj_d = if g_maj.is_empty() || p_maj.is_empty() {
            lids_disjoint
        } else {
            g_maj.is_disjoint(&p_maj)
        };
        let g_top: HashSet<&str> = gold_toks
            .iter()
            .filter_map(|t| id_def.get(&t.lid).map(|s| top_level_pos(s)))
            .collect();
        let p_top: HashSet<&str> = pred_toks
            .iter()
            .filter_map(|t| id_def.get(&t.lid).map(|s| top_level_pos(s)))
            .collect();
        let top_d = if g_top.is_empty() || p_top.is_empty() {
            maj_d
        } else {
            g_top.is_disjoint(&p_top)
        };
        (maj_d, top_d)
    };

    let kata_script_mismatch =
        contains_katakana(gold_surface_part) != contains_katakana(pred_surface_part);
    let is_true_missing_pos =
        lids_disjoint && (top_disjoint || (major_disjoint && kata_script_mismatch));

    let g_sum = format_pos_summary(gold_toks, id_def);
    let p_sum = format_pos_summary(pred_toks, id_def);
    if is_true_missing_pos {
        (
            ErrorCategory::MissingPos,
            format!("{context} gold=[{g_sum}] pred=[{p_sum}]"),
        )
    } else if !gold_in_top30 {
        (
            ErrorCategory::CandidatePruningOrRerank,
            format!("{context} gold_not_in_top30; gold=[{g_sum}] pred=[{p_sum}]"),
        )
    } else if lids_disjoint && major_disjoint {
        (
            ErrorCategory::HomophoneSamePos,
            format!("{context}; pos_subtype_diff gold=[{g_sum}] pred=[{p_sum}]"),
        )
    } else {
        (
            ErrorCategory::HomophoneSamePos,
            format!("{context} gold=[{g_sum}] pred=[{p_sum}]"),
        )
    }
}

#[allow(clippy::too_many_arguments)] // error classifier takes clause slices and dict lookup context
fn classify_aligned_clause_error(
    gold_spans: &[GoldSpan],
    clause_yomi: &str,
    pred_surface: &str,
    candidate_surfaces: &[&str],
    gold_surface: &str,
    row_flags: &str,
    dict: &dyn KkcDictionary,
    id_def: &HashMap<usize, String>,
) -> (ErrorCategory, String) {
    let gold_in_top30 = candidate_surfaces.contains(&gold_surface);

    if is_kana_kanji_style_variation(pred_surface, gold_surface) {
        return (
            ErrorCategory::KanaKanjiStyle,
            format!("style_diff pred={pred_surface} gold={gold_surface}"),
        );
    }

    let (_start_idx, end_idx, diff_yomi, diff_pred, diff_gold) =
        peel_matching_affix_spans(gold_spans, pred_surface);
    let diff_tokens = dict.lookup_exact(&diff_yomi, 256);
    let gold_toks: Vec<&DictToken> = diff_tokens
        .iter()
        .filter(|t| t.surface == diff_gold)
        .collect();
    let pred_toks: Vec<&DictToken> = diff_tokens
        .iter()
        .filter(|t| t.surface == diff_pred)
        .collect();

    if !gold_toks.is_empty() && !pred_toks.is_empty() {
        return classify_pair_with_tokens(
            &gold_toks,
            &pred_toks,
            &diff_gold,
            &diff_pred,
            gold_in_top30,
            id_def,
            &format!("diff={diff_yomi}"),
        );
    }

    // Try extending with 1..=3 trailing matching hiragana spans to catch Mozc verb/adj stems
    // split by NDL (e.g. `注=つ` + `い=い` -> `注い=つい` vs `継い=つい`).
    if end_idx < gold_spans.len() {
        let mut ext_yomi = diff_yomi.clone();
        let mut ext_gold = diff_gold.clone();
        let mut ext_pred = diff_pred.clone();
        for offset in 0..3 {
            let Some(tail) = gold_spans.get(end_idx + offset) else {
                break;
            };
            if tail.surface != tail.yomi || !tail.surface.chars().all(is_hiragana_char) {
                break;
            }
            ext_yomi.push_str(&tail.yomi);
            ext_gold.push_str(&tail.surface);
            ext_pred.push_str(&tail.surface);
            let ext_tokens = dict.lookup_exact(&ext_yomi, 256);
            let eg: Vec<&DictToken> = ext_tokens
                .iter()
                .filter(|t| t.surface == ext_gold)
                .collect();
            let ep: Vec<&DictToken> = ext_tokens
                .iter()
                .filter(|t| t.surface == ext_pred)
                .collect();
            if !eg.is_empty() && !ep.is_empty() {
                return classify_pair_with_tokens(
                    &eg,
                    &ep,
                    &ext_gold,
                    &ext_pred,
                    gold_in_top30,
                    id_def,
                    &format!("ext_diff={ext_yomi}"),
                );
            }
        }
    }

    // Try full clause lookup if peeled diff was not an exact pair.
    if diff_yomi != clause_yomi {
        let full_tokens = dict.lookup_exact(clause_yomi, 256);
        let fg: Vec<&DictToken> = full_tokens
            .iter()
            .filter(|t| t.surface == gold_surface)
            .collect();
        let fp: Vec<&DictToken> = full_tokens
            .iter()
            .filter(|t| t.surface == pred_surface)
            .collect();
        if !fg.is_empty() && !fp.is_empty() {
            return classify_pair_with_tokens(
                &fg,
                &fp,
                gold_surface,
                pred_surface,
                gold_in_top30,
                id_def,
                &format!("full={clause_yomi}"),
            );
        }
    }

    // Case: gold entry exists in dict, but pred surface is not a single dict entry (split / kata OOV).
    if !gold_toks.is_empty() && pred_toks.is_empty() {
        let g_sum = format_pos_summary(&gold_toks, id_def);
        if !gold_in_top30 {
            return (
                ErrorCategory::CandidatePruningOrRerank,
                format!("diff={diff_yomi} gold_not_in_top30; gold=[{g_sum}] pred_oov_or_split={diff_pred}"),
            );
        }
        return (
            ErrorCategory::Segmentation,
            format!("internal_split_or_kata_oov diff={diff_yomi} gold=[{g_sum}] pred={diff_pred}"),
        );
    }

    // Case: gold multi-morpheme phrase wasn't found as a single dict entry.
    // Check each atomic kanji/katakana span (allowing 1..=3 following hiragana okurigana spans).
    let mut missing_atoms = Vec::new();
    let mut present_atoms: Vec<(String, String, Vec<DictToken>)> = Vec::new();
    for (idx, sp) in gold_spans.iter().enumerate() {
        if !contains_kanji(&sp.surface) && !contains_katakana(&sp.surface) {
            continue;
        }
        let toks = dict.lookup_exact(&sp.yomi, 256);
        let has_exact = toks.iter().any(|t| t.surface == sp.surface);
        if has_exact {
            present_atoms.push((sp.surface.clone(), sp.yomi.clone(), toks));
            continue;
        }
        let mut found_ext = None;
        let mut ext_yomi = sp.yomi.clone();
        let mut ext_surf = sp.surface.clone();
        for offset in 1..=3 {
            let Some(tail) = gold_spans.get(idx + offset) else {
                break;
            };
            if tail.surface != tail.yomi || !tail.surface.chars().all(is_hiragana_char) {
                break;
            }
            ext_yomi.push_str(&tail.yomi);
            ext_surf.push_str(&tail.surface);
            let ext_toks = dict.lookup_exact(&ext_yomi, 256);
            if ext_toks.iter().any(|t| t.surface == ext_surf) {
                found_ext = Some((ext_surf.clone(), ext_yomi.clone(), ext_toks));
                break;
            }
        }
        if let Some(hit) = found_ext {
            present_atoms.push(hit);
        } else {
            missing_atoms.push(format!("{}={}", sp.surface, sp.yomi));
        }
    }
    if !missing_atoms.is_empty() {
        // If ViterbiKkcEngine actually generated gold_surface inside Top-30, the morphemes
        // exist in Mozc (e.g. conjugated verb stem or compound split differently from NDL).
        if gold_in_top30 {
            return (
                ErrorCategory::HomophoneSamePos,
                format!(
                    "in_top30_stem_or_compound missing_atom=[{}]",
                    missing_atoms.join(",")
                ),
            );
        }
        let subtype =
            if has_flag(row_flags, "possible_ateji") || has_flag(row_flags, "katakana_ruby") {
                "ateji_or_katakana_ruby"
            } else {
                "dict_oov"
            };
        return (
            ErrorCategory::MissingWordOrOov,
            format!("{subtype} missing=[{}]", missing_atoms.join(",")),
        );
    }

    // All atomic kanji/katakana spans exist in dict. If diff itself had zero gold entries,
    // distinguish pruning vs homophone using the first differing atomic span.
    for (surf, yomi, toks) in &present_atoms {
        if pred_surface.contains(surf.as_str()) {
            continue;
        }
        let g_toks: Vec<&DictToken> = toks.iter().filter(|t| t.surface == *surf).collect();
        let g_sum = format_pos_summary(&g_toks, id_def);
        if !gold_in_top30 {
            return (
                ErrorCategory::CandidatePruningOrRerank,
                format!("atom={surf}={yomi} gold_not_in_top30; gold=[{g_sum}]"),
            );
        }
        return (
            ErrorCategory::HomophoneSamePos,
            format!("multi_morph atom={surf}={yomi} gold=[{g_sum}]"),
        );
    }

    if !gold_in_top30 {
        (
            ErrorCategory::CandidatePruningOrRerank,
            format!("diff={diff_yomi} multi_morph gold_not_in_top30"),
        )
    } else {
        (
            ErrorCategory::HomophoneSamePos,
            format!("diff={diff_yomi} fallback_homophone"),
        )
    }
}

fn levenshtein_chars(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let m = ac.len();
    let n = bc.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        let ai = ac[i - 1];
        for j in 1..=n {
            let cost = usize::from(ai != bc[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn pct(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        (num as f64 / den as f64) * 100.0
    }
}

/// Ratio-estimator cluster-robust accuracy and 95% CI half-width across items.
fn ratio_acc_and_ci95(pairs: &[(usize, usize)]) -> (f64, f64) {
    let m = pairs.len();
    if m == 0 {
        return (0.0, 0.0);
    }
    let total_e: f64 = pairs.iter().map(|&(e, _)| e as f64).sum();
    let total_n: f64 = pairs.iter().map(|&(_, n)| n as f64).sum();
    if total_n == 0.0 {
        return (0.0, 0.0);
    }
    let r_hat = total_e / total_n;
    let acc = 1.0 - r_hat;
    if m < 2 {
        return (acc, 0.0);
    }
    let sum_sq: f64 = pairs
        .iter()
        .map(|&(e, n)| {
            let d = (e as f64) - r_hat * (n as f64);
            d * d
        })
        .sum();
    let se = ((m as f64 / (m - 1) as f64) * sum_sq).sqrt() / total_n;
    (acc, 1.96 * se)
}

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

#[allow(clippy::too_many_arguments)] // report renderer accepts precomputed summary structs
fn render_report_markdown(
    cfg: &CliArgs,
    rows: &[EvalRow],
    has_id_def: bool,
    elapsed_ms: f64,
    sent_all: &ModeStats,
    sent_audit: &ModeStats,
    sent_clean: &ModeStats,
    by_source: &[(String, ModeStats)],
    clause_np: &ModeStats,
) -> String {
    let mut out = String::new();
    let n_authors = rows
        .iter()
        .map(|r| r.author.as_str())
        .collect::<HashSet<_>>()
        .len();
    let n_audit = rows.iter().filter(|r| r.audit_subset).count();
    let n_dialogue = rows
        .iter()
        .filter(|r| has_flag(&r.flags, "dialogue"))
        .count();
    let n_kata_ruby = rows
        .iter()
        .filter(|r| has_flag(&r.flags, "katakana_ruby"))
        .count();
    let n_ateji = rows
        .iter()
        .filter(|r| has_flag(&r.flags, "possible_ateji"))
        .count();

    let _ = writeln!(
        out,
        "# Momoji IME Open-Set Quantitative Blind Benchmark Report\n"
    );
    let _ = writeln!(out, "## 1. 語料與評測設定\n");
    let _ = writeln!(out, "- **語料檔**：`{}`", cfg.corpus.display());
    let _ = writeln!(
        out,
        "- **辭典資產**：`{}`（純冷啟動：空使用者辭典與空學習表）",
        cfg.assets_dir.display()
    );
    let _ = writeln!(
        out,
        "- **`id.def` 品詞對照**：{}",
        if has_id_def {
            "已載入"
        } else {
            "未載入（使用數字 ID）"
        }
    );
    let _ = writeln!(
        out,
        "- **樣本規模**：{} 句（{} 位不同作者）、人工深核子集 {} 句、總字數 {} 字、總文節數 {} 個",
        sent_all.items, n_authors, n_audit, sent_all.gold_chars, sent_all.total_clauses
    );
    let _ = writeln!(out, "- **語料標記統計**：含對話引號 {n_dialogue} 句、含片假名ルビ {n_kata_ruby} 句、疑似當て字 {n_ateji} 句");
    let _ = writeln!(
        out,
        "- **整句冷啟動耗時**：{:.1} ms（{:.2} ms/句）\n",
        elapsed_ms,
        elapsed_ms / sent_all.items.max(1) as f64
    );

    let _ = writeln!(out, "## 2. 雙模式與子集總體指標（含 95% 信賴區間）\n");
    let _ = writeln!(
        out,
        "| 模式／子集 | 句／子句數 | 總字數 | 1-best 嚴格字元正確率 (95% CI) | 1-best 實用字元正確率 (扣表記ゆれ) | 整句完全一致率 (嚴格 / 實用) | Top-5 理論上限字元正確率 |"
    );
    let _ = writeln!(out, "| :--- | ---: | ---: | ---: | ---: | ---: | ---: |");
    let mut table_rows: Vec<(String, &ModeStats)> = vec![
        (
            format!("`sentence`（全體 {} 句・主指標）", sent_all.items),
            sent_all,
        ),
        (
            format!("`sentence`（`audit_subset` {} 句）", sent_audit.items),
            sent_audit,
        ),
        (
            "`sentence`（排除片假名ルビ／當て字）".to_string(),
            sent_clean,
        ),
    ];
    for (src, st) in by_source {
        let note = if src == "aozora_ruby" {
            "原生ルビ對照組"
        } else {
            "來源子集"
        };
        table_rows.push((format!("`sentence`（`source={src}` {note}）"), st));
    }
    table_rows.push((
        "`clause_nopunct`（無句尾標點壓力對照）".to_string(),
        clause_np,
    ));
    for (label, st) in table_rows {
        let (ra, rci) = ratio_acc_and_ci95(&st.item_errors_raw);
        let (pa, pci) = ratio_acc_and_ci95(&st.item_errors_practical);
        let t5_char = (1.0 - st.edit_top5_oracle as f64 / st.gold_chars.max(1) as f64) * 100.0;
        let _ = writeln!(
            out,
            "| {label} | {} | {} | **{:.2}%** (±{:.2}%) | **{:.2}%** (±{:.2}%) | {:.2}% / {:.2}% | {:.2}% |",
            st.items,
            st.gold_chars,
            ra * 100.0,
            rci * 100.0,
            pa * 100.0,
            pci * 100.0,
            pct(st.exact_raw, st.items),
            pct(st.exact_practical, st.items),
            t5_char
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## 3. 文節級候選涵蓋率與 Top-5 救回率\n");
    let _ = writeln!(
        out,
        "| 模式 | 文節數 | 邊界對齊率 | Top-1 | Top-5 | Top-10 | Top-30 | Top-1 錯字 Top-5 救回率 (全部 / 非表記ゆれ) | 錯切區段調邊界後 Top-5 可達率 |"
    );
    let _ = writeln!(
        out,
        "| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for (label, st) in [
        ("`sentence`（全體）", sent_all),
        ("`sentence`（audit 200）", sent_audit),
        ("`clause_nopunct`", clause_np),
    ] {
        let _ = writeln!(
            out,
            "| {label} | {} | {:.2}% | {:.2}% | **{:.2}%** | {:.2}% | {:.2}% | {:.2}% / {:.2}% | {:.2}% ({}/{}) |",
            st.total_clauses,
            pct(st.aligned_clauses, st.total_clauses),
            pct(st.top1_hits, st.total_clauses),
            pct(st.top5_hits, st.total_clauses),
            pct(st.top10_hits, st.total_clauses),
            pct(st.top30_hits, st.total_clauses),
            pct(st.top1_error_top5_rescued, st.top1_error_clauses),
            pct(st.non_style_error_top5_rescued, st.non_style_error_clauses),
            pct(st.misaligned_group_resize_top5_ok, st.misaligned_groups),
            st.misaligned_group_resize_top5_ok,
            st.misaligned_groups
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## 4. 6 類機制化錯誤分類佔比（`sentence` 全體）\n");
    render_taxonomy_table(&mut out, sent_all);
    let _ = writeln!(out, "\n### 4b. `clause_nopunct` 錯誤分類對照\n");
    render_taxonomy_table(&mut out, clause_np);

    let _ = writeln!(out, "\n## 5. 各作者／作品拆解（`sentence` 全體）\n");
    let _ = writeln!(
        out,
        "| 作者 | 作品 | 句數 | 字數 | 嚴格字元正確率 | 實用字元正確率 | 文節 Top-1 | 文節 Top-5 |"
    );
    let _ = writeln!(
        out,
        "| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for ((author, title), a) in &sent_all.by_author {
        let ra = (1.0 - a.edit_raw as f64 / a.gold_chars.max(1) as f64) * 100.0;
        let pa = (1.0 - a.edit_practical as f64 / a.gold_chars.max(1) as f64) * 100.0;
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {:.2}% | {:.2}% | {:.2}% | {:.2}% |",
            md_escape(author),
            md_escape(title),
            a.sentences,
            a.gold_chars,
            ra,
            pa,
            pct(a.top1_hits, a.total_clauses),
            pct(a.top5_hits, a.total_clauses),
        );
    }

    let _ = writeln!(
        out,
        "\n## 6. 各類別代表性錯例（`sentence` 模式，每類前 {} 筆）\n",
        MAX_EXAMPLES_PER_CATEGORY
    );
    for cat in ErrorCategory::ALL {
        let matches: Vec<&ErrorRecord> = sent_all
            .errors
            .iter()
            .filter(|e| e.category == cat)
            .collect();
        let _ = writeln!(out, "### {}（共 {} 件）\n", cat.label_zh(), matches.len());
        if matches.is_empty() {
            let _ = writeln!(out, "_無此類錯誤。_\n");
            continue;
        }
        let _ = writeln!(
            out,
            "| ID | audit | 讀音 | 預測 | 金標準 | 排名 | Top-5 候選 | 診斷 |"
        );
        let _ = writeln!(
            out,
            "| :--- | :---: | :--- | :--- | :--- | :---: | :--- | :--- |"
        );
        for e in matches.iter().take(MAX_EXAMPLES_PER_CATEGORY) {
            let rank_s = match e.cand_rank {
                Some(r) => format!("{}", r + 1),
                None => "-".to_string(),
            };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} | {} |",
                e.id,
                if e.audit_subset { "✓" } else { "" },
                md_escape(&e.clause_yomi),
                md_escape(&e.pred),
                md_escape(&e.gold),
                rank_s,
                md_escape(&e.top5.join(" / ")),
                md_escape(&e.diag),
            );
        }
        let _ = writeln!(out);
    }

    out
}

fn render_taxonomy_table(out: &mut String, st: &ModeStats) {
    let mut counts: BTreeMap<ErrorCategory, (usize, usize)> = BTreeMap::new();
    for cat in ErrorCategory::ALL {
        counts.insert(cat, (0, 0));
    }
    for e in &st.errors {
        let entry = counts.entry(e.category).or_default();
        entry.0 += 1;
        let rescued = if e.category == ErrorCategory::Segmentation && e.misaligned_clauses > 0 {
            e.resize_top5_hit
        } else {
            e.cand_rank.is_some_and(|r| r < 5)
        };
        if rescued {
            entry.1 += 1;
        }
    }
    let total_events: usize = counts.values().map(|v| v.0).sum();
    let non_style_events: usize = counts
        .iter()
        .filter(|(c, _)| **c != ErrorCategory::KanaKanjiStyle)
        .map(|(_, v)| v.0)
        .sum();

    let _ = writeln!(
        out,
        "| 錯誤類別 | 件數 | 佔全部錯誤 | 佔非表記ゆれ真錯誤 | Top-5 救回／調邊界可達率 |"
    );
    let _ = writeln!(out, "| :--- | ---: | ---: | ---: | ---: |");
    for cat in ErrorCategory::ALL {
        let (cnt, res) = counts.get(&cat).copied().unwrap_or((0, 0));
        let non_style_pct = if cat == ErrorCategory::KanaKanjiStyle {
            "-".to_string()
        } else {
            format!("{:.1}%", pct(cnt, non_style_events))
        };
        let _ = writeln!(
            out,
            "| {} | {} | {:.1}% | {} | {:.1}% ({}/{}) |",
            cat.label_zh(),
            cnt,
            pct(cnt, total_events),
            non_style_pct,
            pct(res, cnt),
            res,
            cnt
        );
    }
    let _ = writeln!(
        out,
        "| **合計** | **{}** | **100.0%** | **非表記ゆれ {} 件** | - |",
        total_events, non_style_events
    );
}

fn render_errors_tsv(errors: &[ErrorRecord]) -> String {
    let mut out = String::from(
        "id\taudit_subset\tauthor\ttitle\tflags\tcategory\tclause_yomi\tpred\tgold\tcand_rank\ttop5\tdiag\tsentence_yomi\tsentence_pred\tsentence_gold\n",
    );
    for e in errors {
        let rank_s = e.cand_rank.map(|r| (r + 1).to_string()).unwrap_or_default();
        let sanitize = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            sanitize(&e.id),
            if e.audit_subset { "1" } else { "0" },
            sanitize(&e.author),
            sanitize(&e.title),
            sanitize(&e.flags),
            e.category.key(),
            sanitize(&e.clause_yomi),
            sanitize(&e.pred),
            sanitize(&e.gold),
            rank_s,
            sanitize(&e.top5.join("|")),
            sanitize(&e.diag),
            sanitize(&e.sentence_yomi),
            sanitize(&e.sentence_pred),
            sanitize(&e.sentence_gold),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use momoji::ime::mozc_dict::PosRole;

    struct MockDict {
        entries: HashMap<String, Vec<DictToken>>,
    }

    impl MockDict {
        fn with_tokens(tokens: Vec<(&str, &str, usize, i32)>) -> Self {
            let mut entries: HashMap<String, Vec<DictToken>> = HashMap::new();
            for (yomi, surface, lid, cost) in tokens {
                entries
                    .entry(yomi.to_string())
                    .or_default()
                    .push(DictToken {
                        yomi: yomi.to_string(),
                        surface: surface.to_string(),
                        lid,
                        rid: lid,
                        cost,
                        role: PosRole::Content,
                        comment: None,
                    });
            }
            Self { entries }
        }
    }

    impl KkcDictionary for MockDict {
        fn pos_count(&self) -> usize {
            3000
        }

        fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
            self.entries
                .get(yomi)
                .map(|v| v.iter().take(max_results).cloned().collect())
                .unwrap_or_default()
        }

        fn lookup_common_prefixes(
            &self,
            _text: &str,
            _start_byte: usize,
            _max_chars: usize,
            _per_reading_limit: usize,
        ) -> Vec<DictToken> {
            Vec::new()
        }

        fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
            0
        }

        fn pos_role(&self, _lid: usize) -> PosRole {
            PosRole::Content
        }
    }

    #[test]
    fn levenshtein_chars_handles_multibyte_japanese() {
        assert_eq!(levenshtein_chars("雨が降る", "雨が降る"), 0);
        assert_eq!(levenshtein_chars("雨がフル", "雨が降る"), 2);
        assert_eq!(levenshtein_chars("こと", "事"), 2);
        assert_eq!(levenshtein_chars("早い", "速い"), 1);
    }

    #[test]
    fn spans_parse_and_alignment_detects_misaligned_clause() {
        let spans = parse_spans_field("今日=きょう|は=は|雨=あめ").unwrap();
        let (map, offsets) = span_boundary_map(&spans);
        assert_eq!(offsets.len(), 4);
        assert_eq!(map.get(&0), Some(&0));
        assert_eq!(map.get(&"きょう".len()), Some(&1));
        assert!(!map.contains_key(&"きょ".len()));
    }

    #[test]
    fn kana_kanji_style_accepts_hira_kanji_and_rejects_katakana_and_homophones() {
        assert!(is_kana_kanji_style_variation("こと", "事"));
        assert!(is_kana_kanji_style_variation("いる", "居る"));
        assert!(is_kana_kanji_style_variation("現れる", "現われる"));
        // Must NEVER treat katakana vs kanji or kanji homophones as style noise!
        assert!(!is_kana_kanji_style_variation("フル", "降る"));
        assert!(!is_kana_kanji_style_variation("ハズレ", "外れ"));
        assert!(!is_kana_kanji_style_variation("早い", "速い"));
        assert!(!is_kana_kanji_style_variation("橋", "箸"));
    }

    #[test]
    fn classifier_distinguishes_missing_pos_homophone_oov_and_pruning() {
        let dict = MockDict::with_tokens(vec![
            ("ふる", "フル", 1931, 3080),
            ("ふる", "降る", 837, 3411),
            ("はし", "橋", 1851, 3200),
            ("はし", "箸", 1851, 3500),
        ]);
        let mut id_def = HashMap::new();
        id_def.insert(1931, "名詞,形容動詞語幹,*,*".to_string());
        id_def.insert(837, "動詞,自立,*,*".to_string());
        id_def.insert(1851, "名詞,一般,*,*".to_string());

        let (cat_pos, _) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "降る".to_string(),
                yomi: "ふる".to_string(),
            }],
            "ふる",
            "フル",
            &["フル", "降る"],
            "降る",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_pos, ErrorCategory::MissingPos);

        let (cat_homo, _) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "箸".to_string(),
                yomi: "はし".to_string(),
            }],
            "はし",
            "橋",
            &["橋", "箸"],
            "箸",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_homo, ErrorCategory::HomophoneSamePos);

        let (cat_prune, _) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "箸".to_string(),
                yomi: "はし".to_string(),
            }],
            "はし",
            "橋",
            &["橋"],
            "箸",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_prune, ErrorCategory::CandidatePruningOrRerank);

        let (cat_oov, _) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "幻蒼術".to_string(),
                yomi: "げんそうじゅつ".to_string(),
            }],
            "げんそうじゅつ",
            "ゲンソウジュツ",
            &["ゲンソウジュツ"],
            "幻蒼術",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_oov, ErrorCategory::MissingWordOrOov);
    }

    #[test]
    fn classifier_handles_noun_subtype_katakana_pos_and_verb_stem_okurigana() {
        let dict = MockDict::with_tokens(vec![
            ("こうじょう", "工場", 1851, 3929),
            ("こうじょう", "向上", 1841, 3291),
            ("はずれ", "外れ", 1931, 4306),
            ("はずれ", "ハズレ", 1851, 5204),
            ("つい", "注い", 701, 4100),
            ("つい", "継い", 701, 3800),
        ]);
        let mut id_def = HashMap::new();
        id_def.insert(1851, "名詞,一般,*,*".to_string());
        id_def.insert(1841, "名詞,サ変接続,*,*".to_string());
        id_def.insert(1931, "名詞,形容動詞語幹,*,*".to_string());
        id_def.insert(701, "動詞,自立,*,*".to_string());

        // Same top-level POS (名詞,一般 vs 名詞,サ変接続) -> HomophoneSamePos, not MissingPos.
        let (cat_noun_sub, diag_sub) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "工場".to_string(),
                yomi: "こうじょう".to_string(),
            }],
            "こうじょう",
            "向上",
            &["向上", "工場"],
            "工場",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_noun_sub, ErrorCategory::HomophoneSamePos);
        assert!(diag_sub.contains("pos_subtype_diff"));

        // Katakana noun vs kanji na-adjective stem -> preserves true MissingPos.
        let (cat_hazure, _) = classify_aligned_clause_error(
            &[GoldSpan {
                surface: "外れ".to_string(),
                yomi: "はずれ".to_string(),
            }],
            "はずれ",
            "ハズレ",
            &["ハズレ", "外れ"],
            "外れ",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_hazure, ErrorCategory::MissingPos);

        // NDL splits verb stem `注=つ` from `い=い`; okurigana extension matches Mozc `注い/継い`.
        let (cat_stem, diag_stem) = classify_aligned_clause_error(
            &[
                GoldSpan {
                    surface: "注".to_string(),
                    yomi: "つ".to_string(),
                },
                GoldSpan {
                    surface: "い".to_string(),
                    yomi: "い".to_string(),
                },
                GoldSpan {
                    surface: "だ".to_string(),
                    yomi: "だ".to_string(),
                },
            ],
            "ついだ",
            "継いだ",
            &["継いだ", "注いだ"],
            "注いだ",
            "",
            &dict,
            &id_def,
        );
        assert_eq!(cat_stem, ErrorCategory::HomophoneSamePos);
        assert!(diag_stem.contains("ext_diff=つい"));
    }
}
