//! Zero-reflow post-pass Ruby annotation placement (`AnnotationTrack`).
//!
//! Base glyphs are always laid out first without reading Ruby strings.
//! This module gathers placed base items for each `InlineRun::Ruby`, splits
//! spans that wrap across multiple columns/lines proportionally (JLREQ
//! §3.3.8), clamps each segment strictly inside the body track bounds, and
//! resolves same-unit adjacent overlaps without ever moving a base glyph.

use super::model::{
    AnnotationTrack, PlacedHorizontalItem, PlacedRubyAnnotation, PlacedVerticalItem,
};
use crate::writer::cjk_rules::{DEFAULT_TYPESET_METRICS, RUBY_VERTICAL_CELL_STEP_RATIO};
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

fn partition_ruby_clusters(total_ruby: usize, weights: &[usize]) -> Vec<Range<usize>> {
    let seg_count = weights.len();
    if seg_count == 0 {
        return Vec::new();
    }
    if seg_count == 1 {
        return std::iter::once(0..total_ruby).collect();
    }
    let total_weight: usize = weights.iter().sum::<usize>().max(1);
    let mut out = Vec::with_capacity(seg_count);
    let mut used = 0usize;
    let mut cum_weight = 0usize;
    for (i, &w) in weights.iter().enumerate() {
        cum_weight += w;
        let remaining_segs = seg_count - 1 - i;
        let end = if i + 1 == seg_count {
            total_ruby
        } else {
            let ideal_end = (cum_weight * total_ruby + total_weight / 2) / total_weight;
            if total_ruby >= seg_count {
                ideal_end.clamp(used + 1, total_ruby - remaining_segs)
            } else {
                ideal_end.clamp(used, total_ruby)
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

fn resolve_same_unit_collisions(
    rubies: &mut [PlacedRubyAnnotation],
    track_min: f32,
    track_max: f32,
) {
    rubies.sort_by(|a, b| {
        a.local_unit
            .cmp(&b.local_unit)
            .then_with(|| a.base_start_byte.cmp(&b.base_start_byte))
            .then_with(|| a.ruby_start_byte.cmp(&b.ruby_start_byte))
    });
    let track_len = (track_max - track_min).max(0.0);
    let mut g_start = 0usize;
    while g_start < rubies.len() {
        let unit = rubies[g_start].local_unit;
        let mut g_end = g_start + 1;
        while g_end < rubies.len() && rubies[g_end].local_unit == unit {
            g_end += 1;
        }
        let group = &mut rubies[g_start..g_end];
        if group.len() > 1 {
            let total_len: f32 = group
                .iter()
                .map(|a| (a.axis_end - a.axis_start).max(0.0))
                .sum();
            if total_len > track_len && total_len > 0.0 {
                // Tight unit: compress proportionally inside [track_min, track_max].
                let scale = track_len / total_len;
                let mut cursor = track_min;
                for ann in group.iter_mut() {
                    let len = (ann.axis_end - ann.axis_start).max(0.0) * scale;
                    ann.axis_start = cursor;
                    cursor = (cursor + len).min(track_max);
                    ann.axis_end = cursor;
                }
                if let Some(last) = group.last_mut() {
                    last.axis_end = track_max;
                }
            } else {
                // Slack available: symmetric push-apart, then forward/backward clamp sweep.
                for i in 1..group.len() {
                    if group[i].axis_start < group[i - 1].axis_end {
                        let shift = 0.5 * (group[i - 1].axis_end - group[i].axis_start);
                        group[i - 1].axis_start -= shift;
                        group[i - 1].axis_end -= shift;
                        group[i].axis_start += shift;
                        group[i].axis_end += shift;
                    }
                }
                // Forward sweep from track_min.
                if group[0].axis_start < track_min {
                    let len = group[0].axis_end - group[0].axis_start;
                    group[0].axis_start = track_min;
                    group[0].axis_end = track_min + len;
                }
                for i in 1..group.len() {
                    if group[i].axis_start < group[i - 1].axis_end {
                        let len = group[i].axis_end - group[i].axis_start;
                        group[i].axis_start = group[i - 1].axis_end;
                        group[i].axis_end = group[i].axis_start + len;
                    }
                }
                // Backward sweep from track_max.
                let last_idx = group.len() - 1;
                if group[last_idx].axis_end > track_max {
                    let len = group[last_idx].axis_end - group[last_idx].axis_start;
                    group[last_idx].axis_end = track_max;
                    group[last_idx].axis_start = (track_max - len).max(track_min);
                }
                for i in (0..last_idx).rev() {
                    if group[i].axis_end > group[i + 1].axis_start {
                        let len = group[i].axis_end - group[i].axis_start;
                        group[i].axis_end = group[i + 1].axis_start;
                        group[i].axis_start = (group[i].axis_end - len).max(track_min);
                    }
                }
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
    let mut rubies: Vec<PlacedRubyAnnotation> = Vec::new();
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

        let partitions = partition_ruby_clusters(ruby_clusters.len(), &weights);
        for (seg, part_range) in segments.iter().zip(partitions) {
            if part_range.is_empty() {
                continue;
            }
            let part = &ruby_clusters[part_range];
            let natural_len = measure_part_len(part);
            let (axis_start, axis_end) = clamp_centered_span(
                seg.base_axis_start,
                seg.base_axis_end,
                natural_len,
                track_min,
                track_max,
            );
            rubies.push(PlacedRubyAnnotation {
                local_unit: seg.local_unit,
                axis_start,
                axis_end,
                font_scale,
                base_start_byte: seg.base_start_byte,
                base_end_byte: seg.base_end_byte,
                ruby_start_byte: u32::try_from(part[0].0).expect("ruby byte offset fits u32"),
                ruby_end_byte: u32::try_from(part[part.len() - 1].1)
                    .expect("ruby byte offset fits u32"),
            });
        }
    }

    if rubies.is_empty() {
        return None;
    }
    resolve_same_unit_collisions(&mut rubies, track_min, track_max);
    Some(Box::new(AnnotationTrack { font_scale, rubies }))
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
