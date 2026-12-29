//! Offline Open-Set IME quantitative blind benchmark (`cargo xtask ime-eval`).
//!
//! Evaluates the exact unmodified `ViterbiKkcEngine` in cold-start mode
//! (`UserDictionaryStore` opened on an empty temporary directory) against a real-assets Mozc dictionary
//! and a ruby-derived TSV corpus with atomic `(surface, yomi)` gold spans.
//! Reports Top-1 / Top-5 candidate coverage, dual input modes (`sentence` vs
//! `clause_nopunct`), cluster-robust 95% confidence intervals, and a
//! 6-category mechanistic error taxonomy grounded directly in dictionary and
//! `id.def` lookups.

mod classify;
mod corpus;
mod report;
mod runner;
#[cfg(test)]
mod tests;

use corpus::{has_flag, load_corpus_tsv, load_id_def};
use momoji::ime::mozc_dict::MozcMmapDictionary;
use momoji::ime::{UserDictionaryStore, ViterbiKkcEngine};
use report::{pct, ratio_acc_and_ci95, render_errors_tsv, render_report_markdown};
use runner::evaluate_rows;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    Sentence,
    ClauseNoPunct,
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
