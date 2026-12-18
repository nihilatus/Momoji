use crate::config::{ScreenOrientation, WriterFontFamily};
use crate::ime::WritingDirection;
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::writer::{map_for_vertical, vertical_glyph_offset, DEFAULT_TYPESET_METRICS};
use unicode_segmentation::UnicodeSegmentation;

/// Renders the native Japanese sleep screen ("一行書けば、一行進む。") directly on Kobo
/// matching the user's current orientation, writing direction, font family, and weight.
pub fn render_sleep_screen_native(
    native_w: usize,
    native_h: usize,
    orientation: ScreenOrientation,
    direction: WritingDirection,
    family: WriterFontFamily,
    weight_level: i8,
    fonts: &mut SwashFontEngine,
) -> Vec<u8> {
    let lines = ["一行書けば、", "一行進む。"];
    let (lw, lh) = orientation.logical_size(native_w, native_h);
    let mut canvas = GrayCanvas::new(lw, lh);
    canvas.clear(0xFF);

    let max_graphemes = lines
        .iter()
        .map(|l| l.graphemes(true).count())
        .max()
        .unwrap_or(1) as f32;
    let line_count = lines.len() as f32;
    let target_px = 142.0f32;

    match direction {
        WritingDirection::VerticalRl => {
            let max_by_h = (lh as f32 * 0.90) / (max_graphemes * 1.04);
            let max_by_w = (lw as f32 * 0.84) / (1.0 + (line_count - 1.0) * 1.55);
            let fsize = target_px.min(max_by_h).min(max_by_w).max(48.0);
            let cell_y = fsize * 1.04;
            let col_x = fsize * 1.55;
            let total_w = (line_count - 1.0) * col_x;
            let right_center_x = lw as f32 * 0.5 + total_w * 0.5;
            let total_h = max_graphemes * cell_y;
            let start_y = (lh as f32 - total_h) * 0.5 + cell_y * 0.5;

            for (ci, line) in lines.iter().enumerate() {
                let cx = right_center_x - (ci as f32) * col_x;
                for (ri, cluster) in line.graphemes(true).enumerate() {
                    let cy = start_y + (ri as f32) * cell_y;
                    let g = map_for_vertical(cluster);
                    let (offset_x, offset_y) =
                        vertical_glyph_offset(&g, fsize, &DEFAULT_TYPESET_METRICS);
                    let (gx, gy) = (cx + offset_x, cy + offset_y);
                    if !g.text.is_empty() {
                        fonts.draw_vertical_glyph_centered(
                            &mut canvas,
                            &g.text,
                            gx,
                            gy,
                            family,
                            fsize,
                            weight_level,
                            g.rotate90,
                            0x00,
                        );
                    }
                }
            }
        }
        WritingDirection::Horizontal => {
            let max_by_w = (lw as f32 * 0.90) / (max_graphemes * 1.02);
            let max_by_h = (lh as f32 * 0.84) / (1.0 + (line_count - 1.0) * 1.48);
            let fsize = target_px.min(max_by_w).min(max_by_h).max(48.0);
            let line_step = fsize * 1.48;
            let total_h = (line_count - 1.0) * line_step + fsize;
            let start_y = (lh as f32 - total_h) * 0.5 + fsize * 0.85;

            for (li, line) in lines.iter().enumerate() {
                let tw = fonts.measure_text(line, family, fsize, weight_level);
                let x = (lw as f32 - tw) * 0.5;
                let y = start_y + (li as f32) * line_step;
                fonts.draw_text(
                    &mut canvas,
                    line,
                    x,
                    y,
                    family,
                    fsize,
                    weight_level,
                    0x00,
                    None,
                );
            }
        }
    }

    let mut native = vec![0xFFu8; native_w * native_h];
    canvas.project_to_native(orientation, native_w, native_h, &mut native);
    native
}
