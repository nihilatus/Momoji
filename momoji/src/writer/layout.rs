use crate::ime::KeyCode;
use crate::writer::cjk_rules::{
    is_breaking_space, is_line_start_prohibited, next_cluster_end, next_word_unit_end,
    snap_to_cluster_boundary,
};

#[derive(Debug, Clone)]
pub struct PlacedVerticalChar {
    pub col: usize,
    pub row: usize,
    pub text: String,
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone)]
pub struct VerticalPlacement {
    pub placed: Vec<PlacedVerticalChar>,
    pub stop_cols: Vec<usize>,
    pub stop_rows: Vec<usize>,
    pub total_cols: usize,
}

#[derive(Debug, Clone)]
pub struct PlacedHorizontalChar {
    pub line: usize,
    pub x: f32,
    pub text: String,
    pub w: f32,
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone)]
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
pub struct PhantomLayoutView {
    pub layout_content: String,
    pub layout_cursor_byte: usize,
    pub hidden_start_byte: usize,
    pub hidden_end_byte: usize,
}

impl PhantomLayoutView {
    pub fn build(content: &str, cursor_byte: usize, gap: Option<&PhantomDeletionGap>) -> Self {
        let safe_cursor = snap_to_cluster_boundary(content, cursor_byte.min(content.len()));
        let Some(gap) = gap.filter(|g| !g.hidden_text.is_empty()) else {
            return Self {
                layout_content: content.to_string(),
                layout_cursor_byte: safe_cursor,
                hidden_start_byte: usize::MAX,
                hidden_end_byte: usize::MAX,
            };
        };
        let anchor = snap_to_cluster_boundary(content, gap.anchor_byte.min(content.len()));
        let hidden_len = gap.hidden_text.len();
        let mut layout_content = String::with_capacity(content.len() + hidden_len);
        layout_content.push_str(&content[..anchor]);
        layout_content.push_str(&gap.hidden_text);
        layout_content.push_str(&content[anchor..]);

        let layout_cursor = if safe_cursor > anchor || (safe_cursor == anchor && gap.cursor_at_gap_end) {
            safe_cursor + hidden_len
        } else {
            safe_cursor
        };

        Self {
            layout_content,
            layout_cursor_byte: layout_cursor,
            hidden_start_byte: anchor,
            hidden_end_byte: anchor + hidden_len,
        }
    }

    pub fn has_gap(&self) -> bool {
        self.hidden_start_byte < self.hidden_end_byte && self.hidden_end_byte <= self.layout_content.len()
    }

    pub fn is_hidden(&self, byte_idx: usize) -> bool {
        self.has_gap() && byte_idx >= self.hidden_start_byte && byte_idx < self.hidden_end_byte
    }
}

pub fn place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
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
        if unit_end == i + 1 && content.as_bytes()[i] == b'\n' {
            stop_cols[i] = col;
            stop_rows[i] = row.min(safe_rows);
            col += 1;
            row = 0;
            i = unit_end;
            continue;
        }

        if is_breaking_space(content, i, unit_end) {
            let cluster = content[i..unit_end].to_string();
            if row >= safe_rows {
                stop_cols[i] = col;
                stop_rows[i] = safe_rows;
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    text: cluster,
                    start_byte: i,
                    end_byte: unit_end,
                });
            } else {
                stop_cols[i] = col;
                stop_rows[i] = row;
                placed.push(PlacedVerticalChar {
                    col,
                    row,
                    text: cluster,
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
                    text: cluster.to_string(),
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
                    text: cluster.to_string(),
                    start_byte: i,
                    end_byte: first_end,
                });
                row += 1;
            }
            i = first_end;
            continue;
        }

        // Multi-cluster Western word unit
        let mut word_clusters = Vec::new();
        let mut cpos = i;
        while cpos < unit_end {
            let cend = next_cluster_end(content, cpos);
            word_clusters.push((cpos, cend));
            cpos = cend;
        }

        if row > 0 && row + word_clusters.len() > safe_rows && word_clusters.len() <= safe_rows {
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
                text: content[cs..ce].to_string(),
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

pub fn place_horizontal<F>(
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
        if unit_end == i + 1 && content.as_bytes()[i] == b'\n' {
            stop_lines[i] = line;
            stop_x[i] = x;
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
                text: cluster.to_string(),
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
                text: cluster.to_string(),
                w,
                start_byte: i,
                end_byte: first_end,
            });
            x += w;
            i = first_end;
            continue;
        }

        // Multi-cluster Western word unit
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
                text: content[cs..ce].to_string(),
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

fn valid_cursor_stops(content: &str) -> Vec<usize> {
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

pub fn move_cursor_vertical_rl(
    content: &str,
    cursor_byte: usize,
    rows_per_col: usize,
    key: KeyCode,
) -> usize {
    let safe_cursor = snap_to_cluster_boundary(content, cursor_byte.min(content.len()));
    let stops = valid_cursor_stops(content);
    let pos_idx = stops.binary_search(&safe_cursor).unwrap_or(0);

    match key {
        KeyCode::Up => {
            if pos_idx > 0 {
                stops[pos_idx - 1]
            } else {
                0
            }
        }
        KeyCode::Down => {
            if pos_idx + 1 < stops.len() {
                stops[pos_idx + 1]
            } else {
                content.len()
            }
        }
        KeyCode::Right | KeyCode::Left => {
            let placement = place_vertical(content, rows_per_col);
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
        _ => safe_cursor,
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
    let safe_cursor = snap_to_cluster_boundary(content, cursor_byte.min(content.len()));
    let stops = valid_cursor_stops(content);
    let pos_idx = stops.binary_search(&safe_cursor).unwrap_or(0);

    match key {
        KeyCode::Left => {
            if pos_idx > 0 {
                stops[pos_idx - 1]
            } else {
                0
            }
        }
        KeyCode::Right => {
            if pos_idx + 1 < stops.len() {
                stops[pos_idx + 1]
            } else {
                content.len()
            }
        }
        KeyCode::Up | KeyCode::Down => {
            let placement = place_horizontal(content, max_width, font_size_px, measure_cluster);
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
        _ => safe_cursor,
    }
}
