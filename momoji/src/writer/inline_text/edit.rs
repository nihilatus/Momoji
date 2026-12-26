//! Caret snapping/stepping, rewrite-based edit planner, word-class helper,
//! and lookup-target extraction for [`ProjectedParagraph`].

use super::codec::contains_ruby_forbidden_char;
use super::model::{InlineRun, ProjectedParagraph};
use crate::writer::cjk_rules::{next_cluster_end, prev_cluster_start, snap_to_cluster_boundary};
use std::ops::Range;

/// Character class shared by word navigation and lookup-target extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordCharClass {
    Newline,
    Whitespace,
    Kanji,
    Hiragana,
    Katakana,
    LatinDigit,
    Punctuation,
}

impl WordCharClass {
    pub(crate) fn is_word(self) -> bool {
        matches!(
            self,
            Self::Kanji | Self::Hiragana | Self::Katakana | Self::LatinDigit
        )
    }
}

pub(crate) fn classify_cluster(cluster: &str) -> WordCharClass {
    let Some(ch) = cluster.chars().next() else {
        return WordCharClass::Punctuation;
    };
    if ch == '\n' {
        return WordCharClass::Newline;
    }
    if ch.is_whitespace() || ch == '\u{3000}' {
        return WordCharClass::Whitespace;
    }
    let cp = ch as u32;
    if (0x3041..=0x309F).contains(&cp) {
        return WordCharClass::Hiragana;
    }
    if (0x30A0..=0x30FF).contains(&cp) || (0xFF66..=0xFF9F).contains(&cp) {
        return WordCharClass::Katakana;
    }
    if (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2EBEF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || matches!(ch, '々' | '〆' | '〇')
    {
        return WordCharClass::Kanji;
    }
    if ch.is_ascii_alphanumeric() {
        return WordCharClass::LatinDigit;
    }
    WordCharClass::Punctuation
}

/// Atomic single-paragraph rewrite produced by the edit planner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedParagraphEdit {
    pub raw_span: Range<usize>,
    pub replacement: String,
    pub post_cursor: usize,
}

/// Resolved dictionary/Ruby lookup target inside a paragraph body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupTarget {
    pub visible_text: String,
    pub existing_ruby: Option<String>,
    pub raw_range: Range<usize>,
    pub from_selection: bool,
}

impl ProjectedParagraph<'_> {
    /// Snaps a paragraph-relative raw byte offset to a valid editable caret
    /// stop (idempotent), enforcing the External Boundary Stop Invariant:
    /// - Inside/on Ruby `raw_range`:
    ///   - `raw_offset <= base_range.start` -> `raw_range.start` (outside `｜`).
    ///   - `raw_offset >= base_range.end` -> `raw_range.end` (outside `》`).
    ///   - `base_range.start < raw_offset < base_range.end` -> backward to base
    ///     cluster start, mapping `base_range.start` to `raw_range.start`.
    pub fn snap_raw_offset_to_editable(&self, raw_offset: usize) -> usize {
        let raw = self.raw_text();
        let offset = raw_offset.min(raw.len());
        if self.is_plain_identity() {
            return snap_to_cluster_boundary(raw, offset);
        }
        for run in self.runs() {
            match run {
                InlineRun::Plain { raw_range } => {
                    if offset >= raw_range.start && offset < raw_range.end {
                        let local = snap_to_cluster_boundary(
                            &raw[raw_range.clone()],
                            offset - raw_range.start,
                        );
                        return raw_range.start + local;
                    }
                }
                InlineRun::Ruby {
                    raw_range,
                    base_range,
                    ..
                } => {
                    if offset >= raw_range.start && offset < raw_range.end {
                        if offset <= base_range.start {
                            return raw_range.start;
                        }
                        if offset >= base_range.end {
                            return raw_range.end;
                        }
                        let local = snap_to_cluster_boundary(
                            &raw[base_range.clone()],
                            offset - base_range.start,
                        );
                        let snapped = base_range.start + local;
                        return if snapped == base_range.start {
                            raw_range.start
                        } else {
                            snapped
                        };
                    }
                }
            }
        }
        offset
    }

    /// Steps `dir` editable visible clusters from `raw_offset` along
    /// [`Self::editable_caret_stops`], skipping Ruby delimiters and readings.
    /// Returns `None` when stepping past either end of the paragraph.
    pub fn step_editable_cluster(&self, raw_offset: usize, dir: isize) -> Option<usize> {
        let raw = self.raw_text();
        let pos = self.snap_raw_offset_to_editable(raw_offset);
        if self.is_plain_identity() {
            if dir == 0 {
                return Some(pos);
            }
            let steps = dir.unsigned_abs();
            let mut cur = pos;
            if dir > 0 {
                for _ in 0..steps {
                    if cur >= raw.len() {
                        return None;
                    }
                    cur = next_cluster_end(raw, cur);
                }
            } else {
                for _ in 0..steps {
                    if cur == 0 {
                        return None;
                    }
                    cur = prev_cluster_start(raw, cur);
                }
            }
            return Some(cur);
        }
        let stops = self.editable_caret_stops();
        let idx = stops
            .binary_search(&pos)
            .unwrap_or_else(|i| i.min(stops.len().saturating_sub(1)));
        let target = idx.checked_add_signed(dir)?;
        stops.get(target).copied()
    }
}

/// Unwraps a Ruby span crossed by the left edge `start` of a cross-boundary
/// edit, returning `(expanded_start, surviving_plain_base_prefix)`.
pub(crate) fn unwrap_left_boundary<'a>(
    projected: &ProjectedParagraph<'a>,
    start: usize,
) -> (usize, &'a str) {
    let raw = projected.raw_text();
    for run in projected.runs() {
        if let InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        } = run
        {
            if raw_range.start <= start && start < raw_range.end {
                if base_range.start < start && start < base_range.end {
                    return (raw_range.start, &raw[base_range.start..start]);
                }
                if start <= base_range.start {
                    return (raw_range.start, "");
                }
                return (raw_range.end, "");
            }
        }
    }
    (start, "")
}

/// Unwraps a Ruby span crossed by the right edge `end` of a cross-boundary
/// edit, returning `(expanded_end, surviving_plain_base_suffix)`.
pub(crate) fn unwrap_right_boundary<'a>(
    projected: &ProjectedParagraph<'a>,
    end: usize,
) -> (usize, &'a str) {
    let raw = projected.raw_text();
    for run in projected.runs() {
        if let InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        } = run
        {
            if raw_range.start < end && end <= raw_range.end {
                if base_range.start < end && end < base_range.end {
                    return (raw_range.end, &raw[end..base_range.end]);
                }
                if end <= base_range.start {
                    return (raw_range.start, "");
                }
                return (raw_range.end, "");
            }
        }
    }
    (end, "")
}

fn trim_boundary_ruby_delimiters(
    projected: &ProjectedParagraph<'_>,
    mut start: usize,
    mut end: usize,
) -> (usize, usize) {
    for run in projected.runs() {
        if let InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        } = run
        {
            if start < raw_range.end && end > raw_range.start {
                if end <= base_range.start {
                    end = raw_range.start.max(start);
                } else if start >= base_range.end {
                    start = raw_range.end.min(end);
                }
            }
        }
    }
    (start, end)
}

fn plan_insertion_at(
    projected: &ProjectedParagraph<'_>,
    raw_cursor: usize,
    replacement: &str,
) -> PlannedParagraphEdit {
    let raw = projected.raw_text();
    let pos = projected.snap_raw_offset_to_editable(raw_cursor);
    if !replacement.is_empty() && contains_ruby_forbidden_char(replacement) {
        for run in projected.runs() {
            if let InlineRun::Ruby {
                raw_range,
                base_range,
                ..
            } = run
            {
                if base_range.start < pos && pos < base_range.end {
                    let prefix = &raw[base_range.start..pos];
                    let suffix = &raw[pos..base_range.end];
                    let mut out =
                        String::with_capacity(prefix.len() + replacement.len() + suffix.len());
                    out.push_str(prefix);
                    out.push_str(replacement);
                    out.push_str(suffix);
                    return PlannedParagraphEdit {
                        raw_span: raw_range.clone(),
                        replacement: out,
                        post_cursor: raw_range.start + prefix.len() + replacement.len(),
                    };
                }
            }
        }
    }
    PlannedParagraphEdit {
        raw_span: pos..pos,
        replacement: replacement.to_string(),
        post_cursor: pos + replacement.len(),
    }
}

/// Plans an atomic single-paragraph replacement that preserves Ruby syntax
/// invariants and never silently destroys unselected base characters.
pub fn plan_replacement(
    projected: &ProjectedParagraph<'_>,
    raw_range: Range<usize>,
    replacement: &str,
) -> PlannedParagraphEdit {
    let raw = projected.raw_text();
    let len = raw.len();
    let start = raw_range.start.min(len);
    let end = raw_range.end.min(len).max(start);

    if projected.is_plain_identity() {
        return PlannedParagraphEdit {
            raw_span: start..end,
            replacement: replacement.to_string(),
            post_cursor: start + replacement.len(),
        };
    }
    if start == end {
        return plan_insertion_at(projected, start, replacement);
    }

    let (start, end) = trim_boundary_ruby_delimiters(projected, start, end);
    if start >= end {
        return plan_insertion_at(projected, start, replacement);
    }

    // Check if the trimmed range sits wholly within a single Ruby span.
    for run in projected.runs() {
        if let InlineRun::Ruby {
            raw_range: r,
            base_range: b,
            ..
        } = run
        {
            if start >= r.start && end <= r.end {
                let sel_start = start.max(b.start).min(b.end);
                let sel_end = end.max(b.start).min(b.end);
                if sel_start == b.start && sel_end == b.end {
                    return PlannedParagraphEdit {
                        raw_span: r.clone(),
                        replacement: replacement.to_string(),
                        post_cursor: r.start + replacement.len(),
                    };
                }
                if contains_ruby_forbidden_char(replacement) {
                    let prefix = &raw[b.start..sel_start];
                    let suffix = &raw[sel_end..b.end];
                    let mut out =
                        String::with_capacity(prefix.len() + replacement.len() + suffix.len());
                    out.push_str(prefix);
                    out.push_str(replacement);
                    out.push_str(suffix);
                    return PlannedParagraphEdit {
                        raw_span: r.clone(),
                        replacement: out,
                        post_cursor: r.start + prefix.len() + replacement.len(),
                    };
                }
                let removed_len = sel_end - sel_start;
                let new_b_end = b.end - removed_len + replacement.len();
                let new_r_end = r.end - removed_len + replacement.len();
                let raw_after = sel_start + replacement.len();
                let post_cursor = if raw_after <= b.start {
                    r.start
                } else if raw_after >= new_b_end {
                    new_r_end
                } else {
                    raw_after
                };
                return PlannedParagraphEdit {
                    raw_span: sel_start..sel_end,
                    replacement: replacement.to_string(),
                    post_cursor,
                };
            }
        }
    }

    // Cross-boundary edit: expand over partially intersected Ruby spans and
    // preserve their unselected base prefix/suffix as plain text.
    let (span_start, prefix) = unwrap_left_boundary(projected, start);
    let (span_end, suffix) = unwrap_right_boundary(projected, end);
    let mut out = String::with_capacity(prefix.len() + replacement.len() + suffix.len());
    out.push_str(prefix);
    out.push_str(replacement);
    out.push_str(suffix);
    PlannedParagraphEdit {
        raw_span: span_start..span_end,
        replacement: out,
        post_cursor: span_start + prefix.len() + replacement.len(),
    }
}

/// Plans deletion of `raw_range` inside `projected`.
pub fn plan_deletion(
    projected: &ProjectedParagraph<'_>,
    raw_range: Range<usize>,
) -> PlannedParagraphEdit {
    plan_replacement(projected, raw_range, "")
}

/// Plans insertion of `inserted` at `raw_cursor` inside `projected`.
pub fn plan_insert(
    projected: &ProjectedParagraph<'_>,
    raw_cursor: usize,
    inserted: &str,
) -> PlannedParagraphEdit {
    plan_replacement(projected, raw_cursor..raw_cursor, inserted)
}

/// Plans a single-cluster Backspace at `raw_cursor`, or `None` at paragraph start.
pub fn plan_backspace(
    projected: &ProjectedParagraph<'_>,
    raw_cursor: usize,
) -> Option<PlannedParagraphEdit> {
    let pos = projected.snap_raw_offset_to_editable(raw_cursor);
    let prev = projected.step_editable_cluster(pos, -1)?;
    Some(plan_deletion(projected, prev..pos))
}

/// Plans a single-cluster Forward Delete at `raw_cursor`, or `None` at paragraph end.
pub fn plan_forward_delete(
    projected: &ProjectedParagraph<'_>,
    raw_cursor: usize,
) -> Option<PlannedParagraphEdit> {
    let pos = projected.snap_raw_offset_to_editable(raw_cursor);
    let next = projected.step_editable_cluster(pos, 1)?;
    Some(plan_deletion(projected, pos..next))
}

pub(crate) fn is_plain_cluster(projected: &ProjectedParagraph<'_>, raw_start: usize) -> bool {
    for run in projected.runs() {
        if let InlineRun::Ruby { base_range, .. } = run {
            if raw_start >= base_range.start && raw_start < base_range.end {
                return false;
            }
        }
    }
    true
}

/// Resolves the dictionary/Ruby lookup target from the current selection or
/// caret position inside `projected`.
pub fn extract_lookup_target(
    projected: &ProjectedParagraph<'_>,
    rel_cursor: usize,
    rel_selection: Option<Range<usize>>,
) -> Option<LookupTarget> {
    let raw = projected.raw_text();
    let len = raw.len();

    // 1. Active non-empty selection.
    if let Some(sel) = rel_selection {
        let s0 = sel.start.min(len);
        let e0 = sel.end.min(len).max(s0);
        if s0 < e0 {
            let (mut s, mut e) = trim_boundary_ruby_delimiters(projected, s0, e0);
            if s >= e {
                return None;
            }
            // Expand full-base Ruby selections to encompass delimiters.
            for run in projected.runs() {
                if let InlineRun::Ruby {
                    raw_range: r,
                    base_range: b,
                    ..
                } = run
                {
                    if s <= b.start && e >= b.end {
                        s = s.min(r.start);
                        e = e.max(r.end);
                    }
                }
            }
            let mut visible_text = String::new();
            let mut intersected_runs = 0usize;
            let mut single_ruby_reading: Option<&str> = None;
            for run in projected.runs() {
                let b = run.base_range();
                let bs = b.start.max(s);
                let be = b.end.min(e);
                if bs < be {
                    visible_text.push_str(&raw[bs..be]);
                    intersected_runs += 1;
                    if let InlineRun::Ruby {
                        raw_range: r,
                        ruby_range,
                        ..
                    } = run
                    {
                        if s <= r.start && e >= r.end {
                            single_ruby_reading = Some(&raw[ruby_range.clone()]);
                        }
                    }
                }
            }
            if visible_text.is_empty() {
                return None;
            }
            let existing_ruby = (intersected_runs == 1)
                .then_some(single_ruby_reading)
                .flatten()
                .map(str::to_string);
            return Some(LookupTarget {
                visible_text,
                existing_ruby,
                raw_range: s..e,
                from_selection: true,
            });
        }
    }

    // 2. Cursor inside or touching an existing Ruby span.
    let pos = projected.snap_raw_offset_to_editable(rel_cursor);
    if let Some(InlineRun::Ruby {
        raw_range,
        base_range,
        ruby_range,
    }) = projected.ruby_run_at(pos)
    {
        return Some(LookupTarget {
            visible_text: raw[base_range.clone()].to_string(),
            existing_ruby: Some(raw[ruby_range.clone()].to_string()),
            raw_range: raw_range.clone(),
            from_selection: false,
        });
    }

    // 3. Plain word run at or immediately before `pos`.
    let clusters = projected.visible_clusters();
    if clusters.is_empty() {
        return None;
    }
    let stops = projected.editable_caret_stops();
    let stop_idx = stops
        .binary_search(&pos)
        .unwrap_or_else(|i| i.min(clusters.len()));

    let seed = if stop_idx < clusters.len()
        && is_plain_cluster(projected, clusters[stop_idx].raw_start)
        && classify_cluster(clusters[stop_idx].text).is_word()
    {
        stop_idx
    } else if stop_idx > 0
        && is_plain_cluster(projected, clusters[stop_idx - 1].raw_start)
        && classify_cluster(clusters[stop_idx - 1].text).is_word()
    {
        stop_idx - 1
    } else {
        return None;
    };

    let target_class = classify_cluster(clusters[seed].text);
    let mut lo = seed;
    while lo > 0
        && is_plain_cluster(projected, clusters[lo - 1].raw_start)
        && classify_cluster(clusters[lo - 1].text) == target_class
    {
        lo -= 1;
    }
    let mut hi = seed;
    while hi + 1 < clusters.len()
        && is_plain_cluster(projected, clusters[hi + 1].raw_start)
        && classify_cluster(clusters[hi + 1].text) == target_class
    {
        hi += 1;
    }

    let raw_range = clusters[lo].raw_start..clusters[hi].raw_end;
    Some(LookupTarget {
        visible_text: raw[raw_range.clone()].to_string(),
        existing_ruby: None,
        raw_range,
        from_selection: false,
    })
}
