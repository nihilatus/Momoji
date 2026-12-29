//! Evaluation loop executing `ViterbiKkcEngine` against gold spans and computing clause metrics.

use super::classify::{classify_aligned_clause_error, contains_kanji, contains_katakana};
use super::corpus::{build_eval_items, span_boundary_map};
use super::{ErrorCategory, ErrorRecord, EvalMode, EvalRow, GoldSpan, ModeStats};
use momoji::ime::ViterbiKkcEngine;
use std::collections::HashMap;

pub(super) fn evaluate_rows<F>(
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
                            engine.dictionary(),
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

pub(super) fn levenshtein_chars(a: &str, b: &str) -> usize {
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
