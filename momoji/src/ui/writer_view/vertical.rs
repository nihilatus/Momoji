use super::diff_marks::para_diff_mark;
use super::viewport::{
    pre_materialize_visible_window, resolve_cached_start_unit, virtual_para_start_unit,
    virtual_total_units, virtual_unit_to_para, AutoFollowTarget, VisibleWindowRequest,
};
use super::{CachedRenderCtx, ParagraphDrawCtx, ParagraphSlice};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{
    map_for_vertical, vertical_glyph_offset, DiffKind, ParagraphPlaced, VerticalClusterStop,
    DEFAULT_TYPESET_METRICS,
};

pub(super) fn vertical_stop_at(
    stops: &[VerticalClusterStop],
    rel_byte: usize,
) -> VerticalClusterStop {
    match stops.binary_search_by_key(&(rel_byte as u32), |stop| stop.rel_byte) {
        Ok(idx) => stops[idx],
        Err(insertion) => stops[insertion.saturating_sub(1)],
    }
}

fn draw_vertical_side_bar(
    canvas: &mut GrayCanvas,
    ctx: &ParagraphDrawCtx,
    para_start_unit: usize,
    visual_units: usize,
    kind: DiffKind,
) {
    let font_size_px = ctx.typography.font_size_px;
    let col_step_x = font_size_px * DEFAULT_TYPESET_METRICS.vertical_col_step_ratio;
    let start_col = *ctx.visible_units.start();
    let first_vis_col = para_start_unit.max(start_col);
    let last_vis_col = (para_start_unit + visual_units - 1).min(*ctx.visible_units.end());
    if first_vis_col > last_vis_col {
        return;
    }
    let vis_col = first_vis_col - start_col;
    let center_x = ctx.bounds.right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
    let bar_x = center_x + font_size_px * 0.62;
    match kind {
        DiffKind::Inserted => {
            canvas.fill_rect(
                RectF::new(bar_x - 2.0, ctx.bounds.top, bar_x + 2.0, ctx.bounds.bottom),
                0x00,
            );
        }
        DiffKind::Modified => {
            canvas.fill_rect(
                RectF::new(bar_x - 1.0, ctx.bounds.top, bar_x + 1.0, ctx.bounds.bottom),
                0x00,
            );
        }
        DiffKind::Deleted => {
            canvas.fill_rect(
                RectF::new(bar_x - 4.0, ctx.bounds.top, bar_x - 2.0, ctx.bounds.bottom),
                0x00,
            );
            canvas.fill_rect(
                RectF::new(bar_x + 2.0, ctx.bounds.top, bar_x + 4.0, ctx.bounds.bottom),
                0x00,
            );
        }
        DiffKind::Equal => {}
    }
}

pub(super) fn render_vertical_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut super::WriterViewport,
    cache: &mut crate::writer::PaneLayoutCache,
    ctx: &CachedRenderCtx<'_>,
) {
    let font_size_px = ctx.typography.font_size_px;
    let buf = ctx.buf;
    let overlay = ctx.overlay;
    let bounds = ctx.bounds;
    let cell_step_y = font_size_px * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio;
    let col_step_x = font_size_px * DEFAULT_TYPESET_METRICS.vertical_col_step_ratio;
    let rows_per_col = super::vertical_rows_per_col(bounds.bottom - bounds.top, font_size_px);
    let cols_per_page = ((bounds.right - bounds.left) / col_step_x).floor().max(1.0) as usize;
    viewport.last_rows_per_col = rows_per_col;

    let safe_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
    let (cursor_para, cursor_para_start) = cache.byte_to_para(safe_cursor);
    let (cursor_sub_start_unit, cursor_local_col, cursor_row) =
        if let Some(patch) = overlay.and_then(|o| o.patch_for_para(cursor_para)) {
            let (sub, rel_in_sub) = patch.sub_for_rel(patch.cursor_rel_byte);
            let ParagraphPlaced::Vertical { stops, .. } = &sub.layout.data else {
                unreachable!()
            };
            let stop = vertical_stop_at(stops, rel_in_sub);
            (
                sub.sub_start_unit,
                sub.sub_start_unit + stop.local_col as usize,
                stop.row as usize,
            )
        } else {
            let layout = cache.ensure_paragraph_layout_buf(
                buf,
                cursor_para,
                &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                    fonts.measure_text(s, fam, sz, wt)
                },
            );
            let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                unreachable!()
            };
            let stop = vertical_stop_at(stops, safe_cursor - cursor_para_start);
            (0, stop.local_col as usize, stop.row as usize)
        };
    pre_materialize_visible_window(
        viewport,
        cache,
        buf,
        overlay,
        &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
            fonts.measure_text(s, fam, sz, wt)
        },
        VisibleWindowRequest {
            cursor_para,
            cursor_sub_start_unit,
            cursor_local_unit: cursor_local_col,
            units_per_page: cols_per_page,
        },
    );
    let para_base = virtual_para_start_unit(cache, overlay, cursor_para);
    let cursor_para_start_unit = para_base + cursor_sub_start_unit;
    let cursor_col = para_base + cursor_local_col;

    let total_cols = virtual_total_units(cache, overlay).max(cursor_col + 1);
    let cursor_start_col = cursor_col.saturating_sub(cols_per_page.saturating_sub(1));
    viewport.last_total_units = total_cols;
    viewport.last_units_per_page = cols_per_page;
    viewport.last_cursor_start_unit = cursor_start_col;
    let start_col = resolve_cached_start_unit(
        viewport,
        cache,
        overlay,
        total_cols,
        AutoFollowTarget {
            cursor_para_start_unit,
            cursor_unit: cursor_col,
            units_per_page: cols_per_page,
        },
    );
    viewport.last_displayed_start_unit = start_col;
    let end_col = start_col + cols_per_page - 1;

    let draw_ctx = ParagraphDrawCtx {
        bounds,
        typography: ctx.typography,
        selection: ctx.selection.clone(),
        visible_units: start_col..=end_col,
    };

    let first = virtual_unit_to_para(cache, overlay, start_col);
    let mut para_idx = first.para_idx;
    while para_idx < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
        if para_start_unit > end_col {
            break;
        }
        if let Some(patch) = overlay.and_then(|o| o.patch_for_para(para_idx)) {
            let info = cache.paragraph_info(para_idx).unwrap();
            let mark = para_diff_mark(
                buf,
                ctx.diff,
                info.para_start_byte,
                info.para_body_end_byte - info.para_start_byte,
                false,
            );
            if let Some(mark) = &mark {
                draw_vertical_side_bar(
                    canvas,
                    &draw_ctx,
                    para_start_unit,
                    patch.total_visual_units,
                    mark.kind,
                );
            }
            for sub in &patch.subs {
                let slice = ParagraphSlice {
                    content: &patch.text[sub.byte_range.clone()],
                    layout: &sub.layout,
                    para_start_byte: info.para_start_byte + sub.byte_range.start,
                    para_start_unit: para_start_unit + sub.sub_start_unit,
                    patch_local_base: sub.byte_range.start,
                    clause_spans: &patch.clause_spans,
                    overlay: Some(patch),
                    diff_mark: None,
                };
                draw_vertical_paragraph_cached(canvas, fonts, &slice, &draw_ctx);
            }
        } else {
            let info = cache.paragraph_info(para_idx).unwrap();
            let layout = {
                let mut measurer =
                    |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                        fonts.measure_text(s, fam, sz, wt)
                    };
                cache.ensure_paragraph_layout_buf(buf, para_idx, &mut measurer)
            };
            let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let mark = para_diff_mark(buf, ctx.diff, info.para_start_byte, body_cow.len(), true);
            let slice = ParagraphSlice {
                content: &body_cow,
                layout,
                para_start_byte: info.para_start_byte,
                para_start_unit,
                patch_local_base: 0,
                clause_spans: &[],
                overlay: None,
                diff_mark: mark.as_ref(),
            };
            draw_vertical_paragraph_cached(canvas, fonts, &slice, &draw_ctx);
        }
        para_idx += 1;
    }

    if cursor_col >= start_col && cursor_col <= end_col {
        let vis_col = cursor_col - start_col;
        let cx = bounds.right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let cy = bounds.top + (cursor_row as f32) * cell_step_y + 4.0;
        canvas.draw_hline(
            cx - font_size_px * 0.42,
            cx + font_size_px * 0.42,
            cy,
            4.0,
            0x00,
        );
    }
}

pub(super) fn draw_vertical_paragraph_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    slice: &ParagraphSlice<'_>,
    ctx: &ParagraphDrawCtx,
) {
    let font_size_px = ctx.typography.font_size_px;
    let family = ctx.typography.family;
    let weight_level = ctx.typography.weight_level;
    let right = ctx.bounds.right;
    let top = ctx.bounds.top;
    let ParagraphPlaced::Vertical {
        placed,
        unit_starts,
        ..
    } = &slice.layout.data
    else {
        unreachable!()
    };
    let visual_units = slice.layout.visual_units as usize;
    let start_col = *ctx.visible_units.start();
    let end_col = *ctx.visible_units.end();
    if slice.para_start_unit + visual_units <= start_col || slice.para_start_unit > end_col {
        return;
    }
    let first_local = start_col
        .saturating_sub(slice.para_start_unit)
        .min(visual_units - 1);
    let last_local = end_col
        .saturating_sub(slice.para_start_unit)
        .min(visual_units - 1);
    let item_start = unit_starts[first_local] as usize;
    let item_end = unit_starts[last_local + 1] as usize;
    let cell_step_y = font_size_px * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio;
    let col_step_x = font_size_px * DEFAULT_TYPESET_METRICS.vertical_col_step_ratio;
    let converting = slice.clause_spans.iter().any(|span| span.is_focused);
    let sel_half_w = font_size_px * 0.56;
    let sel_half_h = cell_step_y * 0.5;
    let content = slice.content;

    if let Some(mark) = slice.diff_mark {
        draw_vertical_side_bar(canvas, ctx, slice.para_start_unit, visual_units, mark.kind);
    }

    for item in &placed[item_start..item_end] {
        let rel_start_byte = item.rel_start_byte as usize;
        let rel_end_byte = item.rel_end_byte as usize;
        let local_start_byte = slice.patch_local_base + rel_start_byte;
        if slice
            .overlay
            .is_some_and(|patch| patch.is_hidden_local(local_start_byte))
        {
            continue;
        }
        let global_col = slice.para_start_unit + item.local_col as usize;
        let committed_start_byte = match slice.overlay {
            Some(patch) => patch.committed_byte(local_start_byte),
            None => slice.para_start_byte + rel_start_byte,
        };
        let vis_col = global_col - start_col;
        let center_x = right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let center_y = top + (item.row as f32) * cell_step_y + cell_step_y * 0.5;
        let is_selected = ctx.selection.as_ref().is_some_and(|range| {
            committed_start_byte >= range.start && committed_start_byte < range.end
        });
        let fg_gray = if is_selected {
            canvas.fill_rect(
                RectF::new(
                    center_x - sel_half_w,
                    center_y - sel_half_h,
                    center_x + sel_half_w,
                    center_y + sel_half_h,
                ),
                0x00,
            );
            0xFF
        } else {
            0x00
        };
        let cluster = &content[rel_start_byte..rel_end_byte];
        let glyph = map_for_vertical(cluster);
        if !glyph.text.is_empty() {
            let (offset_x, offset_y) =
                vertical_glyph_offset(&glyph, font_size_px, &DEFAULT_TYPESET_METRICS);
            let (gx, gy) = (center_x + offset_x, center_y + offset_y);
            fonts.draw_vertical_glyph_centered(
                canvas,
                &glyph.text,
                gx,
                gy,
                family,
                font_size_px,
                weight_level,
                glyph.rotate90,
                fg_gray,
            );
        }
        // Clause spans are patch-local (empty for committed slices), so
        // compare directly in patch-local coordinates.
        let clause_start_byte = local_start_byte;
        let clause_end_byte = slice.patch_local_base + rel_end_byte;
        if let Some(span) = slice
            .clause_spans
            .iter()
            .find(|span| clause_start_byte >= span.start_byte && clause_start_byte < span.end_byte)
        {
            let line_x = center_x + font_size_px * 0.58;
            if !converting {
                let half = cell_step_y * 0.30;
                canvas.draw_vline(line_x, center_y - half, center_y + half, 4.0, 0x00);
            } else {
                let top_gap = if clause_start_byte == span.start_byte {
                    4.0
                } else {
                    0.0
                };
                let bot_gap = if clause_end_byte >= span.end_byte {
                    4.0
                } else {
                    0.0
                };
                let thick = if span.is_focused { 7.0 } else { 3.0 };
                canvas.draw_vline(
                    line_x,
                    center_y - cell_step_y * 0.5 + top_gap,
                    center_y + cell_step_y * 0.5 - bot_gap,
                    thick,
                    0x00,
                );
            }
        }
        if let Some(mark) = slice.diff_mark {
            if mark
                .inline_ranges
                .iter()
                .any(|range| rel_start_byte >= range.start && rel_start_byte < range.end)
            {
                let line_x = center_x - font_size_px * 0.58;
                canvas.draw_vline(
                    line_x,
                    center_y - cell_step_y * 0.5 + 2.0,
                    center_y + cell_step_y * 0.5 - 2.0,
                    2.0,
                    0x00,
                );
            }
        }
    }
}
