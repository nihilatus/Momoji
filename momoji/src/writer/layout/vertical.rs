use super::annotation::build_vertical_annotations;
use super::model::{
    paragraph_u32, ParagraphLayout, ParagraphPlaced, PlacedVerticalChar, PlacedVerticalItem,
    VerticalClusterStop, VerticalPlacement, DEFAULT_RUBY_FONT_SCALE,
};
use crate::writer::cjk_rules::{
    char_roles_for_cluster, is_breaking_space_cluster, next_word_unit_cluster_end, TypesetPolicy,
    DEFAULT_TYPESET_POLICY, HANGING_ALLOWED, INSEPARABLE, NO_LINE_END, NO_LINE_START,
};
use crate::writer::inline_text::{project_paragraph, ProjectedParagraph};

/// Whole-text vertical placement derived from the shared paragraph core
/// (`place_vertical_paragraph`), expanding compact paragraph stops into
/// per-byte `stop_cols` / `stop_rows` arrays. Keeping this as a thin adapter
/// guarantees the kinsoku / Western-word rules can never diverge from the
/// cached path.
pub fn place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
    place_vertical_with_policy(content, rows_per_col, &DEFAULT_TYPESET_POLICY)
}

/// [`place_vertical`] under an explicit [`TypesetPolicy`].
pub fn place_vertical_with_policy(
    content: &str,
    rows_per_col: usize,
    policy: &TypesetPolicy,
) -> VerticalPlacement {
    let layout = place_vertical_paragraph_with_policy(content, rows_per_col, policy);
    let visual_units = layout.visual_units;
    let ParagraphPlaced::Vertical { placed, stops, .. } = layout.data else {
        unreachable!("vertical paragraph core produces vertical placement")
    };
    let len = content.len();
    let mut stop_cols = vec![0usize; len + 1];
    let mut stop_rows = vec![0usize; len + 1];
    for (idx, stop) in stops.iter().enumerate() {
        let start = stop.rel_byte as usize;
        let end = stops
            .get(idx + 1)
            .map_or(len + 1, |next| next.rel_byte as usize);
        for (col_slot, row_slot) in stop_cols[start..end]
            .iter_mut()
            .zip(&mut stop_rows[start..end])
        {
            *col_slot = stop.local_col as usize;
            *row_slot = stop.row as usize;
        }
    }
    VerticalPlacement {
        placed: placed
            .into_iter()
            .map(|item| PlacedVerticalChar {
                col: item.local_col as usize,
                row: item.row as usize,
                start_byte: item.rel_start_byte as usize,
                end_byte: item.rel_end_byte as usize,
            })
            .collect(),
        stop_cols,
        stop_rows,
        total_cols: visual_units as usize,
    }
}

fn vertical_unit_starts(placed: &[PlacedVerticalItem], visual_units: u32) -> Vec<u32> {
    let mut starts = vec![0u32; visual_units as usize + 1];
    for item in placed {
        starts[item.local_col as usize + 1] += 1;
    }
    for idx in 1..starts.len() {
        starts[idx] += starts[idx - 1];
    }
    starts
}

fn layout_vertical_projected(
    projected: &ProjectedParagraph<'_>,
    rows_per_col: usize,
    collect: bool,
    policy: &TypesetPolicy,
    ruby_font_scale: Option<f32>,
) -> ParagraphLayout {
    let para_len = projected.raw_text().len();
    let safe_rows = rows_per_col.max(1);
    let clusters = projected.visible_clusters();
    let cluster_count = clusters.len();
    let mut placed = Vec::with_capacity(if collect { cluster_count } else { 0 });
    let mut stops = Vec::with_capacity(if collect { cluster_count + 1 } else { 0 });

    let mut col = 0usize;
    let mut row = 0usize;
    // Kinsoku bookkeeping for the current column: overflow
    // (ぶら下げ / forced) placements beyond `safe_rows`, the count
    // of in-bounds characters, and whether the last in-bounds
    // character may be pushed out （追い出し） to the next column.
    let mut hanging_in_col = 0usize;
    let mut col_real = 0usize;
    let mut last_pushable = false;
    let mut idx = 0usize;
    while idx < cluster_count {
        let unit_end_idx = next_word_unit_cluster_end(&clusters, idx);
        let first = clusters[idx];
        let start = first.raw_start;
        let unit_end = first.raw_end;

        if unit_end_idx == idx + 1 && matches!(first.text, "\n" | "\r\n" | "\r") {
            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row.min(safe_rows + hanging_in_col)),
                });
            }
            col += 1;
            row = 0;
            hanging_in_col = 0;
            col_real = 0;
            last_pushable = false;
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 && is_breaking_space_cluster(first.text) {
            // A space after a hanging mark starts the next column
            // instead of stacking below the hanging glyph.
            if hanging_in_col > 0 {
                col += 1;
                row = 0;
                hanging_in_col = 0;
                col_real = 0;
                last_pushable = false;
            }
            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(if row >= safe_rows { safe_rows } else { row }),
                });
                placed.push(PlacedVerticalItem {
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                    rel_start_byte: paragraph_u32(start),
                    rel_end_byte: paragraph_u32(unit_end),
                });
            }
            if row < safe_rows {
                row += 1;
                col_real += 1;
                last_pushable = false;
            }
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = first.text;
            let roles = char_roles_for_cluster(cluster);
            let prohibited = policy.line_start_kinsoku && roles.contains(NO_LINE_START);

            if prohibited && row >= safe_rows {
                // Boundary with a line-start-prohibited cluster:
                // hang if allowed, otherwise push the previous
                // character out, otherwise force a column break.
                let mut placed_overflow = false;
                for _ in 0..2 {
                    if row < safe_rows {
                        break;
                    }
                    let can_hang = roles.contains(HANGING_ALLOWED)
                        && hanging_in_col < policy.max_hanging_chars;
                    let (next_prohibited, next_can_hang_after) = if idx + 1 < cluster_count {
                        let next_roles = char_roles_for_cluster(clusters[idx + 1].text);
                        (
                            policy.line_start_kinsoku && next_roles.contains(NO_LINE_START),
                            policy.line_start_kinsoku
                                && next_roles.contains(NO_LINE_START)
                                && next_roles.contains(HANGING_ALLOWED)
                                && hanging_in_col + 1 < policy.max_hanging_chars,
                        )
                    } else {
                        (false, false)
                    };
                    let needs_push_out = !can_hang || (next_prohibited && !next_can_hang_after);
                    if needs_push_out
                        && policy.push_out_kinsoku
                        && hanging_in_col == 0
                        && col_real >= 2
                        && last_pushable
                    {
                        if collect {
                            let mut item =
                                placed.pop().expect("push-out requires a placed character");
                            debug_assert_eq!(item.local_col as usize, col);
                            item.local_col = paragraph_u32(col + 1);
                            item.row = 0;
                            if let Some(stop) = stops.last_mut() {
                                stop.local_col = paragraph_u32(col + 1);
                                stop.row = 0;
                            }
                            placed.push(item);
                        }
                        col += 1;
                        row = 1;
                        hanging_in_col = 0;
                        col_real = 1;
                        last_pushable = false;
                        continue;
                    }
                    if can_hang {
                        if collect {
                            stops.push(VerticalClusterStop {
                                rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                                local_col: paragraph_u32(col),
                                row: paragraph_u32(row),
                            });
                            placed.push(PlacedVerticalItem {
                                local_col: paragraph_u32(col),
                                row: paragraph_u32(row),
                                rel_start_byte: paragraph_u32(start),
                                rel_end_byte: paragraph_u32(unit_end),
                            });
                        }
                        hanging_in_col += 1;
                        row += 1;
                        placed_overflow = true;
                        break;
                    }
                    // Force a column break: never loop or emit an
                    // empty column (all-prohibited input lands here).
                    col += 1;
                    row = 0;
                    hanging_in_col = 0;
                    col_real = 0;
                    last_pushable = false;
                    break;
                }
                if placed_overflow {
                    idx = unit_end_idx;
                    continue;
                }
            } else if row >= safe_rows {
                col += 1;
                row = 0;
                hanging_in_col = 0;
                col_real = 0;
            }

            // Line-end kinsoku: an opening bracket that would take
            // the last row while more text follows moves to the
            // next column instead of sitting at the column end.
            if policy.line_end_kinsoku
                && roles.contains(NO_LINE_END)
                && row > 0
                && row + 1 == safe_rows
                && idx + 1 < cluster_count
                && !matches!(clusters[idx + 1].text, "\n" | "\r\n" | "\r")
            {
                col += 1;
                row = 0;
                hanging_in_col = 0;
                col_real = 0;
            }
            // Inseparable pairs (……, ――, …): keep the first member
            // with its twin instead of stranding it at the last row.
            if policy.inseparable_pairs
                && roles.contains(INSEPARABLE)
                && row > 0
                && row + 1 == safe_rows
                && idx + 1 < cluster_count
            {
                let next_cluster = clusters[idx + 1].text;
                if next_cluster == cluster
                    && char_roles_for_cluster(next_cluster).contains(INSEPARABLE)
                {
                    col += 1;
                    row = 0;
                    hanging_in_col = 0;
                    col_real = 0;
                }
            }

            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(start)),
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                });
                placed.push(PlacedVerticalItem {
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                    rel_start_byte: paragraph_u32(start),
                    rel_end_byte: paragraph_u32(unit_end),
                });
            }
            col_real += 1;
            last_pushable = !roles.contains(NO_LINE_START);
            row += 1;
            idx = unit_end_idx;
            continue;
        }

        let word_len = unit_end_idx - idx;
        if row > 0 && row + word_len > safe_rows && word_len <= safe_rows {
            col += 1;
            row = 0;
            hanging_in_col = 0;
            col_real = 0;
        }
        for cluster in &clusters[idx..unit_end_idx] {
            if row >= safe_rows {
                col += 1;
                row = 0;
                hanging_in_col = 0;
                col_real = 0;
            }
            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(projected.caret_before_cluster(cluster.raw_start)),
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                });
                placed.push(PlacedVerticalItem {
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                    rel_start_byte: paragraph_u32(cluster.raw_start),
                    rel_end_byte: paragraph_u32(cluster.raw_end),
                });
            }
            col_real += 1;
            row += 1;
        }
        // A multi-cluster Western word is never split by a later
        // Japanese push-out: its last character is not pushable.
        last_pushable = false;
        idx = unit_end_idx;
    }

    if collect {
        stops.push(VerticalClusterStop {
            rel_byte: paragraph_u32(para_len),
            local_col: paragraph_u32(col),
            row: paragraph_u32(row.min(safe_rows + hanging_in_col)),
        });
    }
    let visual_units = paragraph_u32(col + 1);
    let unit_starts = if collect {
        vertical_unit_starts(&placed, visual_units)
    } else {
        Vec::new()
    };
    let annotations = if collect {
        ruby_font_scale
            .and_then(|scale| build_vertical_annotations(projected, &placed, safe_rows, scale))
    } else {
        None
    };
    ParagraphLayout {
        visual_units,
        data: ParagraphPlaced::Vertical {
            placed,
            unit_starts,
            stops,
        },
        annotations,
    }
}

/// Lays out one projected paragraph vertically with an explicit optional Ruby
/// font-size scale (`None` disables the `AnnotationTrack` post-pass).
///
/// Base glyphs are always placed identically regardless of Ruby readings;
/// `CursorStop` offsets align to external Ruby boundaries (`｜` / `》`).
pub fn place_vertical_projected_with_ruby(
    projected: &ProjectedParagraph<'_>,
    rows_per_col: usize,
    policy: &TypesetPolicy,
    ruby_font_scale: Option<f32>,
) -> ParagraphLayout {
    layout_vertical_projected(projected, rows_per_col, true, policy, ruby_font_scale)
}

/// Lays out one projected paragraph vertically under an explicit [`TypesetPolicy`],
/// using [`DEFAULT_RUBY_FONT_SCALE`] for any `InlineRun::Ruby` spans.
pub fn place_vertical_projected_with_policy(
    projected: &ProjectedParagraph<'_>,
    rows_per_col: usize,
    policy: &TypesetPolicy,
) -> ParagraphLayout {
    place_vertical_projected_with_ruby(
        projected,
        rows_per_col,
        policy,
        Some(DEFAULT_RUBY_FONT_SCALE),
    )
}

/// Lays out one paragraph body without incorporating its trailing line ending.
pub fn place_vertical_paragraph(para_body: &str, rows_per_col: usize) -> ParagraphLayout {
    place_vertical_paragraph_with_policy(para_body, rows_per_col, &DEFAULT_TYPESET_POLICY)
}

/// [`place_vertical_paragraph`] under an explicit [`TypesetPolicy`].
pub fn place_vertical_paragraph_with_policy(
    para_body: &str,
    rows_per_col: usize,
    policy: &TypesetPolicy,
) -> ParagraphLayout {
    let projected = project_paragraph(para_body);
    place_vertical_projected_with_policy(&projected, rows_per_col, policy)
}

/// Computes only the exact column count for a projected paragraph.
pub fn measure_vertical_projected_units_with_policy(
    projected: &ProjectedParagraph<'_>,
    rows_per_col: usize,
    policy: &TypesetPolicy,
) -> u32 {
    layout_vertical_projected(projected, rows_per_col, false, policy, None).visual_units
}

/// Computes only the exact column count, without allocating placed items or cursor stops.
pub fn measure_vertical_paragraph_units(para_body: &str, rows_per_col: usize) -> u32 {
    measure_vertical_paragraph_units_with_policy(para_body, rows_per_col, &DEFAULT_TYPESET_POLICY)
}

/// [`measure_vertical_paragraph_units`] under an explicit policy.
pub fn measure_vertical_paragraph_units_with_policy(
    para_body: &str,
    rows_per_col: usize,
    policy: &TypesetPolicy,
) -> u32 {
    let projected = project_paragraph(para_body);
    measure_vertical_projected_units_with_policy(&projected, rows_per_col, policy)
}
