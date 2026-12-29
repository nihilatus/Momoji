use super::annotation::{build_horizontal_annotations, HorizontalAnnotationSpec};
use super::model::{
    line_end_kinsoku_group_end, oidashi_push_count, paragraph_u32, HorizontalClusterStop,
    HorizontalLayoutSpec, HorizontalPlacement, ParagraphLayout, ParagraphPlaced,
    PlacedHorizontalChar, PlacedHorizontalItem, PushEntry, PushKind, DEFAULT_RUBY_FONT_SCALE,
    MAX_LINE_END_KINSOKU_RUN,
};
use crate::kernel::{TextMeasurer, WriterFontFamily};
use crate::writer::cjk_rules::{
    char_roles_for_cluster, is_breaking_space_cluster, is_inseparable_pair,
    next_word_unit_cluster_end, TypesetPolicy, DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY,
    HANGING_ALLOWED, NO_LINE_END, NO_LINE_START,
};
use crate::writer::inline_text::{project_paragraph, ProjectedParagraph};

/// Adapter that allows generic `M: TextMeasurer + ?Sized` callers to pass
/// `&mut dyn TextMeasurer` into the projected horizontal layout entry points.
pub(crate) struct DynMeasurer<'a, M: TextMeasurer + ?Sized>(pub(crate) &'a mut M);

impl<M: TextMeasurer + ?Sized> TextMeasurer for DynMeasurer<'_, M> {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        self.0.measure_text(text, family, size_px, weight)
    }
}

/// Whole-text horizontal placement derived from the shared paragraph core
/// (`place_horizontal_paragraph`), expanding compact paragraph stops into
/// per-byte `stop_lines` / `stop_x` arrays, matching `place_vertical`.
pub fn place_horizontal<F>(
    content: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> HorizontalPlacement
where
    F: FnMut(&str) -> f32,
{
    place_horizontal_with_policy(
        content,
        max_width,
        font_size_px,
        measure_cluster,
        &DEFAULT_TYPESET_POLICY,
    )
}

/// [`place_horizontal`] under an explicit [`TypesetPolicy`].
pub fn place_horizontal_with_policy<F>(
    content: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
    policy: &TypesetPolicy,
) -> HorizontalPlacement
where
    F: FnMut(&str) -> f32,
{
    let layout = place_horizontal_paragraph_with_policy(
        content,
        max_width,
        font_size_px,
        measure_cluster,
        policy,
    );
    let visual_units = layout.visual_units;
    let ParagraphPlaced::Horizontal { placed, stops, .. } = layout.data else {
        unreachable!("horizontal paragraph core produces horizontal placement")
    };
    let len = content.len();
    let mut stop_lines = vec![0usize; len + 1];
    let mut stop_x = vec![0.0f32; len + 1];
    for (idx, stop) in stops.iter().enumerate() {
        let start = stop.rel_byte as usize;
        let end = stops
            .get(idx + 1)
            .map_or(len + 1, |next| next.rel_byte as usize);
        for (line_slot, x_slot) in stop_lines[start..end]
            .iter_mut()
            .zip(&mut stop_x[start..end])
        {
            *line_slot = stop.local_line as usize;
            *x_slot = stop.x;
        }
    }
    HorizontalPlacement {
        placed: placed
            .into_iter()
            .map(|item| PlacedHorizontalChar {
                line: item.local_line as usize,
                x: item.x,
                w: item.w,
                start_byte: item.rel_start_byte as usize,
                end_byte: item.rel_end_byte as usize,
            })
            .collect(),
        stop_lines,
        stop_x,
        total_lines: visual_units as usize,
    }
}

fn horizontal_unit_starts(placed: &[PlacedHorizontalItem], visual_units: u32) -> Vec<u32> {
    let mut starts = vec![0u32; visual_units as usize + 1];
    for item in placed {
        starts[item.local_line as usize + 1] += 1;
    }
    for idx in 1..starts.len() {
        starts[idx] += starts[idx - 1];
    }
    starts
}

fn layout_horizontal_projected(
    projected: &ProjectedParagraph<'_>,
    max_width: f32,
    font_size_px: f32,
    collect: bool,
    policy: &TypesetPolicy,
    measure_cluster: &mut dyn FnMut(&str) -> f32,
) -> ParagraphLayout {
    let para_len = projected.raw_text().len();
    let safe_max_w = max_width.max(font_size_px.max(16.0));
    let clusters = projected.visible_clusters();
    let cluster_count = clusters.len();
    let mut placed = Vec::with_capacity(if collect { cluster_count } else { 0 });
    let mut stops = Vec::with_capacity(if collect { cluster_count + 1 } else { 0 });
    let mut word_widths = Vec::new();

    let mut line = 0usize;
    let mut x = 0.0f32;
    // Horizontal mirroring of vertical kinsoku bookkeeping: overflow
    // count plus per-entry pushability for multi-char push-out walkback.
    let mut hanging_in_line = 0usize;
    let mut unit_entries: Vec<PushEntry> = Vec::new();
    let mut last_single_in_unit: Option<&str> = None;
    let mut idx = 0usize;
    while idx < cluster_count {
        let unit_end_idx = next_word_unit_cluster_end(&clusters, idx);
        let first = clusters[idx];
        let start = first.raw_start;
        let unit_end = first.raw_end;

        if unit_end_idx == idx + 1 && matches!(first.text, "\n" | "\r\n" | "\r") {
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_line: paragraph_u32(line),
                    x,
                });
            }
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            unit_entries.clear();
            last_single_in_unit = None;
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 && is_breaking_space_cluster(first.text) {
            // A space after a hanging mark starts the next line (matching vertical).
            if hanging_in_line > 0 {
                line += 1;
                x = 0.0;
                hanging_in_line = 0;
                unit_entries.clear();
            }
            let width = measure_cluster(first.text)
                .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_space_ratio);
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_line: paragraph_u32(line),
                    x,
                });
                placed.push(PlacedHorizontalItem {
                    local_line: paragraph_u32(line),
                    x,
                    w: width,
                    rel_start_byte: paragraph_u32(start),
                    rel_end_byte: paragraph_u32(unit_end),
                });
            }
            x += width;
            unit_entries.push(PushEntry {
                kind: PushKind::Barrier,
                width,
            });
            last_single_in_unit = None;
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = first.text;
            let roles = char_roles_for_cluster(cluster);
            let prohibited = policy.line_start_kinsoku && roles.contains(NO_LINE_START);
            let min_glyph_w = font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_glyph_ratio;
            let min_word_w = font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_word_ratio;
            let width = measure_cluster(cluster).max(min_glyph_w);
            let fits = x <= 0.0 || x + width <= safe_max_w;

            if fits {
                // Line-end kinsoku and inseparable pairs: break before this
                // cluster when its indivisible group no longer fits on the line.
                if x > 0.0 {
                    let should_break = if policy.line_end_kinsoku && roles.contains(NO_LINE_END) {
                        if let Some(group_end) = line_end_kinsoku_group_end(&clusters, idx, policy)
                        {
                            let mut group_w = width;
                            let mut next_single_w = 0.0f32;
                            let mut in_word_tail = false;
                            for (offset, next_cl) in clusters[idx + 1..group_end].iter().enumerate()
                            {
                                let cl_idx = idx + 1 + offset;
                                if !in_word_tail
                                    && (offset + 1 == MAX_LINE_END_KINSOKU_RUN
                                        || !char_roles_for_cluster(next_cl.text)
                                            .contains(NO_LINE_END)
                                        || next_word_unit_cluster_end(&clusters, cl_idx)
                                            != cl_idx + 1)
                                {
                                    in_word_tail = cl_idx + 1 < group_end
                                        && next_word_unit_cluster_end(&clusters, cl_idx)
                                            > cl_idx + 1;
                                }
                                let cw = measure_cluster(next_cl.text).max(if in_word_tail {
                                    min_word_w
                                } else {
                                    min_glyph_w
                                });
                                if offset == 0 {
                                    next_single_w = cw;
                                }
                                group_w += cw;
                            }
                            (group_w <= safe_max_w && x + group_w > safe_max_w)
                                || (group_w > safe_max_w
                                    && safe_max_w >= width * 2.0
                                    && x + width + next_single_w > safe_max_w)
                        } else {
                            false
                        }
                    } else if policy.inseparable_pairs
                        && idx + 1 < cluster_count
                        && is_inseparable_pair(cluster, clusters[idx + 1].text)
                        && safe_max_w >= width * 2.0
                    {
                        let next_w = measure_cluster(clusters[idx + 1].text).max(min_glyph_w);
                        x + width + next_w > safe_max_w
                    } else {
                        false
                    };
                    if should_break {
                        line += 1;
                        x = 0.0;
                        hanging_in_line = 0;
                        unit_entries.clear();
                        last_single_in_unit = None;
                    }
                }
                if collect {
                    stops.push(HorizontalClusterStop {
                        rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                        local_line: paragraph_u32(line),
                        x,
                    });
                    placed.push(PlacedHorizontalItem {
                        local_line: paragraph_u32(line),
                        x,
                        w: width,
                        rel_start_byte: paragraph_u32(start),
                        rel_end_byte: paragraph_u32(unit_end),
                    });
                }
                x += width;
                let is_carry = roles.contains(NO_LINE_START)
                    || (policy.inseparable_pairs
                        && last_single_in_unit
                            .is_some_and(|prev| is_inseparable_pair(prev, cluster)));
                unit_entries.push(PushEntry {
                    kind: if is_carry {
                        PushKind::Carry
                    } else {
                        PushKind::Anchor
                    },
                    width,
                });
                last_single_in_unit = Some(cluster);
                idx = unit_end_idx;
                continue;
            }

            if prohibited {
                let mut placed_overflow = false;
                for _ in 0..2 {
                    if x <= 0.0 || x + width <= safe_max_w {
                        break;
                    }
                    let can_hang = roles.contains(HANGING_ALLOWED)
                        && hanging_in_line < policy.max_hanging_chars;
                    let (next_prohibited, next_can_hang_after) = if idx + 1 < cluster_count {
                        let next_roles = char_roles_for_cluster(clusters[idx + 1].text);
                        (
                            policy.line_start_kinsoku && next_roles.contains(NO_LINE_START),
                            policy.line_start_kinsoku
                                && next_roles.contains(NO_LINE_START)
                                && next_roles.contains(HANGING_ALLOWED)
                                && hanging_in_line + 1 < policy.max_hanging_chars,
                        )
                    } else {
                        (false, false)
                    };
                    let needs_push_out = !can_hang || (next_prohibited && !next_can_hang_after);
                    if needs_push_out && policy.push_out_kinsoku && hanging_in_line == 0 {
                        if let Some(push_count) =
                            oidashi_push_count(&unit_entries, width, Some(safe_max_w))
                        {
                            let tail_start = unit_entries.len() - push_count;
                            let mut pushed_x = 0.0f32;
                            if collect {
                                let p_start = placed.len() - push_count;
                                let s_start = stops.len() - push_count;
                                for (item, stop) in
                                    placed[p_start..].iter_mut().zip(&mut stops[s_start..])
                                {
                                    debug_assert_eq!(item.local_line as usize, line);
                                    item.local_line = paragraph_u32(line + 1);
                                    item.x = pushed_x;
                                    stop.local_line = paragraph_u32(line + 1);
                                    stop.x = pushed_x;
                                    pushed_x += item.w;
                                }
                            } else {
                                pushed_x = unit_entries[tail_start..].iter().map(|e| e.width).sum();
                            }
                            line += 1;
                            hanging_in_line = 0;
                            x = pushed_x;
                            unit_entries.drain(..tail_start);
                            for entry in &mut unit_entries {
                                entry.kind = PushKind::Barrier;
                            }
                            last_single_in_unit = None;
                            continue;
                        }
                    }
                    if can_hang {
                        if collect {
                            stops.push(HorizontalClusterStop {
                                rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                                local_line: paragraph_u32(line),
                                x,
                            });
                            placed.push(PlacedHorizontalItem {
                                local_line: paragraph_u32(line),
                                x,
                                w: width,
                                rel_start_byte: paragraph_u32(start),
                                rel_end_byte: paragraph_u32(unit_end),
                            });
                        }
                        hanging_in_line += 1;
                        x += width;
                        last_single_in_unit = None;
                        placed_overflow = true;
                        break;
                    }
                    // Force a line break (all-prohibited input):
                    // never loop and never emit an empty line.
                    line += 1;
                    x = 0.0;
                    hanging_in_line = 0;
                    unit_entries.clear();
                    last_single_in_unit = None;
                    break;
                }
                if placed_overflow {
                    idx = unit_end_idx;
                    continue;
                }
                // Fall through: place at the current x (line start
                // after a forced break, or after the pushed-out
                // character when it now fits).
                if collect {
                    stops.push(HorizontalClusterStop {
                        rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                        local_line: paragraph_u32(line),
                        x,
                    });
                    placed.push(PlacedHorizontalItem {
                        local_line: paragraph_u32(line),
                        x,
                        w: width,
                        rel_start_byte: paragraph_u32(start),
                        rel_end_byte: paragraph_u32(unit_end),
                    });
                }
                x += width;
                let is_carry = roles.contains(NO_LINE_START)
                    || (policy.inseparable_pairs
                        && last_single_in_unit
                            .is_some_and(|prev| is_inseparable_pair(prev, cluster)));
                unit_entries.push(PushEntry {
                    kind: if is_carry {
                        PushKind::Carry
                    } else {
                        PushKind::Anchor
                    },
                    width,
                });
                last_single_in_unit = Some(cluster);
                idx = unit_end_idx;
                continue;
            }

            // Ordinary wrap to the next line.
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            unit_entries.clear();
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_line: paragraph_u32(line),
                    x,
                });
                placed.push(PlacedHorizontalItem {
                    local_line: paragraph_u32(line),
                    x,
                    w: width,
                    rel_start_byte: paragraph_u32(start),
                    rel_end_byte: paragraph_u32(unit_end),
                });
            }
            x += width;
            let is_carry = roles.contains(NO_LINE_START);
            unit_entries.push(PushEntry {
                kind: if is_carry {
                    PushKind::Carry
                } else {
                    PushKind::Anchor
                },
                width,
            });
            last_single_in_unit = Some(cluster);
            idx = unit_end_idx;
            continue;
        }

        word_widths.clear();
        let mut word_width = 0.0f32;
        for cluster in &clusters[idx..unit_end_idx] {
            let width = measure_cluster(cluster.text)
                .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_word_ratio);
            word_widths.push(width);
            word_width += width;
        }
        if x > 0.0 && x + word_width > safe_max_w && word_width <= safe_max_w {
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            unit_entries.clear();
        }
        for (cluster, &width) in clusters[idx..unit_end_idx].iter().zip(&word_widths) {
            if x > 0.0 && x + width > safe_max_w {
                line += 1;
                x = 0.0;
                hanging_in_line = 0;
                unit_entries.clear();
            }
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(cluster.raw_start)),
                    local_line: paragraph_u32(line),
                    x,
                });
                placed.push(PlacedHorizontalItem {
                    local_line: paragraph_u32(line),
                    x,
                    w: width,
                    rel_start_byte: paragraph_u32(cluster.raw_start),
                    rel_end_byte: paragraph_u32(cluster.raw_end),
                });
            }
            x += width;
            // A multi-cluster Western word is never split by a later Japanese push-out.
            unit_entries.push(PushEntry {
                kind: PushKind::Barrier,
                width,
            });
        }
        last_single_in_unit = None;
        idx = unit_end_idx;
    }

    if collect {
        stops.push(HorizontalClusterStop {
            rel_byte: paragraph_u32(para_len),
            local_line: paragraph_u32(line),
            x,
        });
    }
    let visual_units = paragraph_u32(line + 1);
    let unit_starts = if collect {
        horizontal_unit_starts(&placed, visual_units)
    } else {
        Vec::new()
    };
    ParagraphLayout {
        visual_units,
        data: ParagraphPlaced::Horizontal {
            placed,
            unit_starts,
            stops,
        },
        annotations: None,
    }
}

/// Lays out one projected paragraph horizontally using a dynamic [`TextMeasurer`]
/// and an explicit optional Ruby font-size scale (`None` disables the
/// `AnnotationTrack` post-pass).
///
/// Base glyphs are always placed identically regardless of Ruby readings;
/// `CursorStop` offsets align to external Ruby boundaries (`｜` / `》`).
pub fn place_horizontal_projected_with_ruby(
    projected: &ProjectedParagraph<'_>,
    spec: HorizontalLayoutSpec,
    policy: &TypesetPolicy,
    measurer: &mut dyn TextMeasurer,
    ruby_font_scale: Option<f32>,
) -> ParagraphLayout {
    let mut layout = {
        let mut measure = |cluster: &str| {
            measurer.measure_text(
                cluster,
                spec.font_family,
                spec.font_size_px,
                spec.font_weight,
            )
        };
        layout_horizontal_projected(
            projected,
            spec.max_width,
            spec.font_size_px,
            true,
            policy,
            &mut measure,
        )
    };
    if let Some(scale) = ruby_font_scale {
        if let ParagraphPlaced::Horizontal { placed, .. } = &layout.data {
            let ruby_size_px = spec.font_size_px * scale;
            let mut measure_ruby = |cluster: &str| {
                measurer.measure_text(cluster, spec.font_family, ruby_size_px, spec.font_weight)
            };
            layout.annotations = build_horizontal_annotations(
                projected,
                placed,
                HorizontalAnnotationSpec {
                    max_width: spec.max_width,
                    font_size_px: spec.font_size_px,
                    font_scale: scale,
                },
                &mut measure_ruby,
            );
        }
    }
    layout
}

/// Lays out one projected paragraph horizontally using a dynamic [`TextMeasurer`]
/// and [`DEFAULT_RUBY_FONT_SCALE`] for any `InlineRun::Ruby` spans.
pub fn place_horizontal_projected_with_measurer(
    projected: &ProjectedParagraph<'_>,
    spec: HorizontalLayoutSpec,
    policy: &TypesetPolicy,
    measurer: &mut dyn TextMeasurer,
) -> ParagraphLayout {
    place_horizontal_projected_with_ruby(
        projected,
        spec,
        policy,
        measurer,
        Some(DEFAULT_RUBY_FONT_SCALE),
    )
}

/// Lays out one paragraph body without incorporating its trailing line ending.
pub fn place_horizontal_paragraph<F: FnMut(&str) -> f32>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> ParagraphLayout {
    place_horizontal_paragraph_with_policy(
        para_body,
        max_width,
        font_size_px,
        measure_cluster,
        &DEFAULT_TYPESET_POLICY,
    )
}

/// [`place_horizontal_paragraph`] under an explicit [`TypesetPolicy`].
pub fn place_horizontal_paragraph_with_policy<F: FnMut(&str) -> f32>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    mut measure_cluster: F,
    policy: &TypesetPolicy,
) -> ParagraphLayout {
    let projected = project_paragraph(para_body);
    let mut layout = layout_horizontal_projected(
        &projected,
        max_width,
        font_size_px,
        true,
        policy,
        &mut measure_cluster,
    );
    if projected.has_ruby() {
        if let ParagraphPlaced::Horizontal { placed, .. } = &layout.data {
            let mut measure_ruby =
                |cluster: &str| measure_cluster(cluster) * DEFAULT_RUBY_FONT_SCALE;
            layout.annotations = build_horizontal_annotations(
                &projected,
                placed,
                HorizontalAnnotationSpec {
                    max_width,
                    font_size_px,
                    font_scale: DEFAULT_RUBY_FONT_SCALE,
                },
                &mut measure_ruby,
            );
        }
    }
    layout
}

/// Computes only the exact line count for a projected paragraph using a dynamic [`TextMeasurer`].
pub fn measure_horizontal_projected_units_with_measurer(
    projected: &ProjectedParagraph<'_>,
    spec: HorizontalLayoutSpec,
    policy: &TypesetPolicy,
    measurer: &mut dyn TextMeasurer,
) -> u32 {
    let mut measure = |cluster: &str| {
        measurer.measure_text(
            cluster,
            spec.font_family,
            spec.font_size_px,
            spec.font_weight,
        )
    };
    layout_horizontal_projected(
        projected,
        spec.max_width,
        spec.font_size_px,
        false,
        policy,
        &mut measure,
    )
    .visual_units
}

/// Computes only the exact line count, without allocating placed items or cursor stops.
pub fn measure_horizontal_paragraph_units<F: FnMut(&str) -> f32>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> u32 {
    measure_horizontal_paragraph_units_with_policy(
        para_body,
        max_width,
        font_size_px,
        measure_cluster,
        &DEFAULT_TYPESET_POLICY,
    )
}

/// [`measure_horizontal_paragraph_units`] under an explicit policy.
pub fn measure_horizontal_paragraph_units_with_policy<F: FnMut(&str) -> f32>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    mut measure_cluster: F,
    policy: &TypesetPolicy,
) -> u32 {
    let projected = project_paragraph(para_body);
    layout_horizontal_projected(
        &projected,
        max_width,
        font_size_px,
        false,
        policy,
        &mut measure_cluster,
    )
    .visual_units
}
