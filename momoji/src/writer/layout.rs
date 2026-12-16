use crate::ime::KeyCode;
use crate::writer::cjk_rules::{
    grapheme_boundaries, is_breaking_space, is_line_start_prohibited, next_cluster_end,
    next_word_unit_cluster_end, prev_cluster_start, snap_to_cluster_boundary,
};
use std::borrow::Cow;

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

pub fn place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
    let boundaries = grapheme_boundaries(content);
    place_vertical_with_boundaries(content, rows_per_col, &boundaries)
}

fn place_vertical_with_boundaries(
    content: &str,
    rows_per_col: usize,
    boundaries: &[usize],
) -> VerticalPlacement {
    let safe_rows = rows_per_col.max(1);
    let len = content.len();
    let cluster_count = boundaries.len().saturating_sub(1);
    let mut placed = Vec::with_capacity(cluster_count);
    let mut stop_cols = vec![0usize; len + 1];
    let mut stop_rows = vec![0usize; len + 1];

    let mut col = 0usize;
    let mut row = 0usize;
    let mut idx = 0usize;

    while idx < cluster_count {
        let unit_end_idx = next_word_unit_cluster_end(content, boundaries, idx);
        let i = boundaries[idx];
        let unit_end = boundaries[unit_end_idx];

        if matches!(&content[i..unit_end], "\n" | "\r\n" | "\r") {
            for k in i..unit_end {
                stop_cols[k] = col;
                stop_rows[k] = row.min(safe_rows);
            }
            col += 1;
            row = 0;
            idx = unit_end_idx;
            continue;
        }

        if is_breaking_space(content, i, unit_end) {
            if row >= safe_rows {
                stop_cols[i] = col;
                stop_rows[i] = safe_rows;
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    start_byte: i,
                    end_byte: unit_end,
                });
            } else {
                stop_cols[i] = col;
                stop_rows[i] = row;
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    start_byte: i,
                    end_byte: unit_end,
                });
                row += 1;
            }
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = &content[i..unit_end];
            if row == safe_rows && is_line_start_prohibited(cluster) {
                for k in i..unit_end {
                    stop_cols[k] = col;
                    stop_rows[k] = row;
                }
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    start_byte: i,
                    end_byte: unit_end,
                });
                col += 1;
                row = 0;
            } else {
                if row >= safe_rows {
                    col += 1;
                    row = 0;
                }
                for k in i..unit_end {
                    stop_cols[k] = col;
                    stop_rows[k] = row;
                }
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    start_byte: i,
                    end_byte: unit_end,
                });
                row += 1;
            }
            idx = unit_end_idx;
            continue;
        }

        // Multi-cluster Western word unit
        let word_len = unit_end_idx - idx;
        if row > 0 && row + word_len > safe_rows && word_len <= safe_rows {
            col += 1;
            row = 0;
        }

        for cidx in idx..unit_end_idx {
            let cs = boundaries[cidx];
            let ce = boundaries[cidx + 1];
            if row >= safe_rows {
                col += 1;
                row = 0;
            }
            for k in cs..ce {
                stop_cols[k] = col;
                stop_rows[k] = row;
            }
            placed.push(PlacedVerticalChar {
                col,
                row,
                start_byte: cs,
                end_byte: ce,
            });
            row += 1;
        }
        idx = unit_end_idx;
    }

    stop_cols[len] = col;
    stop_rows[len] = row.min(safe_rows);

    VerticalPlacement {
        placed,
        stop_cols,
        stop_rows,
        total_cols: col + 1,
    }
}

pub fn place_horizontal<F>(
    content: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> HorizontalPlacement
where
    F: FnMut(&str) -> f32,
{
    let boundaries = grapheme_boundaries(content);
    place_horizontal_with_boundaries(
        content,
        max_width,
        font_size_px,
        &boundaries,
        measure_cluster,
    )
}

fn place_horizontal_with_boundaries<F>(
    content: &str,
    max_width: f32,
    font_size_px: f32,
    boundaries: &[usize],
    mut measure_cluster: F,
) -> HorizontalPlacement
where
    F: FnMut(&str) -> f32,
{
    let safe_max_w = max_width.max(font_size_px.max(16.0));
    let len = content.len();
    let cluster_count = boundaries.len().saturating_sub(1);
    let mut placed = Vec::with_capacity(cluster_count);
    let mut stop_lines = vec![0usize; len + 1];
    let mut stop_x = vec![0.0f32; len + 1];
    let mut word_widths: Vec<f32> = Vec::new();

    let mut line = 0usize;
    let mut x = 0.0f32;
    let mut idx = 0usize;

    while idx < cluster_count {
        let unit_end_idx = next_word_unit_cluster_end(content, boundaries, idx);
        let i = boundaries[idx];
        let unit_end = boundaries[unit_end_idx];

        if matches!(&content[i..unit_end], "\n" | "\r\n" | "\r") {
            for k in i..unit_end {
                stop_lines[k] = line;
                stop_x[k] = x;
            }
            line += 1;
            x = 0.0;
            idx = unit_end_idx;
            continue;
        }

        if is_breaking_space(content, i, unit_end) {
            let cluster = &content[i..unit_end];
            let w = measure_cluster(cluster).max(font_size_px * 0.28);
            stop_lines[i] = line;
            stop_x[i] = x;
            placed.push(PlacedHorizontalChar {
                line,
                x,
                w,
                start_byte: i,
                end_byte: unit_end,
            });
            x += w;
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = &content[i..unit_end];
            let w = measure_cluster(cluster).max(font_size_px * 0.25);
            if x > 0.0 && x + w > safe_max_w && !is_line_start_prohibited(cluster) {
                line += 1;
                x = 0.0;
            }
            for k in i..unit_end {
                stop_lines[k] = line;
                stop_x[k] = x;
            }
            placed.push(PlacedHorizontalChar {
                line,
                x,
                w,
                start_byte: i,
                end_byte: unit_end,
            });
            x += w;
            idx = unit_end_idx;
            continue;
        }

        // Multi-cluster Western word unit
        word_widths.clear();
        let mut word_w = 0.0f32;
        for cidx in idx..unit_end_idx {
            let cs = boundaries[cidx];
            let ce = boundaries[cidx + 1];
            let cw = measure_cluster(&content[cs..ce]).max(font_size_px * 0.22);
            word_widths.push(cw);
            word_w += cw;
        }

        if x > 0.0 && x + word_w > safe_max_w && word_w <= safe_max_w {
            line += 1;
            x = 0.0;
        }

        for (offset, &cw) in word_widths.iter().enumerate() {
            let cs = boundaries[idx + offset];
            let ce = boundaries[idx + offset + 1];
            if x > 0.0 && x + cw > safe_max_w {
                line += 1;
                x = 0.0;
            }
            for k in cs..ce {
                stop_lines[k] = line;
                stop_x[k] = x;
            }
            placed.push(PlacedHorizontalChar {
                line,
                x,
                w: cw,
                start_byte: cs,
                end_byte: ce,
            });
            x += cw;
        }
        idx = unit_end_idx;
    }

    stop_lines[len] = line;
    stop_x[len] = x;

    HorizontalPlacement {
        placed,
        stop_lines,
        stop_x,
        total_lines: line + 1,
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
) -> ParagraphLayout {
    let safe_rows = rows_per_col.max(1);
    let boundaries = grapheme_boundaries(para_body);
    let cluster_count = boundaries.len().saturating_sub(1);
    let mut placed = Vec::with_capacity(if collect { cluster_count } else { 0 });
    let mut stops = Vec::with_capacity(if collect { cluster_count + 1 } else { 0 });

    let mut col = 0usize;
    let mut row = 0usize;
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
                    row: paragraph_u32(row.min(safe_rows)),
                });
            }
            col += 1;
            row = 0;
            idx = unit_end_idx;
            continue;
        }

        if is_breaking_space(para_body, start, unit_end) {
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
            }
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = &para_body[start..unit_end];
            if row == safe_rows && is_line_start_prohibited(cluster) {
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
                col += 1;
                row = 0;
            } else {
                if row >= safe_rows {
                    col += 1;
                    row = 0;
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
                row += 1;
            }
            idx = unit_end_idx;
            continue;
        }

        let word_len = unit_end_idx - idx;
        if row > 0 && row + word_len > safe_rows && word_len <= safe_rows {
            col += 1;
            row = 0;
        }
        for cluster_idx in idx..unit_end_idx {
            let cluster_start = boundaries[cluster_idx];
            let cluster_end = boundaries[cluster_idx + 1];
            if row >= safe_rows {
                col += 1;
                row = 0;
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
            row += 1;
        }
        idx = unit_end_idx;
    }

    if collect {
        stops.push(VerticalClusterStop {
            rel_byte: paragraph_u32(para_body.len()),
            local_col: paragraph_u32(col),
            row: paragraph_u32(row.min(safe_rows)),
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
    layout_vertical_paragraph(para_body, rows_per_col, true)
}

/// Computes only the exact column count, without allocating placed items or cursor stops.
pub fn measure_vertical_paragraph_units(para_body: &str, rows_per_col: usize) -> u32 {
    layout_vertical_paragraph(para_body, rows_per_col, false).visual_units
}

fn layout_horizontal_paragraph<F>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    collect: bool,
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
            idx = unit_end_idx;
            continue;
        }

        if is_breaking_space(para_body, start, unit_end) {
            let cluster = &para_body[start..unit_end];
            let width = measure_cluster(cluster).max(font_size_px * 0.28);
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
            idx = unit_end_idx;
            continue;
        }

        if unit_end_idx == idx + 1 {
            let cluster = &para_body[start..unit_end];
            let width = measure_cluster(cluster).max(font_size_px * 0.25);
            if x > 0.0 && x + width > safe_max_w && !is_line_start_prohibited(cluster) {
                line += 1;
                x = 0.0;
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
            idx = unit_end_idx;
            continue;
        }

        word_widths.clear();
        let mut word_width = 0.0f32;
        for cluster_idx in idx..unit_end_idx {
            let cluster_start = boundaries[cluster_idx];
            let cluster_end = boundaries[cluster_idx + 1];
            let width =
                measure_cluster(&para_body[cluster_start..cluster_end]).max(font_size_px * 0.22);
            word_widths.push(width);
            word_width += width;
        }
        if x > 0.0 && x + word_width > safe_max_w && word_width <= safe_max_w {
            line += 1;
            x = 0.0;
        }
        for (offset, &width) in word_widths.iter().enumerate() {
            let cluster_start = boundaries[idx + offset];
            let cluster_end = boundaries[idx + offset + 1];
            if x > 0.0 && x + width > safe_max_w {
                line += 1;
                x = 0.0;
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
        }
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
    layout_horizontal_paragraph(para_body, max_width, font_size_px, true, measure_cluster)
}

/// Computes only the exact line count, without allocating placed items or cursor stops.
pub fn measure_horizontal_paragraph_units<F: FnMut(&str) -> f32>(
    para_body: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> u32 {
    layout_horizontal_paragraph(para_body, max_width, font_size_px, false, measure_cluster)
        .visual_units
}

fn valid_cursor_stops(content: &str) -> Vec<usize> {
    grapheme_boundaries(content)
}

pub fn move_cursor_vertical_rl(
    content: &str,
    cursor_byte: usize,
    rows_per_col: usize,
    key: KeyCode,
) -> usize {
    let clamped = cursor_byte.min(content.len());
    match key {
        KeyCode::Up => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor > 0 {
                prev_cluster_start(content, safe_cursor)
            } else {
                0
            }
        }
        KeyCode::Down => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor < content.len() {
                next_cluster_end(content, safe_cursor)
            } else {
                content.len()
            }
        }
        KeyCode::Right | KeyCode::Left => {
            let stops = valid_cursor_stops(content);
            let safe_cursor = match stops.binary_search(&clamped) {
                Ok(idx) => stops[idx],
                Err(ins) => stops[ins.saturating_sub(1)],
            };
            let placement = place_vertical_with_boundaries(content, rows_per_col, &stops);
            let cur_col = placement.stop_cols[safe_cursor];
            let cur_row = placement.stop_rows[safe_cursor];
            // Vertical RL: Right moves to previous column (col - 1), Left moves to next column (col + 1)
            let target_col = if key == KeyCode::Right {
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
        _ => snap_to_cluster_boundary(content, clamped),
    }
}

pub fn move_cursor_horizontal<F>(
    content: &str,
    cursor_byte: usize,
    max_width: f32,
    font_size_px: f32,
    key: KeyCode,
    measure_cluster: F,
) -> usize
where
    F: FnMut(&str) -> f32,
{
    let clamped = cursor_byte.min(content.len());
    match key {
        KeyCode::Left => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor > 0 {
                prev_cluster_start(content, safe_cursor)
            } else {
                0
            }
        }
        KeyCode::Right => {
            let safe_cursor = snap_to_cluster_boundary(content, clamped);
            if safe_cursor < content.len() {
                next_cluster_end(content, safe_cursor)
            } else {
                content.len()
            }
        }
        KeyCode::Up | KeyCode::Down => {
            let stops = valid_cursor_stops(content);
            let safe_cursor = match stops.binary_search(&clamped) {
                Ok(idx) => stops[idx],
                Err(ins) => stops[ins.saturating_sub(1)],
            };
            let placement = place_horizontal_with_boundaries(
                content,
                max_width,
                font_size_px,
                &stops,
                measure_cluster,
            );
            let cur_line = placement.stop_lines[safe_cursor];
            let cur_x = placement.stop_x[safe_cursor];
            let target_line = if key == KeyCode::Up {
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
        _ => snap_to_cluster_boundary(content, clamped),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::cjk_rules::next_word_unit_end;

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

    fn reference_place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
        let safe_rows = rows_per_col.max(1);
        let len = content.len();
        let mut placed = Vec::with_capacity(content.chars().count());
        let mut stop_cols = vec![0usize; len + 1];
        let mut stop_rows = vec![0usize; len + 1];

        let mut col = 0usize;
        let mut row = 0usize;
        let mut i = 0usize;

        while i < len {
            let unit_end = next_word_unit_end(content, i);
            if matches!(&content[i..unit_end], "\n" | "\r\n" | "\r") {
                for k in i..unit_end {
                    stop_cols[k] = col;
                    stop_rows[k] = row.min(safe_rows);
                }
                col += 1;
                row = 0;
                i = unit_end;
                continue;
            }

            if is_breaking_space(content, i, unit_end) {
                if row >= safe_rows {
                    stop_cols[i] = col;
                    stop_rows[i] = safe_rows;
                    placed.push(PlacedVerticalChar {
                        col,
                        row,
                        start_byte: i,
                        end_byte: unit_end,
                    });
                } else {
                    stop_cols[i] = col;
                    stop_rows[i] = row;
                    placed.push(PlacedVerticalChar {
                        col,
                        row,
                        start_byte: i,
                        end_byte: unit_end,
                    });
                    row += 1;
                }
                i = unit_end;
                continue;
            }

            let first_end = next_cluster_end(content, i);
            if unit_end == first_end {
                let cluster = &content[i..first_end];
                if row == safe_rows && is_line_start_prohibited(cluster) {
                    for k in i..first_end {
                        stop_cols[k] = col;
                        stop_rows[k] = row;
                    }
                    placed.push(PlacedVerticalChar {
                        col,
                        row,
                        start_byte: i,
                        end_byte: first_end,
                    });
                    col += 1;
                    row = 0;
                } else {
                    if row >= safe_rows {
                        col += 1;
                        row = 0;
                    }
                    for k in i..first_end {
                        stop_cols[k] = col;
                        stop_rows[k] = row;
                    }
                    placed.push(PlacedVerticalChar {
                        col,
                        row,
                        start_byte: i,
                        end_byte: first_end,
                    });
                    row += 1;
                }
                i = first_end;
                continue;
            }

            let mut word_clusters = Vec::new();
            let mut cpos = i;
            while cpos < unit_end {
                let cend = next_cluster_end(content, cpos);
                word_clusters.push((cpos, cend));
                cpos = cend;
            }

            if row > 0 && row + word_clusters.len() > safe_rows && word_clusters.len() <= safe_rows
            {
                col += 1;
                row = 0;
            }

            for (cs, ce) in word_clusters {
                if row >= safe_rows {
                    col += 1;
                    row = 0;
                }
                for k in cs..ce {
                    stop_cols[k] = col;
                    stop_rows[k] = row;
                }
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    start_byte: cs,
                    end_byte: ce,
                });
                row += 1;
            }
            i = unit_end;
        }

        stop_cols[len] = col;
        stop_rows[len] = row.min(safe_rows);

        VerticalPlacement {
            placed,
            stop_cols,
            stop_rows,
            total_cols: col + 1,
        }
    }

    fn reference_place_horizontal<F>(
        content: &str,
        max_width: f32,
        font_size_px: f32,
        mut measure_cluster: F,
    ) -> HorizontalPlacement
    where
        F: FnMut(&str) -> f32,
    {
        let safe_max_w = max_width.max(font_size_px.max(16.0));
        let len = content.len();
        let mut placed = Vec::with_capacity(content.chars().count());
        let mut stop_lines = vec![0usize; len + 1];
        let mut stop_x = vec![0.0f32; len + 1];

        let mut line = 0usize;
        let mut x = 0.0f32;
        let mut i = 0usize;

        while i < len {
            let unit_end = next_word_unit_end(content, i);
            if matches!(&content[i..unit_end], "\n" | "\r\n" | "\r") {
                for k in i..unit_end {
                    stop_lines[k] = line;
                    stop_x[k] = x;
                }
                line += 1;
                x = 0.0;
                i = unit_end;
                continue;
            }

            if is_breaking_space(content, i, unit_end) {
                let cluster = &content[i..unit_end];
                let w = measure_cluster(cluster).max(font_size_px * 0.28);
                stop_lines[i] = line;
                stop_x[i] = x;
                placed.push(PlacedHorizontalChar {
                    line,
                    x,
                    w,
                    start_byte: i,
                    end_byte: unit_end,
                });
                x += w;
                i = unit_end;
                continue;
            }

            let first_end = next_cluster_end(content, i);
            if unit_end == first_end {
                let cluster = &content[i..first_end];
                let w = measure_cluster(cluster).max(font_size_px * 0.25);
                if x > 0.0 && x + w > safe_max_w && !is_line_start_prohibited(cluster) {
                    line += 1;
                    x = 0.0;
                }
                for k in i..first_end {
                    stop_lines[k] = line;
                    stop_x[k] = x;
                }
                placed.push(PlacedHorizontalChar {
                    line,
                    x,
                    w,
                    start_byte: i,
                    end_byte: first_end,
                });
                x += w;
                i = first_end;
                continue;
            }

            let mut word_clusters = Vec::new();
            let mut word_w = 0.0f32;
            let mut cpos = i;
            while cpos < unit_end {
                let cend = next_cluster_end(content, cpos);
                let cw = measure_cluster(&content[cpos..cend]).max(font_size_px * 0.22);
                word_clusters.push((cpos, cend, cw));
                word_w += cw;
                cpos = cend;
            }

            if x > 0.0 && x + word_w > safe_max_w && word_w <= safe_max_w {
                line += 1;
                x = 0.0;
            }

            for (cs, ce, cw) in word_clusters {
                if x > 0.0 && x + cw > safe_max_w {
                    line += 1;
                    x = 0.0;
                }
                for k in cs..ce {
                    stop_lines[k] = line;
                    stop_x[k] = x;
                }
                placed.push(PlacedHorizontalChar {
                    line,
                    x,
                    w: cw,
                    start_byte: cs,
                    end_byte: ce,
                });
                x += cw;
            }
            i = unit_end;
        }

        stop_lines[len] = line;
        stop_x[len] = x;

        HorizontalPlacement {
            placed,
            stop_lines,
            stop_x,
            total_lines: line + 1,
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
            cur = move_cursor_vertical_rl(content, cur, 4, KeyCode::Down);
            walked.push(cur);
        }
        assert_eq!(walked, stops);

        let mut walked_back = vec![cur];
        while cur > 0 {
            cur = move_cursor_vertical_rl(content, cur, 4, KeyCode::Up);
            walked_back.push(cur);
        }
        walked_back.reverse();
        assert_eq!(walked_back, stops);

        // Mid-cluster byte offsets snap backward before stepping
        assert_eq!(
            move_cursor_horizontal(content, "か".len(), 400.0, 22.0, KeyCode::Right, |_| 22.0),
            "か\u{3099}".len()
        );
        assert_eq!(
            move_cursor_horizontal(
                content,
                "か\u{3099}葛".len(),
                400.0,
                22.0,
                KeyCode::Left,
                |_| 22.0
            ),
            0
        );

        let line2_start = "か\u{3099}葛\u{E0100}🇯🇵\r\n".len();
        assert_eq!(
            move_cursor_vertical_rl(content, 0, 20, KeyCode::Left),
            line2_start
        );
        assert_eq!(
            move_cursor_vertical_rl(content, line2_start, 20, KeyCode::Right),
            0
        );
        assert_eq!(
            move_cursor_horizontal(content, 0, 400.0, 22.0, KeyCode::Down, |_| 22.0),
            line2_start
        );
        assert_eq!(
            move_cursor_horizontal(content, line2_start, 400.0, 22.0, KeyCode::Up, |_| 22.0),
            0
        );
    }
}
