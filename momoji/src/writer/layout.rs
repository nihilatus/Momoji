use crate::config::WriterFontFamily;
use crate::writer::cjk_rules::{
    char_roles_for_cluster, grapheme_boundaries, is_breaking_space, next_word_unit_cluster_end,
    snap_to_cluster_boundary, TypesetPolicy, DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY,
    HANGING_ALLOWED, INSEPARABLE, NO_LINE_END, NO_LINE_START,
};
#[cfg(test)]
use crate::writer::cjk_rules::{next_cluster_end, prev_cluster_start};
use std::borrow::Cow;

/// Direction of a cursor movement request, decoupled from hardware key
/// codes so the writer layout core never depends on the IME/input layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMoveDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Glyph measuring needed by horizontal layout, decoupled from the concrete
/// font engine. Callers pass a closure (blanket impl below) capturing their
/// engine, which avoids both an orphan-rule-violating `writer` impl on the
/// engine type and a reverse `render -> writer` dependency.
pub trait TextMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32;
}

impl<F> TextMeasurer for F
where
    F: FnMut(&str, WriterFontFamily, f32, i8) -> f32,
{
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        self(text, family, size_px, weight)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedVerticalChar {
    pub col: usize,
    pub row: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl PlacedVerticalChar {
    pub fn as_str<'a>(&self, content: &'a str) -> &'a str {
        &content[self.start_byte..self.end_byte]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerticalPlacement {
    pub placed: Vec<PlacedVerticalChar>,
    pub stop_cols: Vec<usize>,
    pub stop_rows: Vec<usize>,
    pub total_cols: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHorizontalChar {
    pub line: usize,
    pub x: f32,
    pub w: f32,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl PlacedHorizontalChar {
    pub fn as_str<'a>(&self, content: &'a str) -> &'a str {
        &content[self.start_byte..self.end_byte]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HorizontalPlacement {
    pub placed: Vec<PlacedHorizontalChar>,
    pub stop_lines: Vec<usize>,
    pub stop_x: Vec<f32>,
    pub total_lines: usize,
}

/// Purely visual placeholder for deleted text during two-stage deferred reflow.
/// Keeps tail characters at their original pixel coordinates until deletion pauses,
/// preventing overlapping E-Ink GC16 ghosting.
#[derive(Debug, Clone)]
pub struct PhantomDeletionGap {
    pub anchor_byte: usize,
    pub hidden_text: String,
    pub cursor_at_gap_end: bool,
}

#[derive(Debug, Clone)]
pub struct PhantomLayoutView<'a> {
    pub layout_content: Cow<'a, str>,
    pub layout_cursor_byte: usize,
    pub hidden_start_byte: usize,
    pub hidden_end_byte: usize,
}

impl<'a> PhantomLayoutView<'a> {
    pub fn build(content: &'a str, cursor_byte: usize, gap: Option<&PhantomDeletionGap>) -> Self {
        let safe_cursor = snap_to_cluster_boundary(content, cursor_byte.min(content.len()));
        let Some(gap) = gap.filter(|g| !g.hidden_text.is_empty()) else {
            return Self {
                layout_content: Cow::Borrowed(content),
                layout_cursor_byte: safe_cursor,
                hidden_start_byte: usize::MAX,
                hidden_end_byte: usize::MAX,
            };
        };
        let anchor = snap_to_cluster_boundary(content, gap.anchor_byte.min(content.len()));
        let hidden_len = gap.hidden_text.len();
        let mut layout_content = String::with_capacity(content.len().saturating_add(hidden_len));
        layout_content.push_str(&content[..anchor]);
        layout_content.push_str(&gap.hidden_text);
        layout_content.push_str(&content[anchor..]);

        let layout_cursor =
            if safe_cursor > anchor || (safe_cursor == anchor && gap.cursor_at_gap_end) {
                safe_cursor + hidden_len
            } else {
                safe_cursor
            };

        Self {
            layout_content: Cow::Owned(layout_content),
            layout_cursor_byte: layout_cursor,
            hidden_start_byte: anchor,
            hidden_end_byte: anchor + hidden_len,
        }
    }

    pub fn has_gap(&self) -> bool {
        self.hidden_start_byte < self.hidden_end_byte
            && self.hidden_end_byte <= self.layout_content.len()
    }

    pub fn is_hidden(&self, byte_idx: usize) -> bool {
        self.has_gap() && byte_idx >= self.hidden_start_byte && byte_idx < self.hidden_end_byte
    }
}

/// Whole-text vertical placement derived from the shared paragraph core
/// (`place_vertical_paragraph`); the paragraph stops are expanded into the
/// legacy per-byte arrays. Keeping this as a thin adapter guarantees the
/// kinsoku / Western-word rules can never diverge from the cached path.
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

/// Whole-text horizontal placement derived from the shared paragraph core
/// (`place_horizontal_paragraph`); the paragraph stops are expanded into the
/// legacy per-byte arrays, exactly like `place_vertical`.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerticalClusterStop {
    pub rel_byte: u32,
    pub local_col: u32,
    pub row: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizontalClusterStop {
    pub rel_byte: u32,
    pub local_line: u32,
    pub x: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedVerticalItem {
    pub local_col: u32,
    pub row: u32,
    pub rel_start_byte: u32,
    pub rel_end_byte: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHorizontalItem {
    pub local_line: u32,
    pub x: f32,
    pub w: f32,
    pub rel_start_byte: u32,
    pub rel_end_byte: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParagraphPlaced {
    Vertical {
        placed: Vec<PlacedVerticalItem>,
        /// `placed[unit_starts[u]..unit_starts[u + 1]]` belongs to column `u`.
        unit_starts: Vec<u32>,
        stops: Vec<VerticalClusterStop>,
    },
    Horizontal {
        placed: Vec<PlacedHorizontalItem>,
        /// `placed[unit_starts[u]..unit_starts[u + 1]]` belongs to line `u`.
        unit_starts: Vec<u32>,
        stops: Vec<HorizontalClusterStop>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphLayout {
    pub visual_units: u32,
    pub data: ParagraphPlaced,
}

fn paragraph_u32(value: usize) -> u32 {
    u32::try_from(value).expect("a paragraph layout exceeds the 32-bit document limit")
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

fn layout_vertical_paragraph(
    para_body: &str,
    rows_per_col: usize,
    collect: bool,
    policy: &TypesetPolicy,
) -> ParagraphLayout {
    let safe_rows = rows_per_col.max(1);
    let boundaries = grapheme_boundaries(para_body);
    let cluster_count = boundaries.len().saturating_sub(1);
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
        let unit_end_idx = next_word_unit_cluster_end(para_body, &boundaries, idx);
        let start = boundaries[idx];
        let unit_end = boundaries[unit_end_idx];

        if matches!(&para_body[start..unit_end], "\n" | "\r\n" | "\r") {
            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(start),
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

        if is_breaking_space(para_body, start, unit_end) {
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
                    rel_byte: paragraph_u32(start),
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
            let cluster = &para_body[start..unit_end];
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
                        let next_roles = char_roles_for_cluster(
                            &para_body[boundaries[idx + 1]..boundaries[idx + 2]],
                        );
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
                                rel_byte: paragraph_u32(start),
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
                && !matches!(
                    &para_body[boundaries[idx + 1]..boundaries[idx + 2]],
                    "\n" | "\r\n" | "\r"
                )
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
                let next_cluster = &para_body[boundaries[idx + 1]..boundaries[idx + 2]];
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
                    rel_byte: paragraph_u32(start),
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
        for cluster_idx in idx..unit_end_idx {
            let cluster_start = boundaries[cluster_idx];
            let cluster_end = boundaries[cluster_idx + 1];
            if row >= safe_rows {
                col += 1;
                row = 0;
                hanging_in_col = 0;
                col_real = 0;
            }
            if collect {
                stops.push(VerticalClusterStop {
                    rel_byte: paragraph_u32(cluster_start),
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                });
                placed.push(PlacedVerticalItem {
                    local_col: paragraph_u32(col),
                    row: paragraph_u32(row),
                    rel_start_byte: paragraph_u32(cluster_start),
                    rel_end_byte: paragraph_u32(cluster_end),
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
            rel_byte: paragraph_u32(para_body.len()),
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
    ParagraphLayout {
        visual_units,
        data: ParagraphPlaced::Vertical {
            placed,
            unit_starts,
            stops,
        },
    }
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
    layout_vertical_paragraph(para_body, rows_per_col, true, policy)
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
    layout_vertical_paragraph(para_body, rows_per_col, false, policy).visual_units
}

fn layout_horizontal_paragraph<F>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    collect: bool,
    policy: &TypesetPolicy,
    mut measure_cluster: F,
) -> ParagraphLayout
where
    F: FnMut(&str) -> f32,
{
    let safe_max_w = max_width.max(font_size_px.max(16.0));
    let boundaries = grapheme_boundaries(para_body);
    let cluster_count = boundaries.len().saturating_sub(1);
    let mut placed = Vec::with_capacity(if collect { cluster_count } else { 0 });
    let mut stops = Vec::with_capacity(if collect { cluster_count + 1 } else { 0 });
    let mut word_widths = Vec::new();

    let mut line = 0usize;
    let mut x = 0.0f32;
    // Horizontal mirroring of the vertical kinsoku bookkeeping:
    // overflow (hanging/forced) count, in-bounds character count,
    // and push-out eligibility of the last in-bounds character.
    let mut hanging_in_line = 0usize;
    let mut line_real = 0usize;
    let mut last_pushable = false;
    let mut last_width = 0.0f32;
    let mut idx = 0usize;
    while idx < cluster_count {
        let unit_end_idx = next_word_unit_cluster_end(para_body, &boundaries, idx);
        let start = boundaries[idx];
        let unit_end = boundaries[unit_end_idx];

        if matches!(&para_body[start..unit_end], "\n" | "\r\n" | "\r") {
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(start),
                    local_line: paragraph_u32(line),
                    x,
                });
            }
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            line_real = 0;
            last_pushable = false;
            last_width = 0.0;
            idx = unit_end_idx;
            continue;
        }

        if is_breaking_space(para_body, start, unit_end) {
            let cluster = &para_body[start..unit_end];
            let width = measure_cluster(cluster)
                .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_space_ratio);
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(start),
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
            line_real += 1;
            last_width = width;
            last_pushable = false;
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = &para_body[start..unit_end];
            let roles = char_roles_for_cluster(cluster);
            let prohibited = policy.line_start_kinsoku && roles.contains(NO_LINE_START);
            let width = measure_cluster(cluster)
                .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_glyph_ratio);
            let fits = x <= 0.0 || x + width <= safe_max_w;

            if fits {
                // Line-end kinsoku and inseparable pairs: when the
                // next character would no longer fit on this line,
                // break *before* this character so it is not
                // stranded at the right edge.
                let twin_ahead = policy.inseparable_pairs
                    && roles.contains(INSEPARABLE)
                    && idx + 1 < cluster_count
                    && &para_body[boundaries[idx + 1]..boundaries[idx + 2]] == cluster
                    && char_roles_for_cluster(&para_body[boundaries[idx + 1]..boundaries[idx + 2]])
                        .contains(INSEPARABLE);
                let next_is_newline = idx + 1 < cluster_count
                    && matches!(
                        &para_body[boundaries[idx + 1]..boundaries[idx + 2]],
                        "\n" | "\r\n" | "\r"
                    );
                if x > 0.0
                    && idx + 1 < cluster_count
                    && ((policy.line_end_kinsoku
                        && roles.contains(NO_LINE_END)
                        && !next_is_newline)
                        || twin_ahead)
                    && safe_max_w >= width * 2.0
                {
                    let next_cluster = &para_body[boundaries[idx + 1]..boundaries[idx + 2]];
                    let next_width = measure_cluster(next_cluster)
                        .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_glyph_ratio);
                    if x + width + next_width > safe_max_w {
                        line += 1;
                        x = 0.0;
                        hanging_in_line = 0;
                        line_real = 0;
                    }
                }
                if collect {
                    stops.push(HorizontalClusterStop {
                        rel_byte: paragraph_u32(start),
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
                line_real += 1;
                last_width = width;
                last_pushable = !roles.contains(NO_LINE_START);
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
                        let next_roles = char_roles_for_cluster(
                            &para_body[boundaries[idx + 1]..boundaries[idx + 2]],
                        );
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
                    if needs_push_out
                        && policy.push_out_kinsoku
                        && hanging_in_line == 0
                        && line_real >= 2
                        && last_pushable
                    {
                        if collect {
                            let mut item =
                                placed.pop().expect("push-out requires a placed character");
                            debug_assert_eq!(item.local_line as usize, line);
                            item.local_line = paragraph_u32(line + 1);
                            item.x = 0.0;
                            if let Some(stop) = stops.last_mut() {
                                stop.local_line = paragraph_u32(line + 1);
                                stop.x = 0.0;
                            }
                            placed.push(item);
                        }
                        line += 1;
                        hanging_in_line = 0;
                        x = last_width;
                        line_real = 1;
                        last_pushable = false;
                        continue;
                    }
                    if can_hang {
                        if collect {
                            stops.push(HorizontalClusterStop {
                                rel_byte: paragraph_u32(start),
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
                        last_width = width;
                        placed_overflow = true;
                        break;
                    }
                    // Force a line break (all-prohibited input):
                    // never loop and never emit an empty line.
                    line += 1;
                    x = 0.0;
                    hanging_in_line = 0;
                    line_real = 0;
                    last_pushable = false;
                    last_width = 0.0;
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
                        rel_byte: paragraph_u32(start),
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
                line_real += 1;
                last_width = width;
                last_pushable = !roles.contains(NO_LINE_START);
                idx = unit_end_idx;
                continue;
            }

            // Ordinary wrap to the next line.
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            line_real = 0;
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(start),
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
            line_real += 1;
            last_width = width;
            last_pushable = !roles.contains(NO_LINE_START);
            idx = unit_end_idx;
            continue;
        }

        word_widths.clear();
        let mut word_width = 0.0f32;
        for cluster_idx in idx..unit_end_idx {
            let cluster_start = boundaries[cluster_idx];
            let cluster_end = boundaries[cluster_idx + 1];
            let width = measure_cluster(&para_body[cluster_start..cluster_end])
                .max(font_size_px * DEFAULT_TYPESET_METRICS.horizontal_min_word_ratio);
            word_widths.push(width);
            word_width += width;
        }
        if x > 0.0 && x + word_width > safe_max_w && word_width <= safe_max_w {
            line += 1;
            x = 0.0;
            hanging_in_line = 0;
            line_real = 0;
            last_width = 0.0;
        }
        for (offset, &width) in word_widths.iter().enumerate() {
            let cluster_start = boundaries[idx + offset];
            let cluster_end = boundaries[idx + offset + 1];
            if x > 0.0 && x + width > safe_max_w {
                line += 1;
                x = 0.0;
                hanging_in_line = 0;
                line_real = 0;
            }
            if collect {
                stops.push(HorizontalClusterStop {
                    rel_byte: paragraph_u32(cluster_start),
                    local_line: paragraph_u32(line),
                    x,
                });
                placed.push(PlacedHorizontalItem {
                    local_line: paragraph_u32(line),
                    x,
                    w: width,
                    rel_start_byte: paragraph_u32(cluster_start),
                    rel_end_byte: paragraph_u32(cluster_end),
                });
            }
            x += width;
            line_real += 1;
            last_width = width;
        }
        // A multi-cluster Western word is never split by a later
        // Japanese push-out: its last character is not pushable.
        last_pushable = false;
        idx = unit_end_idx;
    }

    if collect {
        stops.push(HorizontalClusterStop {
            rel_byte: paragraph_u32(para_body.len()),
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
    }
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
    measure_cluster: F,
    policy: &TypesetPolicy,
) -> ParagraphLayout {
    layout_horizontal_paragraph(
        para_body,
        max_width,
        font_size_px,
        true,
        policy,
        measure_cluster,
    )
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
    measure_cluster: F,
    policy: &TypesetPolicy,
) -> u32 {
    layout_horizontal_paragraph(
        para_body,
        max_width,
        font_size_px,
        false,
        policy,
        measure_cluster,
    )
    .visual_units
}

#[cfg(test)]
fn valid_cursor_stops(content: &str) -> Vec<usize> {
    grapheme_boundaries(content)
}

/// Whole-text reference cursor movement retained for tests only; production
/// cursor movement goes through `PaneLayoutCache` in `layout_cache.rs`.
#[cfg(test)]
pub fn move_cursor_vertical_rl(
    content: &str,
    cursor_byte: usize,
    rows_per_col: usize,
    key: CursorMoveDirection,
) -> usize {
    let clamped = cursor_byte.min(content.len());
    match key {
        CursorMoveDirection::Up => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor > 0 {
                prev_cluster_start(content, safe_cursor)
            } else {
                0
            }
        }
        CursorMoveDirection::Down => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor < content.len() {
                next_cluster_end(content, safe_cursor)
            } else {
                content.len()
            }
        }
        CursorMoveDirection::Right | CursorMoveDirection::Left => {
            let stops = valid_cursor_stops(content);
            let safe_cursor = match stops.binary_search(&clamped) {
                Ok(idx) => stops[idx],
                Err(ins) => stops[ins.saturating_sub(1)],
            };
            let placement = place_vertical(content, rows_per_col);
            let cur_col = placement.stop_cols[safe_cursor];
            let cur_row = placement.stop_rows[safe_cursor];
            // Vertical RL: Right moves to previous column (col - 1), Left moves to next column (col + 1)
            let target_col = if key == CursorMoveDirection::Right {
                if cur_col == 0 {
                    return safe_cursor;
                }
                cur_col - 1
            } else {
                if cur_col + 1 >= placement.total_cols {
                    return safe_cursor;
                }
                cur_col + 1
            };

            let mut best_stop = safe_cursor;
            let mut best_dist = usize::MAX;
            for &s in &stops {
                if placement.stop_cols[s] == target_col {
                    let dist = placement.stop_rows[s].abs_diff(cur_row);
                    if dist < best_dist {
                        best_dist = dist;
                        best_stop = s;
                    }
                }
            }
            best_stop
        }
    }
}

#[cfg(test)]
pub fn move_cursor_horizontal<F>(
    content: &str,
    cursor_byte: usize,
    max_width: f32,
    font_size_px: f32,
    key: CursorMoveDirection,
    measure_cluster: F,
) -> usize
where
    F: FnMut(&str) -> f32,
{
    let clamped = cursor_byte.min(content.len());
    match key {
        CursorMoveDirection::Left => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor > 0 {
                prev_cluster_start(content, safe_cursor)
            } else {
                0
            }
        }
        CursorMoveDirection::Right => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor < content.len() {
                next_cluster_end(content, safe_cursor)
            } else {
                content.len()
            }
        }
        CursorMoveDirection::Up | CursorMoveDirection::Down => {
            let stops = valid_cursor_stops(content);
            let safe_cursor = match stops.binary_search(&clamped) {
                Ok(idx) => stops[idx],
                Err(ins) => stops[ins.saturating_sub(1)],
            };
            let placement = place_horizontal(content, max_width, font_size_px, measure_cluster);
            let cur_line = placement.stop_lines[safe_cursor];
            let cur_x = placement.stop_x[safe_cursor];
            let target_line = if key == CursorMoveDirection::Up {
                if cur_line == 0 {
                    return safe_cursor;
                }
                cur_line - 1
            } else {
                if cur_line + 1 >= placement.total_lines {
                    return safe_cursor;
                }
                cur_line + 1
            };

            let mut best_stop = safe_cursor;
            let mut best_dist = f32::MAX;
            for &s in &stops {
                if placement.stop_lines[s] == target_line {
                    let dist = (placement.stop_x[s] - cur_x).abs();
                    if dist < best_dist {
                        best_dist = dist;
                        best_stop = s;
                    }
                }
            }
            best_stop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_valid_cursor_stops(content: &str) -> Vec<usize> {
        let mut stops = Vec::with_capacity(content.chars().count() + 1);
        let mut pos = 0usize;
        stops.push(0);
        while pos < content.len() {
            let next = next_cluster_end(content, pos);
            stops.push(next);
            pos = next;
        }
        stops
    }

    // Reference whole-text placements are expanded test-side from
    // the shared paragraph core (the same core `place_vertical` /
    // `place_horizontal` adapt), so this checks the per-byte stop
    // expansion rather than re-deriving the kinsoku algorithm.
    fn reference_place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
        let layout =
            place_vertical_paragraph_with_policy(content, rows_per_col, &DEFAULT_TYPESET_POLICY);
        let total_cols = layout.visual_units as usize;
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
            for k in start..end {
                stop_cols[k] = stop.local_col as usize;
                stop_rows[k] = stop.row as usize;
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
            total_cols,
        }
    }

    fn reference_place_horizontal<F>(
        content: &str,
        max_width: f32,
        font_size_px: f32,
        measure_cluster: F,
    ) -> HorizontalPlacement
    where
        F: FnMut(&str) -> f32,
    {
        let layout = place_horizontal_paragraph_with_policy(
            content,
            max_width,
            font_size_px,
            measure_cluster,
            &DEFAULT_TYPESET_POLICY,
        );
        let total_lines = layout.visual_units as usize;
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
            for k in start..end {
                stop_lines[k] = stop.local_line as usize;
                stop_x[k] = stop.x;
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
            total_lines,
        }
    }

    #[test]
    fn phantom_layout_view_borrows_without_gap_and_owns_with_gap() {
        let content = "あか\u{3099}う";
        let view_none = PhantomLayoutView::build(content, "あか".len(), None);
        assert!(matches!(view_none.layout_content, Cow::Borrowed(_)));
        assert!(std::ptr::eq(
            view_none.layout_content.as_ptr(),
            content.as_ptr()
        ));
        assert!(!view_none.has_gap());
        assert_eq!(view_none.layout_cursor_byte, "あ".len());

        let empty_gap = PhantomDeletionGap {
            anchor_byte: "あ".len(),
            hidden_text: String::new(),
            cursor_at_gap_end: true,
        };
        let view_empty_gap = PhantomLayoutView::build(content, "あ".len(), Some(&empty_gap));
        assert!(matches!(view_empty_gap.layout_content, Cow::Borrowed(_)));
        assert!(std::ptr::eq(
            view_empty_gap.layout_content.as_ptr(),
            content.as_ptr()
        ));
        assert!(!view_empty_gap.has_gap());

        let gap_start = PhantomDeletionGap {
            anchor_byte: "あ".len(),
            hidden_text: "い".to_string(),
            cursor_at_gap_end: false,
        };
        let view_start = PhantomLayoutView::build("あう", "あ".len(), Some(&gap_start));
        assert!(matches!(view_start.layout_content, Cow::Owned(_)));
        assert_eq!(view_start.layout_content.as_ref(), "あいう");
        assert_eq!(view_start.layout_cursor_byte, "あ".len());
        assert!(view_start.is_hidden("あ".len()));

        let gap_end = PhantomDeletionGap {
            anchor_byte: "あ".len(),
            hidden_text: "い".to_string(),
            cursor_at_gap_end: true,
        };
        let view_end = PhantomLayoutView::build("あう", "あ".len(), Some(&gap_end));
        assert!(matches!(view_end.layout_content, Cow::Owned(_)));
        assert_eq!(view_end.layout_content.as_ref(), "あいう");
        assert_eq!(view_end.layout_cursor_byte, "あい".len());
    }

    #[test]
    fn single_pass_layout_and_cursor_stops_match_reference_on_complex_and_long_text() {
        let base_sample = concat!(
            "「吾輩は猫て\u{3099}ある。」(don't panic!) ",
            "v1.2:3,4 well-known path/to/file supercalifragilisticexpialidocious\t",
            "葛\u{E0100}飾 あ\u{FE00} 👍\u{1F3FD} 👨\u{200D}👩\u{200D}👧\u{200D}👦 🇯🇵🇹🇼 ",
            "ca\u{0066}e\u{0301} \"hello,\"\r\n甲\r乙\n",
            "あいう。えおかっ、！？\n",
        );
        let long_sample = base_sample.repeat(30);
        assert!(grapheme_boundaries(&long_sample).len() > 2000);

        let measure = |cluster: &str| {
            if cluster.is_ascii() {
                11.0
            } else {
                22.0
            }
        };

        for sample in ["", "   ", "\r\n\r\n", base_sample, &long_sample] {
            assert_eq!(
                valid_cursor_stops(sample),
                reference_valid_cursor_stops(sample)
            );
            for rows in [1, 3, 5, 20] {
                assert_eq!(
                    place_vertical(sample, rows),
                    reference_place_vertical(sample, rows)
                );
            }
            for max_w in [60.0, 140.0, 320.0] {
                assert_eq!(
                    place_horizontal(sample, max_w, 22.0, measure),
                    reference_place_horizontal(sample, max_w, 22.0, measure)
                );
            }
        }
    }

    #[test]
    fn cursor_movement_snaps_and_navigates_complex_graphemes_across_lines() {
        let content = "か\u{3099}葛\u{E0100}🇯🇵\r\n👨\u{200D}👩\u{200D}👧\u{200D}👦あ";
        let stops = valid_cursor_stops(content);
        let mut cur = 0;
        let mut walked = vec![0];
        while cur < content.len() {
            cur = move_cursor_vertical_rl(content, cur, 4, CursorMoveDirection::Down);
            walked.push(cur);
        }
        assert_eq!(walked, stops);

        let mut walked_back = vec![cur];
        while cur > 0 {
            cur = move_cursor_vertical_rl(content, cur, 4, CursorMoveDirection::Up);
            walked_back.push(cur);
        }
        walked_back.reverse();
        assert_eq!(walked_back, stops);

        // Mid-cluster byte offsets snap backward before stepping
        assert_eq!(
            move_cursor_horizontal(
                content,
                "か".len(),
                400.0,
                22.0,
                CursorMoveDirection::Right,
                |_| 22.0
            ),
            "か\u{3099}".len()
        );
        assert_eq!(
            move_cursor_horizontal(
                content,
                "か\u{3099}葛".len(),
                400.0,
                22.0,
                CursorMoveDirection::Left,
                |_| 22.0
            ),
            0
        );

        let line2_start = "か\u{3099}葛\u{E0100}🇯🇵\r\n".len();
        assert_eq!(
            move_cursor_vertical_rl(content, 0, 20, CursorMoveDirection::Left),
            line2_start
        );
        assert_eq!(
            move_cursor_vertical_rl(content, line2_start, 20, CursorMoveDirection::Right),
            0
        );
        assert_eq!(
            move_cursor_horizontal(content, 0, 400.0, 22.0, CursorMoveDirection::Down, |_| 22.0),
            line2_start
        );
        assert_eq!(
            move_cursor_horizontal(
                content,
                line2_start,
                400.0,
                22.0,
                CursorMoveDirection::Up,
                |_| 22.0
            ),
            0
        );
    }

    #[test]
    fn vertical_push_out_keeps_quote_off_line_start() {
        // 。 may hang alone, but the following 」 would be stranded
        // at the next column head: う is pushed out with both marks.
        let content = "あいう。」え";
        let p = place_vertical(content, 3);
        let cells: Vec<(usize, usize, &str)> = p
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.as_str(content)))
            .collect();
        assert_eq!(
            cells,
            vec![
                (0, 0, "あ"),
                (0, 1, "い"),
                (1, 0, "う"),
                (1, 1, "。"),
                (1, 2, "」"),
                (2, 0, "え"),
            ]
        );
        // A lone 。 at the boundary still hangs (ぶら下げ).
        let hang = place_vertical("あいう。え", 3);
        let period = hang
            .placed
            .iter()
            .find(|c| c.as_str("あいう。え") == "。")
            .unwrap();
        assert_eq!((period.col, period.row), (0, 3));
    }

    #[test]
    fn horizontal_push_out_and_chain_never_overflow() {
        let measure = |_: &str| 20.0f32;
        let content = "あいう。」え";
        let p = place_horizontal(content, 60.0, 20.0, measure);
        let cells: Vec<(usize, i32, &str)> = p
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.as_str(content)))
            .collect();
        assert_eq!(
            cells,
            vec![
                (0, 0, "あ"),
                (0, 20, "い"),
                (1, 0, "う"),
                (1, 20, "。"),
                (1, 40, "」"),
                (2, 0, "え"),
            ]
        );
        // A longer prohibited run may be forced onto a fresh line,
        // but nothing is ever placed past the right bound (except a
        // single permitted hanging mark, none of which fits here).
        let chained = "あいう。」！？え";
        let p = place_horizontal(chained, 60.0, 20.0, measure);
        for c in &p.placed {
            assert!(
                c.x + c.w <= 60.0 + 0.001,
                "overflow: {:?} at x={} w={}",
                c.as_str(chained),
                c.x,
                c.w
            );
        }
        let close = p.placed.iter().find(|c| c.as_str(chained) == "」").unwrap();
        assert_eq!((close.line, close.x as i32), (1, 40));
    }

    #[test]
    fn line_end_and_inseparable_pairs_move_to_next_unit() {
        // Vertical: 「 would take the last row -> next column.
        let v = place_vertical("あい「うえ", 3);
        let bracket = v
            .placed
            .iter()
            .find(|c| c.as_str("あい「うえ") == "「")
            .unwrap();
        assert_eq!((bracket.col, bracket.row), (1, 0));
        // Horizontal: 「 at the right edge with text after it -> next line.
        let h = place_horizontal("あい「う", 60.0, 20.0, |_| 20.0);
        let bracket = h
            .placed
            .iter()
            .find(|c| c.as_str("あい「う") == "「")
            .unwrap();
        assert_eq!((bracket.line, bracket.x as i32), (1, 0));

        // …… and ―― stay together on one column/line.
        for content in ["あい……う", "あい――う"] {
            let pair_char = &content["あい".len().."あい".len() + 3];
            let v = place_vertical(content, 3);
            let pair: Vec<(usize, usize)> = v
                .placed
                .iter()
                .filter(|c| c.as_str(content) == pair_char)
                .map(|c| (c.col, c.row))
                .collect();
            assert_eq!(pair, vec![(1, 0), (1, 1)], "vertical {content}");
            let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
            let pair: Vec<(usize, i32)> = h
                .placed
                .iter()
                .filter(|c| c.as_str(content) == pair_char)
                .map(|c| (c.line, c.x as i32))
                .collect();
            assert_eq!(pair, vec![(1, 0), (1, 20)], "horizontal {content}");
        }
    }

    #[test]
    fn extreme_prohibited_inputs_terminate_with_consistent_stops() {
        let cases = [
            "。".repeat(20),
            "「".repeat(20),
            "…".repeat(9),
            "」。！？".repeat(5),
            "っゃ".repeat(10),
        ];
        for content in &cases {
            let v = place_vertical(content, 3);
            assert_eq!(v.stop_cols.len(), content.len() + 1);
            assert_eq!(v.stop_rows.len(), content.len() + 1);
            let mut covered = 0usize;
            for c in &v.placed {
                assert_eq!(c.start_byte, covered, "vertical {content:?}");
                assert!(c.end_byte > c.start_byte);
                assert_eq!(v.stop_cols[c.start_byte], c.col);
                assert_eq!(v.stop_rows[c.start_byte], c.row);
                assert!(c.col < v.total_cols);
                covered = c.end_byte;
            }
            assert_eq!(covered, content.len(), "vertical {content:?}");
            assert_eq!(
                measure_vertical_paragraph_units(content, 3) as usize,
                v.total_cols,
                "measure/place mismatch vertical {content:?}"
            );

            let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
            assert_eq!(h.stop_lines.len(), content.len() + 1);
            assert_eq!(h.stop_x.len(), content.len() + 1);
            let mut covered = 0usize;
            for c in &h.placed {
                assert_eq!(c.start_byte, covered, "horizontal {content:?}");
                assert!(c.end_byte > c.start_byte);
                assert_eq!(h.stop_lines[c.start_byte], c.line);
                assert_eq!(h.stop_x[c.start_byte].to_bits(), c.x.to_bits());
                assert!(c.line < h.total_lines);
                covered = c.end_byte;
            }
            assert_eq!(covered, content.len(), "horizontal {content:?}");
            assert_eq!(
                measure_horizontal_paragraph_units(content, 60.0, 20.0, |_| 20.0) as usize,
                h.total_lines,
                "measure/place mismatch horizontal {content:?}"
            );
        }
    }

    #[test]
    fn policy_switches_disable_kinsoku_and_hanging() {
        let no_kinsoku = TypesetPolicy {
            line_start_kinsoku: false,
            ..DEFAULT_TYPESET_POLICY
        };
        let p = place_vertical_with_policy("あいう。」え", 3, &no_kinsoku);
        let close = p
            .placed
            .iter()
            .find(|c| c.as_str("あいう。」え") == "」")
            .unwrap();
        assert_eq!((close.col, close.row), (1, 1));
        assert_eq!(p.total_cols, 2);

        let no_hang_no_push = TypesetPolicy {
            max_hanging_chars: 0,
            push_out_kinsoku: false,
            ..DEFAULT_TYPESET_POLICY
        };
        let p = place_vertical_with_policy("あいう。え", 3, &no_hang_no_push);
        let period = p
            .placed
            .iter()
            .find(|c| c.as_str("あいう。え") == "。")
            .unwrap();
        assert_eq!((period.col, period.row), (1, 0));
    }

    #[test]
    fn pane_layout_cache_matches_place_on_kinsoku_text() {
        use crate::config::WriterFontFamily;
        use crate::writer::{LayoutKey, PaneLayoutCache, WriterDocumentBuffer};

        let text = "あいう。」えおかき。";
        let buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(3));
        cache.sync_with_buffer(&buf);
        let layout = cache
            .ensure_paragraph_layout_buf(
                &buf,
                0,
                &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 0.0,
            )
            .clone();
        let whole = place_vertical(text, 3);
        let ParagraphPlaced::Vertical { placed, .. } = &layout.data else {
            unreachable!()
        };
        let cached: Vec<(usize, usize, usize, usize)> = placed
            .iter()
            .map(|i| {
                (
                    i.local_col as usize,
                    i.row as usize,
                    i.rel_start_byte as usize,
                    i.rel_end_byte as usize,
                )
            })
            .collect();
        let expected: Vec<(usize, usize, usize, usize)> = whole
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.start_byte, c.end_byte))
            .collect();
        assert_eq!(cached, expected);
        assert_eq!(layout.visual_units as usize, whole.total_cols);

        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::horizontal(
            60.0,
            WriterFontFamily::Mincho,
            20.0,
            0,
        ));
        cache.sync_with_buffer(&buf);
        let layout = cache
            .ensure_paragraph_layout_buf(
                &buf,
                0,
                &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 20.0,
            )
            .clone();
        let whole = place_horizontal(text, 60.0, 20.0, |_| 20.0);
        let ParagraphPlaced::Horizontal { placed, .. } = &layout.data else {
            unreachable!()
        };
        let cached: Vec<(usize, i32, usize, usize)> = placed
            .iter()
            .map(|i| {
                (
                    i.local_line as usize,
                    i.x as i32,
                    i.rel_start_byte as usize,
                    i.rel_end_byte as usize,
                )
            })
            .collect();
        let expected: Vec<(usize, i32, usize, usize)> = whole
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.start_byte, c.end_byte))
            .collect();
        assert_eq!(cached, expected);
        assert_eq!(layout.visual_units as usize, whole.total_lines);
    }

    #[test]
    fn line_end_bracket_before_newline_makes_no_empty_unit() {
        use crate::config::WriterFontFamily;
        use crate::writer::{LayoutKey, PaneLayoutCache, WriterDocumentBuffer};

        let content = "あい「\nう";
        let v = place_vertical(content, 3);
        let cells: Vec<(usize, usize, &str)> = v
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.as_str(content)))
            .collect();
        assert_eq!(
            cells,
            vec![(0, 0, "あ"), (0, 1, "い"), (0, 2, "「"), (1, 0, "う")]
        );
        assert_eq!(v.total_cols, 2, "no empty column before the newline");

        let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
        let cells: Vec<(usize, i32, &str)> = h
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.as_str(content)))
            .collect();
        assert_eq!(
            cells,
            vec![(0, 0, "あ"), (0, 20, "い"), (0, 40, "「"), (1, 0, "う")]
        );
        assert_eq!(h.total_lines, 2, "no empty line before the newline");

        // The paragraph cache (which splits at the newline) agrees.
        let buf = WriterDocumentBuffer::new(content);
        let mut cache = PaneLayoutCache::new();
        cache.sync_and_prepare(
            &buf,
            LayoutKey::vertical(3),
            &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 0.0,
        );
        assert_eq!(cache.total_paras(), 2);
        assert_eq!(cache.total_units(), v.total_cols);

        let mut cache = PaneLayoutCache::new();
        cache.sync_and_prepare(
            &buf,
            LayoutKey::horizontal(60.0, WriterFontFamily::Mincho, 20.0, 0),
            &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 20.0,
        );
        assert_eq!(cache.total_paras(), 2);
        assert_eq!(cache.total_units(), h.total_lines);
    }

    #[test]
    fn western_word_is_never_split_by_japanese_push_out() {
        // Vertical: "abc" fills the column; 。 hangs and 」 is
        // force-broken instead of pushing "c" out of the word.
        let content = "abc。」";
        let v = place_vertical(content, 3);
        let col_row = |needle: &str| {
            let c = v
                .placed
                .iter()
                .find(|c| c.as_str(content) == needle)
                .unwrap();
            (c.col, c.row)
        };
        assert_eq!(col_row("a"), (0, 0));
        assert_eq!(col_row("b"), (0, 1));
        assert_eq!(col_row("c"), (0, 2));
        assert_eq!(col_row("。"), (0, 3));
        assert_eq!(col_row("」"), (1, 0));

        // Horizontal: same, the word stays intact on line 0.
        let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
        let line_of = |needle: &str| {
            h.placed
                .iter()
                .find(|c| c.as_str(content) == needle)
                .unwrap()
                .line
        };
        assert_eq!((line_of("a"), line_of("b"), line_of("c")), (0, 0, 0));

        // A word after a space also stays together in both directions.
        let spaced = "ab cd」";
        let v = place_vertical(spaced, 3);
        let col_of = |needle: &str| {
            v.placed
                .iter()
                .find(|c| c.as_str(spaced) == needle)
                .unwrap()
                .col
        };
        assert_eq!((col_of("c"), col_of("d")), (1, 1));
        let h = place_horizontal(spaced, 60.0, 20.0, |_| 20.0);
        let line_of = |needle: &str| {
            h.placed
                .iter()
                .find(|c| c.as_str(spaced) == needle)
                .unwrap()
                .line
        };
        assert_eq!((line_of("c"), line_of("d")), (1, 1));
    }

    #[test]
    fn vertical_hanging_eof_cursor_sits_below_period() {
        let content = "あいう。";
        let p = place_vertical(content, 3);
        let period = p.placed.iter().find(|c| c.as_str(content) == "。").unwrap();
        assert_eq!((period.col, period.row), (0, 3));
        assert_eq!(p.total_cols, 1, "hanging must not open a new column");
        assert_eq!(p.stop_cols[content.len()], 0);
        assert_eq!(p.stop_rows[content.len()], 4);

        // A space after the hanging mark starts the next column.
        let spaced = "あいう。 え";
        let p = place_vertical(spaced, 3);
        let space = p.placed.iter().find(|c| c.as_str(spaced) == " ").unwrap();
        assert_eq!((space.col, space.row), (1, 0));
        let next = p.placed.iter().find(|c| c.as_str(spaced) == "え").unwrap();
        assert_eq!((next.col, next.row), (1, 1));

        // The newline stop after a hanging mark is equally below it.
        let broken = "あいう。\nえ";
        let p = place_vertical(broken, 3);
        let newline_at = "あいう。".len();
        assert_eq!(p.stop_cols[newline_at], 0);
        assert_eq!(p.stop_rows[newline_at], 4);
        let next = p.placed.iter().find(|c| c.as_str(broken) == "え").unwrap();
        assert_eq!((next.col, next.row), (1, 0));
        assert_eq!(p.total_cols, 2);
    }
}
