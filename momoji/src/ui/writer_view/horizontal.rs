use super::{
    for_each_visible_para, ParagraphDrawCtx, ParagraphSlice, PreparedPaneFrame, VisibleParaEvent,
};
use crate::kernel::RectF;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::writer::{
    horizontal_line_baseline_y_with_metrics, DiffKind, ParagraphPlaced, PreparedCursor,
    HORIZONTAL_RUBY_DESCENDER_RATIO, HORIZONTAL_RUBY_GAP_RATIO,
};
use unicode_segmentation::UnicodeSegmentation;

fn draw_horizontal_side_bar(
    canvas: &mut GrayCanvas,
    ctx: &ParagraphDrawCtx,
    para_start_unit: usize,
    visual_units: usize,
    kind: DiffKind,
) {
    let font_size_px = ctx.typography.font_size_px;
    let line_step_y = font_size_px * ctx.typography.profile.metrics.horizontal_line_step_ratio;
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

pub(super) fn render_horizontal_body(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    frame: &PreparedPaneFrame<'_>,
) {
    let window = frame.window;
    let font_size_px = window.typography.font_size_px;
    let bounds = window.bounds;
    let start_line = *window.visible_units.start();
    let end_line = *window.visible_units.end();

    let draw_ctx = ParagraphDrawCtx {
        bounds,
        typography: window.typography,
        selection: window.selection.clone(),
        visible_units: window.visible_units.clone(),
    };

    for_each_visible_para(frame, |event| match event {
        VisibleParaEvent::Slice(slice) => {
            draw_horizontal_paragraph_cached(canvas, fonts, slice, &draw_ctx);
        }
        VisibleParaEvent::PatchSideBar {
            para_start_unit,
            visual_units,
            mark,
        } => {
            draw_horizontal_side_bar(canvas, &draw_ctx, para_start_unit, visual_units, mark.kind);
        }
    });

    let PreparedCursor::Horizontal {
        line: cursor_line,
        x: cursor_x,
    } = window.cursor
    else {
        unreachable!("horizontal window must carry horizontal cursor");
    };
    if cursor_line >= start_line && cursor_line <= end_line {
        let vis_line = cursor_line - start_line;
        let baseline_y = horizontal_line_baseline_y_with_metrics(
            bounds.top,
            vis_line,
            font_size_px,
            &window.typography.profile.metrics,
        );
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
        let baseline_y = horizontal_line_baseline_y_with_metrics(
            top,
            vis_line,
            font_size_px,
            &ctx.typography.profile.metrics,
        );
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
            TextStyle::new(family, font_size_px, weight_level, fg_gray),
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

    if let Some(track) = slice.layout.annotations() {
        let ruby_font_size = font_size_px * track.font_scale;
        let ruby_style = TextStyle::new(family, ruby_font_size, weight_level, 0x00).with_ruby(true);
        let descender_pad = ruby_font_size * HORIZONTAL_RUBY_DESCENDER_RATIO;
        for ann in &track.rubies {
            let unit = ann.local_unit as usize;
            if unit < first_local || unit > last_local {
                continue;
            }
            if slice.overlay.is_some_and(|patch| {
                patch.is_hidden_local(slice.patch_local_base + ann.base_start_byte as usize)
            }) {
                continue;
            }
            let ruby_text = &content[ann.ruby_start_byte as usize..ann.ruby_end_byte as usize];
            if ruby_text.is_empty() {
                continue;
            }
            let vis_line = (slice.para_start_unit + unit) - start_line;
            let baseline_y = horizontal_line_baseline_y_with_metrics(
                top,
                vis_line,
                font_size_px,
                &ctx.typography.profile.metrics,
            );
            let ruby_baseline_y =
                baseline_y - font_size_px * HORIZONTAL_RUBY_GAP_RATIO - descender_pad;
            let span_left = left + ann.axis_start;
            let span_right = left + ann.axis_end;
            let span_w = (span_right - span_left).max(0.0);
            let total_w =
                fonts.measure_text_with_ruby(ruby_text, family, ruby_font_size, weight_level, true);
            let clip = Some(RectF::new(
                span_left,
                ctx.bounds.top,
                span_right,
                baseline_y,
            ));
            if total_w < span_w - 0.5 && total_w > 0.0 {
                // 1-2-1 equal distribution (均等割り付け) across base span.
                let clusters: Vec<&str> = ruby_text.graphemes(true).collect();
                if clusters.len() == 1 {
                    let draw_x = span_left + (span_w - total_w) * 0.5;
                    fonts.draw_text(canvas, ruby_text, draw_x, ruby_baseline_y, ruby_style, clip);
                } else {
                    let slack = span_w - total_w;
                    let end_gap = slack / (2.0 * clusters.len() as f32);
                    let mid_gap = slack / (clusters.len() as f32);
                    let mut pen_x = span_left + end_gap;
                    for cluster in clusters {
                        let adv = fonts.draw_text(
                            canvas,
                            cluster,
                            pen_x,
                            ruby_baseline_y,
                            ruby_style,
                            clip,
                        );
                        pen_x += adv + mid_gap;
                    }
                }
            } else if total_w <= span_w + 0.5 || total_w <= 0.0 {
                let draw_x = span_left + (span_w - total_w) * 0.5;
                fonts.draw_text(canvas, ruby_text, draw_x, ruby_baseline_y, ruby_style, clip);
            } else {
                // Compressed fallback when tight adjacent rubies exceed base width.
                let scale = span_w / total_w;
                let mut pen_x = span_left;
                for cluster in ruby_text.graphemes(true) {
                    let adv = fonts.measure_text_with_ruby(
                        cluster,
                        family,
                        ruby_font_size,
                        weight_level,
                        true,
                    );
                    fonts.draw_text(canvas, cluster, pen_x, ruby_baseline_y, ruby_style, clip);
                    pen_x += adv * scale;
                }
            }
        }
    }
}
