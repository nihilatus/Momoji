//! Zero-reflow post-pass Ruby annotation placement (`AnnotationTrack`).
//!
//! Base glyphs are always laid out first without reading Ruby strings.
//! This module gathers placed base items for each `InlineRun::Ruby`, splits
//! spans that wrap across multiple columns/lines proportionally with split
//! kinsoku (JLREQ §3.3.8), sizes short spans to cover their base range
//! (1-2-1 均等割り付け), clamps each segment strictly inside the body track
//! bounds, and resolves same-unit adjacent overlaps without ever moving a
//! base glyph.

use super::model::{
    AnnotationTrack, PlacedHorizontalItem, PlacedRubyAnnotation, PlacedVerticalItem,
};
use crate::writer::cjk_rules::{
    char_roles_for_cluster, DEFAULT_TYPESET_METRICS, NO_LINE_START, RUBY_VERTICAL_CELL_STEP_RATIO,
};
use crate::writer::inline_text::{InlineRun, ProjectedParagraph};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Bundled horizontal track parameters for [`build_horizontal_annotations`].
#[derive(Debug, Clone, Copy)]
pub(super) struct HorizontalAnnotationSpec {
    pub(super) max_width: f32,
    pub(super) font_size_px: f32,
    pub(super) font_scale: f32,
}

#[derive(Debug, Clone, Copy)]
struct PlacedSpanItem {
    local_unit: u32,
    rel_start_byte: u32,
    rel_end_byte: u32,
    axis_start: f32,
    axis_end: f32,
}

#[derive(Debug, Clone, Copy)]
struct BaseUnitSegment {
    local_unit: u32,
    base_cluster_count: usize,
    base_start_byte: u32,
    base_end_byte: u32,
    base_axis_start: f32,
    base_axis_end: f32,
}

fn partition_ruby_clusters(
    ruby_clusters: &[(usize, usize, &str)],
    weights: &[usize],
) -> Vec<Range<usize>> {
    let total_ruby = ruby_clusters.len();
    let seg_count = weights.len();
    if seg_count == 0 {
        return Vec::new();
    }
    if seg_count == 1 {
        return std::iter::once(0..total_ruby).collect();
    }
    let total_weight: usize = weights.iter().sum::<usize>().max(1);
    let is_valid_split = |k: usize| {
        k == total_ruby || !char_roles_for_cluster(ruby_clusters[k].2).contains(NO_LINE_START)
    };
    let mut out = Vec::with_capacity(seg_count);
    let mut used = 0usize;
    let mut cum_weight = 0usize;
    for (i, &w) in weights.iter().enumerate() {
        cum_weight += w;
        let remaining_segs = seg_count - 1 - i;
        let end = if i + 1 == seg_count {
            total_ruby
        } else {
            let (min_end, max_end) = if total_ruby >= seg_count {
                (used + 1, total_ruby - remaining_segs)
            } else {
                (used, total_ruby)
            };
            let ideal_num = (cum_weight as u64)
                .saturating_mul(total_ruby as u64)
                .saturating_add((total_weight as u64) / 2);
            let ideal_end = usize::try_from(ideal_num / (total_weight as u64))
                .unwrap_or(max_end)
                .clamp(min_end, max_end);
            if is_valid_split(ideal_end) {
                ideal_end
            } else {
                // Keep sokuon/prolonged mark with its preceding kana on ties;
                // shift other NO_LINE_START marks (e.g. palatalized ゃ/ゅ/ょ) forward
                // by moving the split backward.
                let prefer_fwd = matches!(ruby_clusters[ideal_end].2, "っ" | "ッ" | "ー" | "ｰ");
                let mut chosen = ideal_end;
                for d in 1..=max_end.saturating_sub(min_end) {
                    let back = ideal_end.checked_sub(d).filter(|&k| k >= min_end);
                    let fwd = ideal_end.checked_add(d).filter(|&k| k <= max_end);
                    let (first, second) = if prefer_fwd { (fwd, back) } else { (back, fwd) };
                    if let Some(k) = first.filter(|&k| is_valid_split(k)) {
                        chosen = k;
                        break;
                    }
                    if let Some(k) = second.filter(|&k| is_valid_split(k)) {
                        chosen = k;
                        break;
                    }
                }
                chosen
            }
        };
        out.push(used..end);
        used = end;
    }
    out
}

fn clamp_centered_span(
    base_start: f32,
    base_end: f32,
    natural_len: f32,
    track_min: f32,
    track_max: f32,
) -> (f32, f32) {
    let track_len = (track_max - track_min).max(0.0);
    if natural_len >= track_len {
        return (track_min, track_max);
    }
    let center = 0.5 * (base_start + base_end);
    let start = (center - 0.5 * natural_len).clamp(track_min, track_max - natural_len);
    (start, start + natural_len)
}

struct CandidateRuby {
    ann: PlacedRubyAnnotation,
    natural_len: f32,
}

fn sweep_non_overlapping(group: &mut [CandidateRuby], track_min: f32, track_max: f32) {
    // Symmetric push-apart, then forward/backward clamp sweep.
    for i in 1..group.len() {
        if group[i].ann.axis_start < group[i - 1].ann.axis_end {
            let shift = 0.5 * (group[i - 1].ann.axis_end - group[i].ann.axis_start);
            group[i - 1].ann.axis_start -= shift;
            group[i - 1].ann.axis_end -= shift;
            group[i].ann.axis_start += shift;
            group[i].ann.axis_end += shift;
        }
    }
    if group[0].ann.axis_start < track_min {
        let len = group[0].ann.axis_end - group[0].ann.axis_start;
        group[0].ann.axis_start = track_min;
        group[0].ann.axis_end = track_min + len;
    }
    for i in 1..group.len() {
        if group[i].ann.axis_start < group[i - 1].ann.axis_end {
            let len = group[i].ann.axis_end - group[i].ann.axis_start;
            group[i].ann.axis_start = group[i - 1].ann.axis_end;
            group[i].ann.axis_end = group[i].ann.axis_start + len;
        }
    }
    let last_idx = group.len() - 1;
    if group[last_idx].ann.axis_end > track_max {
        let len = group[last_idx].ann.axis_end - group[last_idx].ann.axis_start;
        group[last_idx].ann.axis_end = track_max;
        group[last_idx].ann.axis_start = (track_max - len).max(track_min);
    }
    for i in (0..last_idx).rev() {
        if group[i].ann.axis_end > group[i + 1].ann.axis_start {
            let len = group[i].ann.axis_end - group[i].ann.axis_start;
            group[i].ann.axis_end = group[i + 1].ann.axis_start;
            group[i].ann.axis_start = (group[i].ann.axis_end - len).max(track_min);
        }
    }
}

fn resolve_same_unit_collisions(rubies: &mut [CandidateRuby], track_min: f32, track_max: f32) {
    rubies.sort_by(|a, b| {
        a.ann
            .local_unit
            .cmp(&b.ann.local_unit)
            .then_with(|| a.ann.base_start_byte.cmp(&b.ann.base_start_byte))
            .then_with(|| a.ann.ruby_start_byte.cmp(&b.ann.ruby_start_byte))
    });
    let track_len = (track_max - track_min).max(0.0);
    let mut g_start = 0usize;
    while g_start < rubies.len() {
        let unit = rubies[g_start].ann.local_unit;
        let mut g_end = g_start + 1;
        while g_end < rubies.len() && rubies[g_end].ann.local_unit == unit {
            g_end += 1;
        }
        let group = &mut rubies[g_start..g_end];
        if group.len() > 1 {
            let total_len: f32 = group
                .iter()
                .map(|c| (c.ann.axis_end - c.ann.axis_start).max(0.0))
                .sum();
            let total_nat: f32 = group
                .iter()
                .map(|c| {
                    let cur = (c.ann.axis_end - c.ann.axis_start).max(0.0);
                    c.natural_len.clamp(0.0, cur)
                })
                .sum();
            if total_len > track_len && total_len > 0.0 {
                if total_nat > track_len && total_nat > 0.0 {
                    // Even unpadded ruby widths exceed the track: compress by natural_len.
                    let scale = track_len / total_nat;
                    let mut cursor = track_min;
                    for c in group.iter_mut() {
                        let cur = (c.ann.axis_end - c.ann.axis_start).max(0.0);
                        let len = c.natural_len.clamp(0.0, cur) * scale;
                        c.ann.axis_start = cursor;
                        cursor = (cursor + len).min(track_max);
                        c.ann.axis_end = cursor;
                    }
                    if let Some(last) = group.last_mut() {
                        last.ann.axis_end = track_max;
                    }
                } else {
                    // Shrink only 1-2-1 padding slack toward each center before sweeping.
                    let total_pad = (total_len - total_nat).max(0.0);
                    let keep_ratio = if total_pad > 0.0 {
                        ((track_len - total_nat).max(0.0) / total_pad).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    for c in group.iter_mut() {
                        let cur = (c.ann.axis_end - c.ann.axis_start).max(0.0);
                        let min_len = c.natural_len.clamp(0.0, cur);
                        let pad = cur - min_len;
                        if pad > 0.0 {
                            let center = 0.5 * (c.ann.axis_start + c.ann.axis_end);
                            let target = min_len + pad * keep_ratio;
                            c.ann.axis_start = center - 0.5 * target;
                            c.ann.axis_end = center + 0.5 * target;
                        }
                    }
                    sweep_non_overlapping(group, track_min, track_max);
                }
            } else {
                // Absorb pairwise overlaps by shrinking padded 1-2-1 spans symmetrically first.
                for i in 1..group.len() {
                    let mut overlap = group[i - 1].ann.axis_end - group[i].ann.axis_start;
                    if overlap <= 0.0 {
                        continue;
                    }
                    let prev_cur =
                        (group[i - 1].ann.axis_end - group[i - 1].ann.axis_start).max(0.0);
                    let prev_min = group[i - 1].natural_len.clamp(0.0, prev_cur);
                    let trim_prev = overlap.min((prev_cur - prev_min) * 0.5);
                    if trim_prev > 0.0 {
                        group[i - 1].ann.axis_start += trim_prev;
                        group[i - 1].ann.axis_end -= trim_prev;
                        overlap -= trim_prev;
                    }
                    if overlap > 0.0 {
                        let curr_cur = (group[i].ann.axis_end - group[i].ann.axis_start).max(0.0);
                        let curr_min = group[i].natural_len.clamp(0.0, curr_cur);
                        let trim_curr = overlap.min((curr_cur - curr_min) * 0.5);
                        if trim_curr > 0.0 {
                            group[i].ann.axis_start += trim_curr;
                            group[i].ann.axis_end -= trim_curr;
                        }
                    }
                }
                sweep_non_overlapping(group, track_min, track_max);
            }
        }
        g_start = g_end;
    }
}

fn build_annotations_common(
    projected: &ProjectedParagraph<'_>,
    items: &[PlacedSpanItem],
    font_scale: f32,
    track_min: f32,
    track_max: f32,
    mut measure_part_len: impl FnMut(&[(usize, usize, &str)]) -> f32,
) -> Option<Box<AnnotationTrack>> {
    if !projected.has_ruby() || !font_scale.is_finite() || font_scale <= 0.0 || items.is_empty() {
        return None;
    }
    let raw = projected.raw_text();
    let mut item_cursor = 0usize;
    let mut rubies: Vec<CandidateRuby> = Vec::new();
    let mut segments: Vec<BaseUnitSegment> = Vec::new();
    let mut weights: Vec<usize> = Vec::new();
    let mut ruby_clusters: Vec<(usize, usize, &str)> = Vec::new();

    for run in projected.runs() {
        let InlineRun::Ruby {
            base_range,
            ruby_range,
            ..
        } = run
        else {
            continue;
        };
        let b_start = base_range.start as u32;
        let b_end = base_range.end as u32;
        while item_cursor < items.len() && items[item_cursor].rel_start_byte < b_start {
            item_cursor += 1;
        }
        let span_start = item_cursor;
        while item_cursor < items.len() && items[item_cursor].rel_start_byte < b_end {
            item_cursor += 1;
        }
        let span = &items[span_start..item_cursor];
        if span.is_empty() {
            continue;
        }

        segments.clear();
        weights.clear();
        for &it in span {
            match segments.last_mut() {
                Some(seg) if seg.local_unit == it.local_unit => {
                    seg.base_cluster_count += 1;
                    seg.base_end_byte = it.rel_end_byte;
                    seg.base_axis_start = seg.base_axis_start.min(it.axis_start);
                    seg.base_axis_end = seg.base_axis_end.max(it.axis_end);
                }
                _ => {
                    segments.push(BaseUnitSegment {
                        local_unit: it.local_unit,
                        base_cluster_count: 1,
                        base_start_byte: it.rel_start_byte,
                        base_end_byte: it.rel_end_byte,
                        base_axis_start: it.axis_start,
                        base_axis_end: it.axis_end,
                    });
                }
            }
        }
        for seg in &segments {
            weights.push(seg.base_cluster_count);
        }

        ruby_clusters.clear();
        let ruby_text = &raw[ruby_range.clone()];
        for (rel, cluster) in ruby_text.grapheme_indices(true) {
            let abs_start = ruby_range.start + rel;
            ruby_clusters.push((abs_start, abs_start + cluster.len(), cluster));
        }
        if ruby_clusters.is_empty() {
            continue;
        }

        let partitions = partition_ruby_clusters(&ruby_clusters, &weights);
        for (seg, part_range) in segments.iter().zip(partitions) {
            if part_range.is_empty() {
                continue;
            }
            let part = &ruby_clusters[part_range];
            let natural_len = measure_part_len(part).max(0.0);
            let effective_len = natural_len.max((seg.base_axis_end - seg.base_axis_start).max(0.0));
            let (axis_start, axis_end) = clamp_centered_span(
                seg.base_axis_start,
                seg.base_axis_end,
                effective_len,
                track_min,
                track_max,
            );
            rubies.push(CandidateRuby {
                ann: PlacedRubyAnnotation {
                    local_unit: seg.local_unit,
                    axis_start,
                    axis_end,
                    font_scale,
                    base_start_byte: seg.base_start_byte,
                    base_end_byte: seg.base_end_byte,
                    ruby_start_byte: u32::try_from(part[0].0).expect("ruby byte offset fits u32"),
                    ruby_end_byte: u32::try_from(part[part.len() - 1].1)
                        .expect("ruby byte offset fits u32"),
                },
                natural_len,
            });
        }
    }

    if rubies.is_empty() {
        return None;
    }
    resolve_same_unit_collisions(&mut rubies, track_min, track_max);
    Some(Box::new(AnnotationTrack {
        font_scale,
        rubies: rubies.into_iter().map(|c| c.ann).collect(),
    }))
}

/// Builds a vertical [`AnnotationTrack`] using pure cell-step math (never
/// invokes a glyph measurer). `axis_start..axis_end` are in row-cell units
/// clamped strictly to `[0.0, rows_per_col]`.
pub(super) fn build_vertical_annotations(
    projected: &ProjectedParagraph<'_>,
    placed: &[PlacedVerticalItem],
    rows_per_col: usize,
    font_scale: f32,
) -> Option<Box<AnnotationTrack>> {
    if !projected.has_ruby() || !font_scale.is_finite() || font_scale <= 0.0 || placed.is_empty() {
        return None;
    }
    let items: Vec<PlacedSpanItem> = placed
        .iter()
        .map(|it| PlacedSpanItem {
            local_unit: it.local_col,
            rel_start_byte: it.rel_start_byte,
            rel_end_byte: it.rel_end_byte,
            axis_start: it.row as f32,
            axis_end: (it.row + 1) as f32,
        })
        .collect();
    let track_max = rows_per_col.max(1) as f32;
    let ruby_step_in_cells = (font_scale * RUBY_VERTICAL_CELL_STEP_RATIO)
        / DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio;
    build_annotations_common(projected, &items, font_scale, 0.0, track_max, |part| {
        part.len() as f32 * ruby_step_in_cells
    })
}

/// Builds a horizontal [`AnnotationTrack`] measuring each ruby grapheme at
/// `ruby_font_size = spec.font_size_px * spec.font_scale`.
/// `axis_start..axis_end` are in pixels relative to `bounds.left`, clamped
/// strictly to `[0.0, spec.max_width]`.
pub(super) fn build_horizontal_annotations(
    projected: &ProjectedParagraph<'_>,
    placed: &[PlacedHorizontalItem],
    spec: HorizontalAnnotationSpec,
    measure_ruby: &mut dyn FnMut(&str) -> f32,
) -> Option<Box<AnnotationTrack>> {
    if !projected.has_ruby()
        || !spec.font_scale.is_finite()
        || spec.font_scale <= 0.0
        || placed.is_empty()
    {
        return None;
    }
    let items: Vec<PlacedSpanItem> = placed
        .iter()
        .map(|it| PlacedSpanItem {
            local_unit: it.local_line,
            rel_start_byte: it.rel_start_byte,
            rel_end_byte: it.rel_end_byte,
            axis_start: it.x,
            axis_end: it.x + it.w,
        })
        .collect();
    let ruby_font_size = spec.font_size_px * spec.font_scale;
    let min_glyph_w = ruby_font_size * DEFAULT_TYPESET_METRICS.horizontal_min_glyph_ratio;
    let track_max = spec.max_width.max(spec.font_size_px.max(16.0));
    build_annotations_common(projected, &items, spec.font_scale, 0.0, track_max, |part| {
        part.iter()
            .map(|&(_, _, text)| measure_ruby(text).max(min_glyph_w))
            .sum()
    })
}
