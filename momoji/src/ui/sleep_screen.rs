use crate::kernel::{RectF, ScreenOrientation, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::writer::{GENKO_COLS, GENKO_LINES_PER_SHEET};

/// Derives the horizontal orientation used for the blank manuscript sleep screen
/// from the native framebuffer dimensions: native landscape panels stay unrotated
/// (`Portrait0`), while native portrait panels rotate 90° (`Landscape90`).
pub const fn sleep_orientation_for(native_w: usize, native_h: usize) -> ScreenOrientation {
    if native_w >= native_h {
        ScreenOrientation::Portrait0
    } else {
        ScreenOrientation::Landscape90
    }
}

const ROWS: usize = GENKO_COLS;
const COLS: usize = GENKO_LINES_PER_SHEET;
const HALF_COLS: usize = COLS / 2;
const UPPER_GYOBI_ROW_IDX: usize = 5; // 1-based row 6 (第6格)
const LOWER_GYOBI_ROW_IDX: usize = 14; // 1-based row 15 (第15格)

// Exact 0x11 multiples align with the 16-level GC16 waveform on Kobo Clara BW.
const PAPER_BG: u8 = 0xFF;
const FRAME_GRAY: u8 = 0x66;
const GRID_GRAY: u8 = 0x99;

const OUTER_STROKE: usize = 3;
const FRAME_GAP: usize = 4;
const INNER_STROKE: usize = 2;
const GRID_STROKE: usize = 2;
const DOUBLE_FRAME_OVERHEAD: usize = OUTER_STROKE + FRAME_GAP;

const IMPRINT_FONT_SIZE: f32 = 20.0;
const IMPRINT_MIN_BOTTOM_MARGIN: usize = 36;
const IMPRINT_LEFT: &str = "Momoji";
const IMPRINT_RIGHT: &str = "20×20";

/// Integer pixel rectangle `[left, right) × [top, bottom)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntRect {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl IntRect {
    pub const fn width(self) -> usize {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(self) -> usize {
        self.bottom.saturating_sub(self.top)
    }
}

/// Exact integer-aligned geometry for the 400-character blank manuscript paper sleep screen.
#[derive(Debug, Clone, PartialEq)]
pub struct GenkoSleepLayout {
    pub outer_frame: IntRect,
    pub inner_frame: IntRect,
    pub cell_inner: usize,
    pub col_w: usize,
    pub gutter_w: usize,
    pub spine_left: usize,
    pub spine_right: usize,
    pub left_cols_x: [usize; HALF_COLS],
    pub right_cols_x: [usize; HALF_COLS],
    pub row_tops: [usize; ROWS],
    pub upper_gyobi_top: usize,
    pub lower_gyobi_bottom: usize,
    pub gyobi_bar_h: usize,
    pub gyobi_gap_h: usize,
    pub gyobi_throat_h: usize,
    pub gyobi_notch_h: usize,
    pub imprint_baseline_y: f32,
}

fn horizontal_metrics(cell: usize) -> (usize, usize, usize, usize, usize) {
    let col_w = cell + 2 * GRID_STROKE;
    let gutter_w = (cell * 16 / 44).max(2);
    // Keep spine width even so the center line and dual gyobi mirror cleanly.
    let spine_w = ((cell * 64 / 44).max(8)) & !1;
    let half_w = HALF_COLS * col_w + (HALF_COLS - 1) * gutter_w;
    let inner_w = 2 * half_w + spine_w;
    (col_w, gutter_w, spine_w, half_w, inner_w)
}

/// Computes the exact integer-pixel layout of the blank 400-char manuscript paper
/// for a logical landscape canvas. Returns `None` if the canvas is too small to fit
/// the 20×20 grid and double frame cleanly.
pub fn compute_genko_sleep_layout(logical_w: usize, logical_h: usize) -> Option<GenkoSleepLayout> {
    let min_margin_x = (logical_w / 22).max(DOUBLE_FRAME_OVERHEAD + 12);
    let min_margin_top = (logical_h / 16).max(DOUBLE_FRAME_OVERHEAD + 12);
    let imprint_extra = 14usize.min(logical_h / 40);
    let min_margin_bottom = min_margin_top.checked_add(imprint_extra)?;

    let avail_h = logical_h.checked_sub(min_margin_top.checked_add(min_margin_bottom)?)?;
    let avail_w = logical_w.checked_sub(min_margin_x.checked_mul(2)?)?;

    let vertical_overhead = 2 * INNER_STROKE + (ROWS - 1) * GRID_STROKE;
    let mut cell_inner = avail_h.checked_sub(vertical_overhead)? / ROWS;
    while cell_inner >= 4 && horizontal_metrics(cell_inner).4 > avail_w {
        cell_inner -= 1;
    }
    let (col_w, gutter_w, spine_w, half_w, inner_w) = horizontal_metrics(cell_inner);
    if cell_inner < 4 || inner_w > avail_w {
        return None;
    }

    let inner_h = vertical_overhead + ROWS * cell_inner;
    let inner_left = (logical_w - inner_w) / 2;
    let inner_right = inner_left + inner_w;
    let extra_v = logical_h - inner_h;
    let inner_top = extra_v.saturating_sub(imprint_extra) / 2;
    let inner_bottom = inner_top + inner_h;

    if inner_left < DOUBLE_FRAME_OVERHEAD
        || inner_top < DOUBLE_FRAME_OVERHEAD
        || inner_right.checked_add(DOUBLE_FRAME_OVERHEAD)? > logical_w
        || inner_bottom.checked_add(DOUBLE_FRAME_OVERHEAD)? > logical_h
    {
        return None;
    }

    let outer_frame = IntRect {
        left: inner_left - DOUBLE_FRAME_OVERHEAD,
        top: inner_top - DOUBLE_FRAME_OVERHEAD,
        right: inner_right + DOUBLE_FRAME_OVERHEAD,
        bottom: inner_bottom + DOUBLE_FRAME_OVERHEAD,
    };
    let inner_frame = IntRect {
        left: inner_left,
        top: inner_top,
        right: inner_right,
        bottom: inner_bottom,
    };

    let spine_left = inner_left + half_w;
    let spine_right = spine_left + spine_w;

    let mut left_cols_x = [0usize; HALF_COLS];
    let mut right_cols_x = [0usize; HALF_COLS];
    for i in 0..HALF_COLS {
        left_cols_x[i] = inner_left + i * (col_w + gutter_w);
        right_cols_x[i] = spine_right + i * (col_w + gutter_w);
    }

    let mut row_tops = [0usize; ROWS];
    for (r, top) in row_tops.iter_mut().enumerate() {
        *top = inner_top + INNER_STROKE + r * (cell_inner + GRID_STROKE);
    }

    let gyobi_bar_h = 2usize;
    let gyobi_gap_h = (spine_w / 16).max(2);
    let gyobi_throat_h = (spine_w * 10 / 64).max(3);
    let gyobi_notch_h = (spine_w / 4).max(4);
    let gyobi_total_h = gyobi_bar_h + gyobi_gap_h + gyobi_throat_h + gyobi_notch_h;
    let cell_pad = cell_inner.saturating_sub(gyobi_total_h) / 2;

    let upper_gyobi_top = row_tops[UPPER_GYOBI_ROW_IDX].checked_add(cell_pad)?;
    let upper_gyobi_bottom = upper_gyobi_top.checked_add(gyobi_total_h)?;
    let lower_gyobi_bottom = row_tops[LOWER_GYOBI_ROW_IDX]
        .checked_add(cell_inner)?
        .checked_sub(cell_pad)?;
    let lower_gyobi_top = lower_gyobi_bottom.checked_sub(gyobi_total_h)?;
    if upper_gyobi_bottom >= lower_gyobi_top
        || upper_gyobi_top < inner_top + INNER_STROKE
        || lower_gyobi_bottom > inner_bottom - INNER_STROKE
    {
        return None;
    }

    let imprint_baseline_y =
        outer_frame.bottom as f32 + (logical_h - outer_frame.bottom) as f32 * 0.48;

    Some(GenkoSleepLayout {
        outer_frame,
        inner_frame,
        cell_inner,
        col_w,
        gutter_w,
        spine_left,
        spine_right,
        left_cols_x,
        right_cols_x,
        row_tops,
        upper_gyobi_top,
        lower_gyobi_bottom,
        gyobi_bar_h,
        gyobi_gap_h,
        gyobi_throat_h,
        gyobi_notch_h,
        imprint_baseline_y,
    })
}

fn fill_int_rect(canvas: &mut GrayCanvas, x0: usize, y0: usize, x1: usize, y1: usize, gray: u8) {
    if x0 < x1 && y0 < y1 {
        canvas.fill_rect(RectF::new(x0 as f32, y0 as f32, x1 as f32, y1 as f32), gray);
    }
}

fn stroke_int_rect(canvas: &mut GrayCanvas, rect: IntRect, thickness: usize, gray: u8) {
    let t = thickness.min(rect.width() / 2).min(rect.height() / 2);
    if t == 0 {
        return;
    }
    fill_int_rect(canvas, rect.left, rect.top, rect.right, rect.top + t, gray);
    fill_int_rect(
        canvas,
        rect.left,
        rect.bottom - t,
        rect.right,
        rect.bottom,
        gray,
    );
    fill_int_rect(
        canvas,
        rect.left,
        rect.top,
        rect.left + t,
        rect.bottom,
        gray,
    );
    fill_int_rect(
        canvas,
        rect.right - t,
        rect.top,
        rect.right,
        rect.bottom,
        gray,
    );
}

fn draw_gyobi(canvas: &mut GrayCanvas, layout: &GenkoSleepLayout, pointing_down: bool) {
    let x0 = layout.spine_left;
    let x1 = layout.spine_right;
    let half_w = (x1 - x0) as f32 * 0.5;
    let cx = x0 as f32 + half_w;

    let (bar_top, throat_top, notch_start) = if pointing_down {
        let bar_top = layout.upper_gyobi_top;
        let throat_top = bar_top + layout.gyobi_bar_h + layout.gyobi_gap_h;
        let notch_start = throat_top + layout.gyobi_throat_h;
        (bar_top, throat_top, notch_start)
    } else {
        let bar_top = layout.lower_gyobi_bottom - layout.gyobi_bar_h;
        let throat_bottom = bar_top - layout.gyobi_gap_h;
        let throat_top = throat_bottom - layout.gyobi_throat_h;
        let notch_start = throat_top - layout.gyobi_notch_h;
        (bar_top, throat_top, notch_start)
    };

    fill_int_rect(
        canvas,
        x0,
        bar_top,
        x1,
        bar_top + layout.gyobi_bar_h,
        FRAME_GRAY,
    );
    fill_int_rect(
        canvas,
        x0,
        throat_top,
        x1,
        throat_top + layout.gyobi_throat_h,
        FRAME_GRAY,
    );

    let notch_h = layout.gyobi_notch_h;
    for rel_y in 0..notch_h {
        let py = if pointing_down {
            notch_start + rel_y
        } else {
            notch_start + notch_h - 1 - rel_y
        };
        let t = ((rel_y as f32 + 0.5) / notch_h as f32).clamp(0.0, 1.0);
        let half_cut = t * half_w;
        let left_cut = cx - half_cut;
        let right_cut = cx + half_cut;
        for px in x0..x1 {
            let coverage = if (px as f32 + 0.5) < cx {
                (left_cut - px as f32).clamp(0.0, 1.0)
            } else {
                ((px as f32 + 1.0) - right_cut).clamp(0.0, 1.0)
            };
            if coverage > 0.0 {
                let alpha = (coverage * 255.0).round() as u8;
                if alpha > 0 {
                    canvas.blend_pixel(px as i32, py as i32, FRAME_GRAY, alpha);
                }
            }
        }
    }
}

/// Renders the blank 400-character Japanese manuscript paper onto `canvas`
/// using integer-aligned geometry and soft GC16-aligned grayscale tones.
pub fn render_genko_sleep_canvas(canvas: &mut GrayCanvas, fonts: &mut SwashFontEngine) {
    canvas.clear(PAPER_BG);
    let Some(layout) = compute_genko_sleep_layout(canvas.width, canvas.height) else {
        return;
    };

    let inner = layout.inner_frame;
    for &col_x in layout.left_cols_x.iter().chain(layout.right_cols_x.iter()) {
        fill_int_rect(
            canvas,
            col_x,
            inner.top,
            col_x + GRID_STROKE,
            inner.bottom,
            GRID_GRAY,
        );
        fill_int_rect(
            canvas,
            col_x + layout.col_w - GRID_STROKE,
            inner.top,
            col_x + layout.col_w,
            inner.bottom,
            GRID_GRAY,
        );
        let col_inner_left = col_x + GRID_STROKE;
        let col_inner_right = col_x + layout.col_w - GRID_STROKE;
        for &row_top in &layout.row_tops[..ROWS - 1] {
            let div_y = row_top + layout.cell_inner;
            fill_int_rect(
                canvas,
                col_inner_left,
                div_y,
                col_inner_right,
                div_y + GRID_STROKE,
                GRID_GRAY,
            );
        }
    }

    // Structural frame, spine walls, and dual gyobi paint over grid
    // endpoints so every corner and junction stays uniformly crisp in FRAME_GRAY.
    stroke_int_rect(canvas, layout.outer_frame, OUTER_STROKE, FRAME_GRAY);
    stroke_int_rect(canvas, inner, INNER_STROKE, FRAME_GRAY);

    fill_int_rect(
        canvas,
        layout.spine_left - INNER_STROKE,
        inner.top,
        layout.spine_left,
        inner.bottom,
        FRAME_GRAY,
    );
    fill_int_rect(
        canvas,
        layout.spine_right,
        inner.top,
        layout.spine_right + INNER_STROKE,
        inner.bottom,
        FRAME_GRAY,
    );

    draw_gyobi(canvas, &layout, true);
    draw_gyobi(canvas, &layout, false);

    if canvas.height - layout.outer_frame.bottom >= IMPRINT_MIN_BOTTOM_MARGIN {
        fonts.draw_text(
            canvas,
            IMPRINT_LEFT,
            layout.outer_frame.left as f32,
            layout.imprint_baseline_y,
            crate::render::TextStyle::new(
                WriterFontFamily::Mincho,
                IMPRINT_FONT_SIZE,
                0,
                FRAME_GRAY,
            ),
            None,
        );
        let right_w = fonts.measure_text(
            IMPRINT_RIGHT,
            WriterFontFamily::Mincho,
            IMPRINT_FONT_SIZE,
            0,
        );
        fonts.draw_text(
            canvas,
            IMPRINT_RIGHT,
            layout.outer_frame.right as f32 - right_w,
            layout.imprint_baseline_y,
            crate::render::TextStyle::new(
                WriterFontFamily::Mincho,
                IMPRINT_FONT_SIZE,
                0,
                FRAME_GRAY,
            ),
            None,
        );
    }
}

/// Renders the fixed landscape 400-character blank manuscript sleep screen
/// projected into the native framebuffer orientation.
pub fn render_sleep_screen_native(
    native_w: usize,
    native_h: usize,
    fonts: &mut SwashFontEngine,
) -> Vec<u8> {
    let orientation = sleep_orientation_for(native_w, native_h);
    let (lw, lh) = orientation.logical_size(native_w, native_h);
    let mut canvas = GrayCanvas::new(lw, lh);
    render_genko_sleep_canvas(&mut canvas, fonts);
    let mut native = vec![PAPER_BG; native_w * native_h];
    canvas.project_to_native(orientation, native_w, native_h, &mut native);
    native
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn genko_layout_for_kobo_clara_bw_is_exact_and_symmetric() {
        let layout = compute_genko_sleep_layout(1448, 1072).expect("1448x1072 layout");
        assert_eq!(layout.cell_inner, 44);
        assert_eq!(layout.col_w, 48);
        assert_eq!(layout.gutter_w, 16);
        assert_eq!(layout.spine_left, 692);
        assert_eq!(layout.spine_right, 756);
        assert_eq!(
            layout.outer_frame,
            IntRect {
                left: 61,
                top: 61,
                right: 1387,
                bottom: 997,
            }
        );
        assert_eq!(
            layout.inner_frame,
            IntRect {
                left: 68,
                top: 68,
                right: 1380,
                bottom: 990,
            }
        );
        assert_eq!(layout.upper_gyobi_top, 306);
        assert_eq!(layout.lower_gyobi_bottom, 752);
        assert_eq!(layout.upper_gyobi_top + layout.lower_gyobi_bottom, 2 * 529);
        let gyobi_h =
            layout.gyobi_bar_h + layout.gyobi_gap_h + layout.gyobi_throat_h + layout.gyobi_notch_h;
        assert!(layout.upper_gyobi_top >= layout.row_tops[UPPER_GYOBI_ROW_IDX]);
        assert!(
            layout.upper_gyobi_top + gyobi_h
                <= layout.row_tops[UPPER_GYOBI_ROW_IDX] + layout.cell_inner
        );
        assert!(layout.lower_gyobi_bottom - gyobi_h >= layout.row_tops[LOWER_GYOBI_ROW_IDX]);
        assert!(
            layout.lower_gyobi_bottom <= layout.row_tops[LOWER_GYOBI_ROW_IDX] + layout.cell_inner
        );
        assert_eq!(layout.imprint_baseline_y, 1033.0);

        for &col_x in layout.left_cols_x.iter().chain(layout.right_cols_x.iter()) {
            assert!(col_x >= layout.inner_frame.left);
            assert!(col_x + layout.col_w <= layout.inner_frame.right);
        }
        assert_eq!(layout.left_cols_x[0], layout.inner_frame.left);
        assert_eq!(
            layout.left_cols_x[HALF_COLS - 1] + layout.col_w,
            layout.spine_left
        );
        assert_eq!(layout.right_cols_x[0], layout.spine_right);
        assert_eq!(
            layout.right_cols_x[HALF_COLS - 1] + layout.col_w,
            layout.inner_frame.right
        );

        for &row_top in &layout.row_tops {
            assert!(row_top >= layout.inner_frame.top + INNER_STROKE);
            assert!(row_top + layout.cell_inner <= layout.inner_frame.bottom - INNER_STROKE);
        }
    }

    #[test]
    fn genko_layout_handles_tiny_and_zero_canvases_without_panic() {
        for (w, h) in [(0, 0), (10, 10), (200, 150)] {
            assert!(compute_genko_sleep_layout(w, h).is_none());
            let mut fonts = SwashFontEngine::empty();
            let native = render_sleep_screen_native(w, h, &mut fonts);
            assert_eq!(native.len(), w * h);
            assert!(native.iter().all(|&p| p == PAPER_BG));
        }
    }

    #[test]
    fn sleep_orientation_for_keeps_native_landscape_unrotated() {
        assert_eq!(
            sleep_orientation_for(1448, 1072),
            ScreenOrientation::Portrait0
        );
        assert_eq!(
            sleep_orientation_for(1072, 1448),
            ScreenOrientation::Landscape90
        );
        assert_eq!(
            sleep_orientation_for(1000, 1000),
            ScreenOrientation::Portrait0
        );

        let mut fonts = SwashFontEngine::empty();
        let mut unrotated = GrayCanvas::new(1448, 1072);
        render_genko_sleep_canvas(&mut unrotated, &mut fonts);
        let native_landscape = render_sleep_screen_native(1448, 1072, &mut fonts);
        assert_eq!(native_landscape, unrotated.pixels);
    }

    #[test]
    fn genko_canvas_draws_clean_gutters_and_symmetric_gyobi() {
        let mut canvas = GrayCanvas::new(1448, 1072);
        let mut fonts = SwashFontEngine::empty();
        render_genko_sleep_canvas(&mut canvas, &mut fonts);
        let layout = compute_genko_sleep_layout(1448, 1072).expect("1448x1072 layout");

        assert!(canvas.pixels.contains(&PAPER_BG));
        assert!(canvas.pixels.contains(&FRAME_GRAY));
        assert!(canvas.pixels.contains(&GRID_GRAY));

        // Every inter-column gutter stays pure white across all 20 rows.
        let y_start = layout.inner_frame.top + INNER_STROKE;
        let y_end = layout.inner_frame.bottom - INNER_STROKE;
        for cols in [&layout.left_cols_x, &layout.right_cols_x] {
            for pair in cols.windows(2) {
                let gx0 = pair[0] + layout.col_w;
                let gx1 = pair[1];
                assert_eq!(gx1 - gx0, layout.gutter_w);
                for y in y_start..y_end {
                    let row = y * canvas.width;
                    assert!(
                        canvas.pixels[row + gx0..row + gx1]
                            .iter()
                            .all(|&p| p == PAPER_BG),
                        "unexpected ink in gutter x={gx0}..{gx1}, y={y}"
                    );
                }
            }
        }

        // Spine interior above, between (including the exact vertical center),
        // and below the gyobi stays pure white with zero lines entering.
        let gyobi_h =
            layout.gyobi_bar_h + layout.gyobi_gap_h + layout.gyobi_throat_h + layout.gyobi_notch_h;
        let upper_gyobi_bottom = layout.upper_gyobi_top + gyobi_h;
        let lower_gyobi_top = layout.lower_gyobi_bottom - gyobi_h;
        for y in (y_start..layout.upper_gyobi_top)
            .chain(upper_gyobi_bottom..lower_gyobi_top)
            .chain(layout.lower_gyobi_bottom..y_end)
        {
            let row = y * canvas.width;
            assert!(
                canvas.pixels[row + layout.spine_left..row + layout.spine_right]
                    .iter()
                    .all(|&p| p == PAPER_BG),
                "unexpected ink in blank spine region at y={y}"
            );
        }

        // Exact vertical mirror (around sheet midpoint 529) between upper and
        // lower gyobi emblems and horizontal mirror across the spine center.
        for dy in 0..gyobi_h {
            let upper_y = layout.upper_gyobi_top + dy;
            let lower_y = layout.lower_gyobi_bottom - 1 - dy;
            assert_eq!(upper_y + lower_y, 2 * 529 - 1);
            for dx in 0..(layout.spine_right - layout.spine_left) {
                let x = layout.spine_left + dx;
                let mirror_x = layout.spine_right - 1 - dx;
                let upper_px = canvas.pixels[upper_y * canvas.width + x];
                let lower_px = canvas.pixels[lower_y * canvas.width + x];
                let upper_mx = canvas.pixels[upper_y * canvas.width + mirror_x];
                assert_eq!(
                    upper_px, lower_px,
                    "vertical gyobi mismatch at x={x}, upper_y={upper_y}, lower_y={lower_y}"
                );
                assert_eq!(
                    upper_px, upper_mx,
                    "horizontal gyobi mismatch at y={upper_y}, x={x}, mirror_x={mirror_x}"
                );
            }
        }
    }

    #[test]
    fn sleep_imprint_glyphs_exist_in_mincho_font() {
        let require_real_assets = crate::sys_util::real_assets_required_for_tests();
        let mincho_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/momoji-assets")
            .join("fonts")
            .join("NotoSerifJP-VF.ttf");
        if !mincho_path.is_file() {
            if require_real_assets {
                panic!(
                    "required real asset is missing: {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                    mincho_path.display()
                );
            }
            return;
        }
        let bytes = fs::read(&mincho_path).expect("read NotoSerifJP-VF.ttf");
        let font_ref = swash::FontRef::from_index(&bytes, 0).expect("valid NotoSerifJP-VF.ttf");
        let charmap = font_ref.charmap();
        for ch in IMPRINT_LEFT.chars().chain(IMPRINT_RIGHT.chars()) {
            assert_ne!(
                charmap.map(ch),
                0,
                "sleep imprint glyph {:?} (U+{:04X}) must exist in {}",
                ch,
                ch as u32,
                "NotoSerifJP-VF.ttf"
            );
        }
    }
}
