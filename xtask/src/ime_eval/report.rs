//! Markdown benchmark report and TSV error case rendering plus cluster-robust CI statistics.

use super::corpus::has_flag;
use super::{CliArgs, ErrorCategory, ErrorRecord, EvalRow, ModeStats};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

const MAX_EXAMPLES_PER_CATEGORY: usize = 15;

pub(super) fn pct(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        (num as f64 / den as f64) * 100.0
    }
}

/// Ratio-estimator cluster-robust accuracy and 95% CI half-width across items.
pub(super) fn ratio_acc_and_ci95(pairs: &[(usize, usize)]) -> (f64, f64) {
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
pub(super) fn render_report_markdown(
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

pub(super) fn render_errors_tsv(errors: &[ErrorRecord]) -> String {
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
