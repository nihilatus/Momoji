use super::cache::PaneLayoutCache;
use super::model::{
    CursorMoveDirection, HorizontalClusterStop, LayoutKey, LayoutParaIdx, ParagraphLayout,
    ParagraphPlaced, VerticalClusterStop,
};
use crate::kernel::{TextMeasurer, WriterFontFamily, WritingDirection};
use crate::writer::buffer::WriterDocumentBuffer;
use crate::writer::inline_text::{
    project_paragraph_with_mode, InlineProjectionMode, ProjectedParagraph,
};

/// Bundled parameters for [`PaneLayoutCache::move_cursor_horizontal`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizontalCursorMoveArgs {
    pub max_width: f32,
    pub font_family: WriterFontFamily,
    pub font_size_px: f32,
    pub font_weight: i8,
    pub ruby_scale_permille: u16,
    pub dir: CursorMoveDirection,
}

impl HorizontalCursorMoveArgs {
    pub fn layout_key(self) -> LayoutKey {
        LayoutKey::horizontal(
            self.max_width,
            self.font_family,
            self.font_size_px,
            self.font_weight,
        )
        .with_ruby_scale_permille(self.ruby_scale_permille)
    }
}

pub(crate) fn vertical_stop_at(
    stops: &[VerticalClusterStop],
    rel_byte: usize,
) -> VerticalClusterStop {
    *find_stop(stops, rel_byte, |stop| stop.rel_byte)
}

pub(crate) fn horizontal_stop_at(
    stops: &[HorizontalClusterStop],
    rel_byte: usize,
) -> HorizontalClusterStop {
    *find_stop(stops, rel_byte, |stop| stop.rel_byte)
}

impl PaneLayoutCache {
    pub(crate) fn cursor_start_unit_buf<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        cursor_byte: usize,
        units_per_page: usize,
        measurer: &mut M,
    ) -> usize {
        let key = self.layout_key.expect("layout key must be initialized");
        let cursor = buf.snap_to_editable_position_at(cursor_byte.min(buf.byte_len()));
        let (para_idx, para_start) = self.byte_to_para(cursor);
        let local_unit = {
            let layout = self.ensure_paragraph_layout_buf(buf, para_idx, measurer);
            match &layout.data {
                ParagraphPlaced::Vertical { stops, .. } => {
                    debug_assert_eq!(key.direction, WritingDirection::VerticalRl);
                    vertical_stop_at(stops, cursor - para_start).local_col as usize
                }
                ParagraphPlaced::Horizontal { stops, .. } => {
                    debug_assert_eq!(key.direction, WritingDirection::Horizontal);
                    horizontal_stop_at(stops, cursor - para_start).local_line as usize
                }
            }
        };
        let cursor_unit = self.paragraph_info(para_idx).unwrap().para_start_unit + local_unit;
        cursor_unit.saturating_sub(units_per_page.max(1).saturating_sub(1))
    }

    fn sync_and_locate_cursor(
        &mut self,
        buf: &WriterDocumentBuffer,
        key: LayoutKey,
        clamped_cursor: usize,
    ) -> (usize, LayoutParaIdx, usize) {
        self.set_layout_key(key);
        self.sync_with_buffer(buf);
        let cursor = buf.snap_to_editable_position_at(clamped_cursor);
        let (para_idx, para_start) = self.byte_to_para(cursor);
        (cursor, para_idx, para_start)
    }

    pub fn move_cursor_vertical_rl(
        &mut self,
        buf: &WriterDocumentBuffer,
        rows_per_col: usize,
        ruby_scale_permille: u16,
        dir: CursorMoveDirection,
    ) -> usize {
        let clamped = buf.cursor().min(buf.byte_len());
        let key = LayoutKey::vertical(rows_per_col).with_ruby_scale_permille(ruby_scale_permille);
        match dir {
            CursorMoveDirection::Up => {
                step_cursor_cluster(buf, clamped, false, key.projection_mode())
            }
            CursorMoveDirection::Down => {
                step_cursor_cluster(buf, clamped, true, key.projection_mode())
            }
            CursorMoveDirection::Right | CursorMoveDirection::Left => {
                let (cursor, para_idx, para_start) = self.sync_and_locate_cursor(buf, key, clamped);
                let rel_cursor = cursor - para_start;
                let (current_unit, current_pos, current_units) = {
                    let layout = self.ensure_vertical_paragraph_layout_buf(buf, para_idx);
                    let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                        unreachable!("vertical key produces vertical layout")
                    };
                    let stop = vertical_stop_at(stops, rel_cursor);
                    (
                        stop.local_col as usize,
                        stop.row as usize,
                        layout.visual_units as usize,
                    )
                };
                // Vertical RL: Left advances to the next column, Right goes back.
                let forward = dir == CursorMoveDirection::Left;
                let Some((target_para, target_unit)) =
                    adjacent_paragraph_unit(self, para_idx, current_unit, current_units, forward)
                else {
                    return cursor;
                };
                let target_start = self.paragraph_info(target_para).unwrap().para_start_byte;
                let layout = self.ensure_vertical_paragraph_layout_buf(buf, target_para);
                let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                    unreachable!("vertical key produces vertical layout")
                };
                let target_unit = target_unit.resolve(layout.visual_units as usize);
                nearest_stop_byte(
                    stops.iter().map(|stop| {
                        (
                            stop.local_col as usize,
                            stop.row as usize,
                            stop.rel_byte as usize,
                        )
                    }),
                    target_start,
                    target_unit,
                    current_pos,
                    cursor,
                    usize::MAX,
                    |a, b| a.abs_diff(b),
                )
            }
        }
    }

    pub fn move_cursor_horizontal<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        args: HorizontalCursorMoveArgs,
        measurer: &mut M,
    ) -> usize {
        let clamped = buf.cursor().min(buf.byte_len());
        let key = args.layout_key();
        match args.dir {
            CursorMoveDirection::Left => {
                step_cursor_cluster(buf, clamped, false, key.projection_mode())
            }
            CursorMoveDirection::Right => {
                step_cursor_cluster(buf, clamped, true, key.projection_mode())
            }
            CursorMoveDirection::Up | CursorMoveDirection::Down => {
                let (cursor, para_idx, para_start) = self.sync_and_locate_cursor(buf, key, clamped);
                let rel_cursor = cursor - para_start;
                let (current_unit, current_pos, current_units) = {
                    let layout = self.ensure_paragraph_layout_buf(buf, para_idx, measurer);
                    let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                        unreachable!("horizontal key produces horizontal layout")
                    };
                    let stop = horizontal_stop_at(stops, rel_cursor);
                    (
                        stop.local_line as usize,
                        stop.x,
                        layout.visual_units as usize,
                    )
                };
                let forward = args.dir == CursorMoveDirection::Down;
                let Some((target_para, target_unit)) =
                    adjacent_paragraph_unit(self, para_idx, current_unit, current_units, forward)
                else {
                    return cursor;
                };
                let target_start = self.paragraph_info(target_para).unwrap().para_start_byte;
                let layout = self.ensure_paragraph_layout_buf(buf, target_para, measurer);
                let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                    unreachable!("horizontal key produces horizontal layout")
                };
                let target_unit = target_unit.resolve(layout.visual_units as usize);
                nearest_stop_byte(
                    stops
                        .iter()
                        .map(|stop| (stop.local_line as usize, stop.x, stop.rel_byte as usize)),
                    target_start,
                    target_unit,
                    current_pos,
                    cursor,
                    f32::MAX,
                    |a, b| (a - b).abs(),
                )
            }
        }
    }
}

fn find_stop<T>(stops: &[T], rel_byte: usize, stop_rel_byte: impl Fn(&T) -> u32) -> &T {
    match stops.binary_search_by_key(&(rel_byte as u32), stop_rel_byte) {
        Ok(idx) => &stops[idx],
        Err(insertion) => &stops[insertion.saturating_sub(1)],
    }
}

/// Steps one editable grapheme cluster backward or forward inside a paragraph
/// (or across paragraph newlines), routing through
/// [`ProjectedParagraph::snap_raw_offset_to_editable`] and
/// [`ProjectedParagraph::step_editable_cluster`].
fn step_cursor_cluster(
    buf: &WriterDocumentBuffer,
    clamped_cursor: usize,
    forward: bool,
    mode: InlineProjectionMode,
) -> usize {
    let len = buf.byte_len();
    let cursor = buf.snap_to_editable_position_at(clamped_cursor);
    if forward {
        if cursor >= len {
            return len;
        }
        let (para_start, body_end, para_end) = buf.paragraph_raw_bounds_at(cursor);
        if cursor >= body_end {
            return para_end;
        }
        let body = buf.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, mode);
        projected
            .step_editable_cluster(cursor - para_start, 1)
            .map_or(para_end, |rel| para_start + rel)
    } else {
        if cursor == 0 {
            return 0;
        }
        let (para_start, body_end, _para_end) = buf.paragraph_raw_bounds_at(cursor);
        if cursor > body_end {
            return body_end;
        }
        let body = buf.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, mode);
        if let Some(rel) = projected.step_editable_cluster(cursor - para_start, -1) {
            para_start + rel
        } else if para_start > 0 {
            buf.snap_to_editable_position_at(buf.prev_cluster_start_at(para_start))
        } else {
            projected.snap_raw_offset_to_editable(0)
        }
    }
}

/// Moves a paragraph-relative cursor inside a projected vertical paragraph
/// layout, skipping non-editable Ruby markup/reading ranges for inline steps
/// and jumping to the nearest editable stop across columns.
/// Returns `None` when cross-column movement leaves the paragraph bounds.
pub fn move_cursor_in_projected_vertical(
    projected: &ProjectedParagraph<'_>,
    layout: &ParagraphLayout,
    rel_cursor: usize,
    dir: CursorMoveDirection,
) -> Option<usize> {
    let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
        panic!("move_cursor_in_projected_vertical requires a vertical layout");
    };
    let cursor = projected.snap_raw_offset_to_editable(rel_cursor);
    match dir {
        CursorMoveDirection::Up => Some(
            projected
                .step_editable_cluster(cursor, -1)
                .unwrap_or(cursor),
        ),
        CursorMoveDirection::Down => {
            Some(projected.step_editable_cluster(cursor, 1).unwrap_or(cursor))
        }
        CursorMoveDirection::Right | CursorMoveDirection::Left => {
            let stop = vertical_stop_at(stops, cursor);
            let cur_col = stop.local_col as usize;
            let total_cols = layout.visual_units as usize;
            let target_col = if dir == CursorMoveDirection::Left {
                (cur_col + 1 < total_cols).then_some(cur_col + 1)?
            } else {
                cur_col.checked_sub(1)?
            };
            let best = nearest_stop_byte(
                stops.iter().map(|s| {
                    (
                        s.local_col as usize,
                        s.row as usize,
                        projected.snap_raw_offset_to_editable(s.rel_byte as usize),
                    )
                }),
                0,
                target_col,
                stop.row as usize,
                cursor,
                usize::MAX,
                |a, b| a.abs_diff(b),
            );
            Some(projected.snap_raw_offset_to_editable(best))
        }
    }
}

/// Moves a paragraph-relative cursor inside a projected horizontal paragraph
/// layout, skipping non-editable Ruby markup/reading ranges for inline steps
/// and jumping to the nearest editable stop across lines.
/// Returns `None` when cross-line movement leaves the paragraph bounds.
pub fn move_cursor_in_projected_horizontal(
    projected: &ProjectedParagraph<'_>,
    layout: &ParagraphLayout,
    rel_cursor: usize,
    dir: CursorMoveDirection,
) -> Option<usize> {
    let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
        panic!("move_cursor_in_projected_horizontal requires a horizontal layout");
    };
    let cursor = projected.snap_raw_offset_to_editable(rel_cursor);
    match dir {
        CursorMoveDirection::Left => Some(
            projected
                .step_editable_cluster(cursor, -1)
                .unwrap_or(cursor),
        ),
        CursorMoveDirection::Right => {
            Some(projected.step_editable_cluster(cursor, 1).unwrap_or(cursor))
        }
        CursorMoveDirection::Up | CursorMoveDirection::Down => {
            let stop = horizontal_stop_at(stops, cursor);
            let cur_line = stop.local_line as usize;
            let total_lines = layout.visual_units as usize;
            let target_line = if dir == CursorMoveDirection::Down {
                (cur_line + 1 < total_lines).then_some(cur_line + 1)?
            } else {
                cur_line.checked_sub(1)?
            };
            let best = nearest_stop_byte(
                stops.iter().map(|s| {
                    (
                        s.local_line as usize,
                        s.x,
                        projected.snap_raw_offset_to_editable(s.rel_byte as usize),
                    )
                }),
                0,
                target_line,
                stop.x,
                cursor,
                f32::MAX,
                |a, b| (a - b).abs(),
            );
            Some(projected.snap_raw_offset_to_editable(best))
        }
    }
}

fn nearest_stop_byte<Pos, Dist>(
    stops: impl IntoIterator<Item = (usize, Pos, usize)>,
    target_start: usize,
    target_unit: usize,
    current_pos: Pos,
    fallback: usize,
    mut best_dist: Dist,
    mut distance: impl FnMut(Pos, Pos) -> Dist,
) -> usize
where
    Pos: Copy,
    Dist: PartialOrd,
{
    let mut best_stop = fallback;
    for (unit, pos, rel_byte) in stops {
        if unit == target_unit {
            let dist = distance(pos, current_pos);
            if dist < best_dist {
                best_dist = dist;
                best_stop = target_start + rel_byte;
            }
        }
    }
    best_stop
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetUnit {
    Exact(usize),
    Last,
}

impl TargetUnit {
    fn resolve(self, exact_units: usize) -> usize {
        match self {
            Self::Exact(unit) => unit.min(exact_units.saturating_sub(1)),
            Self::Last => exact_units.saturating_sub(1),
        }
    }
}

fn adjacent_paragraph_unit(
    cache: &PaneLayoutCache,
    para_idx: LayoutParaIdx,
    current_unit: usize,
    current_units: usize,
    forward: bool,
) -> Option<(LayoutParaIdx, TargetUnit)> {
    if forward {
        if current_unit + 1 < current_units {
            Some((para_idx, TargetUnit::Exact(current_unit + 1)))
        } else if para_idx.get() + 1 < cache.total_paras() {
            Some((para_idx.next(), TargetUnit::Exact(0)))
        } else {
            None
        }
    } else if current_unit > 0 {
        Some((para_idx, TargetUnit::Exact(current_unit - 1)))
    } else {
        // The previous paragraph may still be an underestimate. Resolve its
        // final unit only after the caller has materialized the exact layout.
        para_idx.prev().map(|prev| (prev, TargetUnit::Last))
    }
}
