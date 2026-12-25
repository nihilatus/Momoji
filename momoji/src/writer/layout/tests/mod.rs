//! Unit tests and whole-text cursor-movement references for `writer::layout`.
//! Production cursor movement goes through `PaneLayoutCache::move_cursor_*`.

mod cache;
mod layout;

use super::{place_horizontal, place_vertical, CursorMoveDirection};
use crate::writer::cjk_rules::{
    grapheme_boundaries, next_cluster_end, prev_cluster_start, snap_to_cluster_boundary,
};

pub(super) fn valid_cursor_stops(content: &str) -> Vec<usize> {
    grapheme_boundaries(content)
}

/// Whole-text reference cursor movement retained for tests only; production
/// cursor movement goes through `PaneLayoutCache` in `layout/cursor.rs`.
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

/// Whole-text reference horizontal cursor movement retained for tests only.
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
