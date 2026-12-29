//! Mechanistic 6-category clause error classifier backed by dictionary and POS lookups.

use super::corpus::has_flag;
use super::{ErrorCategory, GoldSpan};
use momoji::ime::mozc_dict::{DictToken, KkcDictionary};
use std::collections::{BTreeMap, HashMap, HashSet};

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

pub(super) fn contains_kanji(s: &str) -> bool {
    s.chars().any(is_kanji_char)
}

pub(super) fn contains_katakana(s: &str) -> bool {
    s.chars().any(is_katakana_char)
}

pub(super) fn is_kana_kanji_style_variation(pred: &str, gold: &str) -> bool {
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
pub(super) fn classify_aligned_clause_error(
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
