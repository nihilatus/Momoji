use super::diff_marks::para_diff_mark;
use super::viewport::{
    pre_materialize_visible_window, resolve_cached_start_unit, virtual_para_start_unit,
    virtual_total_units, virtual_unit_to_para, AutoFollowTarget, VisibleWindowRequest,
};
use super::{CachedRenderCtx, ParagraphDrawCtx, ParagraphSlice};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{DiffKind, HorizontalClusterStop, ParagraphPlaced, DEFAULT_TYPESET_METRICS};

pub(super) fn horizontal_stop_at(
    stops: &[HorizontalClusterStop],
    rel_byte: usize,
) -> HorizontalClusterStop {
    match stops.binary_search_by_key(&(rel_byte as u32), |stop| stop.rel_byte) {
        Ok(idx) => stops[idx],
        Err(insertion) => stops[insertion.saturating_sub(1)],
    }
}

fn draw_horizontal_side_bar(
    canvas: &mut GrayCanvas,
    ctx: &ParagraphDrawCtx,
    para_start_unit: usize,
    visual_units: usize,
    kind: DiffKind,
) {
    let font_size_px = ctx.typography.font_size_px;
    let line_step_y = font_size_px * DEFAULT_TYPESET_METRICS.horizontal_line_step_ratio;
    let start_line = *ctx.visible_units.start();
    let first_vis_line = para_start_unit.max(start_line);
    let last_vis_line = (para_start_unit + visual_units - 1).min(*ctx.visible_units.end());
    if first_vis_line > last_vis_line {
        return;
    }
    let y0 = ctx.bounds.top + (first_vis_line - start_line) as f32 * line_step_y;
    let y1 =
        ctx.bounds.top + (last_vis_line - start_line + 1) as f32 * line_step_y - line_step_y * 0.25;
    let left = ctx.bounds.left;
    match kind {
        DiffKind::Inserted => {
            canvas.fill_rect(RectF::new(left - 14.0, y0, left - 10.0, y1), 0x00);
        }
        DiffKind::Modified => {
            canvas.fill_rect(RectF::new(left - 12.0, y0, left - 10.0, y1), 0x00);
        }
        DiffKind::Deleted => {
            canvas.fill_rect(RectF::new(left - 16.0, y0, left - 14.0, y1), 0x00);
            canvas.fill_rect(RectF::new(left - 10.0, y0, left - 8.0, y1), 0x00);
        }
        DiffKind::Equal => {}
    }
}

pub(super) fn render_horizontal_cached(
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
    let max_width = (bounds.right - bounds.left).max(font_size_px);
    let line_step_y = font_size_px * DEFAULT_TYPESET_METRICS.horizontal_line_step_ratio;
    let lines_per_page = ((bounds.bottom - bounds.top) / line_step_y)
        .floor()
        .max(1.0) as usize;
    viewport.last_horizontal_max_width = max_width;

    let safe_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
    let (cursor_para, cursor_para_start) = cache.byte_to_para(safe_cursor);
    let (cursor_sub_start_unit, cursor_local_line, cursor_x) =
        if let Some(patch) = overlay.and_then(|o| o.patch_for_para(cursor_para)) {
            let (sub, rel_in_sub) = patch.sub_for_rel(patch.cursor_rel_byte);
            let ParagraphPlaced::Horizontal { stops, .. } = &sub.layout.data else {
                unreachable!()
            };
            let stop = horizontal_stop_at(stops, rel_in_sub);
            (
                sub.sub_start_unit,
                sub.sub_start_unit + stop.local_line as usize,
                stop.x,
            )
        } else {
            let layout = cache.ensure_paragraph_layout_buf(
                buf,
                cursor_para,
                &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                    fonts.measure_text(s, fam, sz, wt)
                },
            );
            let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                unreachable!()
            };
            let stop = horizontal_stop_at(stops, safe_cursor - cursor_para_start);
            (0, stop.local_line as usize, stop.x)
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
            cursor_local_unit: cursor_local_line,
            units_per_page: lines_per_page,
        },
    );
    let para_base = virtual_para_start_unit(cache, overlay, cursor_para);
    let cursor_para_start_unit = para_base + cursor_sub_start_unit;
    let cursor_line = para_base + cursor_local_line;

    let total_lines = virtual_total_units(cache, overlay).max(cursor_line + 1);
    let cursor_start_line = cursor_line.saturating_sub(lines_per_page.saturating_sub(1));
    viewport.last_total_units = total_lines;
    viewport.last_units_per_page = lines_per_page;
    viewport.last_cursor_start_unit = cursor_start_line;
    let start_line = resolve_cached_start_unit(
        viewport,
        cache,
        overlay,
        total_lines,
        AutoFollowTarget {
            cursor_para_start_unit,
            cursor_unit: cursor_line,
            units_per_page: lines_per_page,
        },
    );
    viewport.last_displayed_start_unit = start_line;
    let end_line = start_line + lines_per_page - 1;

    let draw_ctx = ParagraphDrawCtx {
        bounds,
        typography: ctx.typography,
        selection: ctx.selection.clone(),
        visible_units: start_line..=end_line,
    };

    let first = virtual_unit_to_para(cache, overlay, start_line);
    let mut para_idx = first.para_idx;
    while para_idx < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
        if para_start_unit > end_line {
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
                draw_horizontal_side_bar(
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
                draw_horizontal_paragraph_cached(canvas, fonts, &slice, &draw_ctx);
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
            draw_horizontal_paragraph_cached(canvas, fonts, &slice, &draw_ctx);
        }
        para_idx += 1;
    }

    if cursor_line >= start_line && cursor_line <= end_line {
        let vis_line = cursor_line - start_line;
        let baseline_y = bounds.top + (vis_line as f32) * line_step_y + font_size_px;
        let cx = bounds.left + cursor_x;
        canvas.draw_vline(
            cx,
            baseline_y - font_size_px * 0.88,
            baseline_y + font_size_px * 0.18,
            4.0,
            0x00,
        );
    }
}

pub(super) fn draw_horizontal_paragraph_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    slice: &ParagraphSlice<'_>,
    ctx: &ParagraphDrawCtx,
) {
    let font_size_px = ctx.typography.font_size_px;
    let family = ctx.typography.family;
    let weight_level = ctx.typography.weight_level;
    let left = ctx.bounds.left;
    let top = ctx.bounds.top;
    let ParagraphPlaced::Horizontal {
        placed,
        unit_starts,
        ..
    } = &slice.layout.data
    else {
        unreachable!()
    };
    let visual_units = slice.layout.visual_units as usize;
    let start_line = *ctx.visible_units.start();
    let end_line = *ctx.visible_units.end();
    if slice.para_start_unit + visual_units <= start_line || slice.para_start_unit > end_line {
        return;
    }
    let first_local = start_line
        .saturating_sub(slice.para_start_unit)
        .min(visual_units - 1);
    let last_local = end_line
        .saturating_sub(slice.para_start_unit)
        .min(visual_units - 1);
    let item_start = unit_starts[first_local] as usize;
    let item_end = unit_starts[last_local + 1] as usize;
    let line_step_y = font_size_px * DEFAULT_TYPESET_METRICS.horizontal_line_step_ratio;
    let converting = slice.clause_spans.iter().any(|span| span.is_focused);
    let content = slice.content;

    if let Some(mark) = slice.diff_mark {
        draw_horizontal_side_bar(canvas, ctx, slice.para_start_unit, visual_units, mark.kind);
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
        let global_line = slice.para_start_unit + item.local_line as usize;
        let committed_start_byte = match slice.overlay {
            Some(patch) => patch.committed_byte(local_start_byte),
            None => slice.para_start_byte + rel_start_byte,
        };
        let vis_line = global_line - start_line;
        let baseline_y = top + (vis_line as f32) * line_step_y + font_size_px;
        let gx = left + item.x;
        let is_selected = ctx.selection.as_ref().is_some_and(|range| {
            committed_start_byte >= range.start && committed_start_byte < range.end
        });
        let fg_gray = if is_selected {
            canvas.fill_rect(
                RectF::new(
                    gx,
                    baseline_y - font_size_px * 0.92,
                    gx + item.w,
                    baseline_y + font_size_px * 0.22,
                ),
                0x00,
            );
            0xFF
        } else {
            0x00
        };
        fonts.draw_text(
            canvas,
            &content[rel_start_byte..rel_end_byte],
            gx,
            baseline_y,
            family,
            font_size_px,
            weight_level,
            fg_gray,
            None,
        );
        // Clause spans are patch-local (empty for committed slices), so
        // compare directly in patch-local coordinates.
        let clause_start_byte = local_start_byte;
        let clause_end_byte = slice.patch_local_base + rel_end_byte;
        if let Some(span) = slice
            .clause_spans
            .iter()
            .find(|span| clause_start_byte >= span.start_byte && clause_start_byte < span.end_byte)
        {
            let line_y = baseline_y + font_size_px * 0.16;
            if !converting {
                canvas.draw_hline(gx + 3.0, gx + item.w - 3.0, line_y, 4.0, 0x00);
            } else {
                let left_gap = if clause_start_byte == span.start_byte {
                    3.0
                } else {
                    0.0
                };
                let right_gap = if clause_end_byte >= span.end_byte {
                    3.0
                } else {
                    0.0
                };
                let thick = if span.is_focused { 7.0 } else { 3.0 };
                canvas.draw_hline(gx + left_gap, gx + item.w - right_gap, line_y, thick, 0x00);
            }
        }
        if let Some(mark) = slice.diff_mark {
            if mark
                .inline_ranges
                .iter()
                .any(|range| rel_start_byte >= range.start && rel_start_byte < range.end)
            {
                canvas.draw_hline(
                    gx + 1.0,
                    gx + item.w - 1.0,
                    baseline_y + font_size_px * 0.34,
                    2.0,
                    0x00,
                );
            }
        }
    }
}
