//! Corpus TSV loading, Mozc `id.def` lookup table parsing, and eval item splitting.

use super::{EvalMode, EvalRow, GoldSpan};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const MIN_CLAUSE_NOPUNCT_CHARS: usize = 4;

pub(super) fn load_id_def(path: &Path) -> HashMap<usize, String> {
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

pub(super) fn parse_spans_field(raw: &str) -> Result<Vec<GoldSpan>, String> {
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

pub(super) fn load_corpus_tsv(path: &Path) -> Result<Vec<EvalRow>, String> {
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

pub(super) fn has_flag(flags: &str, needle: &str) -> bool {
    flags.split(',').any(|f| f == needle)
}

pub(super) fn build_eval_items(
    row: &EvalRow,
    mode: EvalMode,
) -> Vec<(String, String, Vec<GoldSpan>)> {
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

pub(super) fn span_boundary_map(spans: &[GoldSpan]) -> (HashMap<usize, usize>, Vec<usize>) {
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
