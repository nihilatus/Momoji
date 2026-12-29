use super::{
    for_each_visible_para, ParagraphDrawCtx, ParagraphSlice, PreparedPaneFrame, VisibleParaEvent,
};
use crate::kernel::RectF;
use crate::render::{GrayCanvas, SwashFontEngine, VerticalGlyphSpec};
use crate::writer::{
    map_for_vertical, vertical_col_center_x_with_metrics, vertical_glyph_offset_for_profile,
    DiffKind, ParagraphPlaced, PreparedCursor, TypesetProfile, VERTICAL_RUBY_GAP_RATIO,
};
use unicode_segmentation::UnicodeSegmentation;

struct VerticalCellDraw<'a> {
    cluster: &'a str,
    center_x: f32,
    center_y: f32,
    style: crate::render::TextStyle,
    offset_y_scale: f32,
    profile: &'a TypesetProfile,
}

fn draw_vertical_cluster(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    draw: VerticalCellDraw<'_>,
) {
    if fonts.has_vertical_glyph_for_style(draw.style.family, draw.cluster, draw.style.ruby) {
        fonts.draw_vertical_glyph_centered(
            canvas,
            VerticalGlyphSpec {
                cluster: draw.cluster,
                center_x: draw.center_x,
                center_y: draw.center_y,
                style: draw.style,
                rotate90: false,
                use_vert: true,
            },
        );
        return;
    }
    let glyph = map_for_vertical(draw.cluster);
    if !glyph.text.is_empty() {
        let (offset_x, offset_y) =
            vertical_glyph_offset_for_profile(&glyph, draw.style.size_px, draw.profile);
        fonts.draw_vertical_glyph_centered(
            canvas,
            VerticalGlyphSpec {
                cluster: &glyph.text,
                center_x: draw.center_x + offset_x,
                center_y: draw.center_y + offset_y * draw.offset_y_scale,
                style: draw.style,
                rotate90: glyph.rotate90,
                use_vert: false,
            },
        );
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
    let start_col = *ctx.visible_units.start();
    let first_vis_col = para_start_unit.max(start_col);
    let last_vis_col = (para_start_unit + visual_units - 1).min(*ctx.visible_units.end());
    if first_vis_col > last_vis_col {
        return;
    }
    let vis_col = first_vis_col - start_col;
    let center_x = vertical_col_center_x_with_metrics(
        ctx.bounds.right,
        vis_col,
        font_size_px,
        &ctx.typography.profile.metrics,
    );
    // Left-side bar (Japanese 左傍線 style) keeps clear of right-side ruby glyphs.
    let bar_x = center_x - font_size_px * 0.62;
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

pub(super) fn render_vertical_body(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    frame: &PreparedPaneFrame<'_>,
) {
    let window = frame.window;
    let font_size_px = window.typography.font_size_px;
    let bounds = window.bounds;
    let cell_step_y = font_size_px * window.typography.profile.metrics.vertical_cell_step_ratio;
    let start_col = *window.visible_units.start();
    let end_col = *window.visible_units.end();

    let draw_ctx = ParagraphDrawCtx {
        bounds,
        typography: window.typography,
        selection: window.selection.clone(),
        visible_units: window.visible_units.clone(),
    };

    for_each_visible_para(frame, |event| match event {
        VisibleParaEvent::Slice(slice) => {
            draw_vertical_paragraph_cached(canvas, fonts, slice, &draw_ctx);
        }
        VisibleParaEvent::PatchSideBar {
            para_start_unit,
            visual_units,
            mark,
        } => {
            draw_vertical_side_bar(canvas, &draw_ctx, para_start_unit, visual_units, mark.kind);
        }
    });

    let PreparedCursor::Vertical {
        col: cursor_col,
        row: cursor_row,
    } = window.cursor
    else {
        unreachable!("vertical window must carry vertical cursor");
    };
    if cursor_col >= start_col && cursor_col <= end_col {
        let vis_col = cursor_col - start_col;
        let cx = vertical_col_center_x_with_metrics(
            bounds.right,
            vis_col,
            font_size_px,
            &window.typography.profile.metrics,
        );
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
    let cell_step_y = font_size_px * ctx.typography.profile.metrics.vertical_cell_step_ratio;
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
        let center_x = vertical_col_center_x_with_metrics(
            right,
            vis_col,
            font_size_px,
            &ctx.typography.profile.metrics,
        );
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
        draw_vertical_cluster(
            canvas,
            fonts,
            VerticalCellDraw {
                cluster,
                center_x,
                center_y,
                style: crate::render::TextStyle::new(family, font_size_px, weight_level, fg_gray),
                offset_y_scale: 1.0,
                profile: &ctx.typography.profile,
            },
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
            // Left-side IME clause guide avoids right-side ruby glyphs.
            let line_x = center_x - font_size_px * 0.58;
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

    if let Some(track) = slice.layout.annotations() {
        let ruby_font_size = font_size_px * track.font_scale;
        let ruby_style = crate::render::TextStyle::new(family, ruby_font_size, weight_level, 0x00)
            .with_ruby(true);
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
            let cluster_count = ruby_text.graphemes(true).count();
            if cluster_count == 0 {
                continue;
            }
            let vis_col = (slice.para_start_unit + unit) - start_col;
            let col_center_x = vertical_col_center_x_with_metrics(
                right,
                vis_col,
                font_size_px,
                &ctx.typography.profile.metrics,
            );
            let ruby_center_x =
                col_center_x + font_size_px * VERTICAL_RUBY_GAP_RATIO + ruby_font_size * 0.5;
            let start_y = top + ann.axis_start * cell_step_y;
            let end_y = top + ann.axis_end * cell_step_y;
            let step_y = (end_y - start_y) / cluster_count as f32;
            let offset_y_scale = if step_y < ruby_font_size {
                (step_y / ruby_font_size).max(0.0)
            } else {
                1.0
            };
            for (idx, cluster) in ruby_text.graphemes(true).enumerate() {
                draw_vertical_cluster(
                    canvas,
                    fonts,
                    VerticalCellDraw {
                        cluster,
                        center_x: ruby_center_x,
                        center_y: start_y + (idx as f32 + 0.5) * step_y,
                        style: ruby_style,
                        offset_y_scale,
                        profile: &ctx.typography.profile,
                    },
                );
            }
        }
    }
}
