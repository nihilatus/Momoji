use crate::config::ScreenOrientation;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn center_x(self) -> f32 {
        (self.left + self.right) * 0.5
    }

    pub fn center_y(self) -> f32 {
        (self.top + self.bottom) * 0.5
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// 8-bit grayscale logical framebuffer (`0x00` = pure black, `0xFF` = pure white).
pub struct GrayCanvas {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    // Active clip rect as `(x0, y0, x1, y1)` with exclusive ends,
    // already intersected with the canvas bounds; `None` is unclipped.
    clip: Option<(usize, usize, usize, usize)>,
}

impl GrayCanvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![0xFFu8; width * height],
            clip: None,
        }
    }

    pub fn resize_and_clear(&mut self, width: usize, height: usize, gray: u8) {
        self.width = width;
        self.height = height;
        self.pixels.resize(width * height, gray);
        self.pixels.fill(gray);
        self.clip = None;
    }

    fn clip_bounds(&self) -> (usize, usize, usize, usize) {
        self.clip.unwrap_or((0, 0, self.width, self.height))
    }

    /// Runs `f` with drawing clipped to `rect` intersected with any
    /// enclosing clip and the canvas bounds, always restoring the
    /// previous clip afterwards (nesting intersects).
    pub fn with_clip<R>(&mut self, rect: RectF, f: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.clip;
        let (ox0, oy0, ox1, oy1) = old.unwrap_or((0, 0, self.width, self.height));
        let x0 = (rect.left.round() as i32).clamp(0, self.width as i32) as usize;
        let y0 = (rect.top.round() as i32).clamp(0, self.height as i32) as usize;
        let x1 = (rect.right.round() as i32).clamp(0, self.width as i32) as usize;
        let y1 = (rect.bottom.round() as i32).clamp(0, self.height as i32) as usize;
        self.clip = Some((x0.max(ox0), y0.max(oy0), x1.min(ox1), y1.min(oy1)));
        let result = f(self);
        self.clip = old;
        result
    }

    pub fn clear(&mut self, gray: u8) {
        self.pixels.fill(gray);
    }

    #[inline]
    #[cfg(test)]
    pub fn set_pixel(&mut self, x: i32, y: i32, gray: u8) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            self.pixels[(y as usize) * self.width + (x as usize)] = gray;
        }
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, fg_gray: u8, alpha: u8) {
        if alpha == 0 || x < 0 || y < 0 {
            return;
        }
        let ux = x as usize;
        let uy = y as usize;
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        if ux < cx0 || uy < cy0 || ux >= cx1 || uy >= cy1 {
            return;
        }
        let idx = uy * self.width + ux;
        if alpha == 255 {
            self.pixels[idx] = fg_gray;
        } else {
            let bg = self.pixels[idx] as u32;
            let a = alpha as u32;
            let fg = fg_gray as u32;
            self.pixels[idx] = ((fg * a + bg * (255 - a) + 127) / 255) as u8;
        }
    }

    pub fn fill_rect(&mut self, rect: RectF, gray: u8) {
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let x0 = ((rect.left.round() as i32).clamp(0, self.width as i32) as usize).max(cx0);
        let y0 = ((rect.top.round() as i32).clamp(0, self.height as i32) as usize).max(cy0);
        let x1 = ((rect.right.round() as i32).clamp(0, self.width as i32) as usize).min(cx1);
        let y1 = ((rect.bottom.round() as i32).clamp(0, self.height as i32) as usize).min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            let row = y * self.width;
            self.pixels[row + x0..row + x1].fill(gray);
        }
    }

    pub fn stroke_rect(&mut self, rect: RectF, thickness: f32, gray: u8) {
        let t = thickness.max(1.0);
        self.fill_rect(
            RectF::new(rect.left, rect.top, rect.right, rect.top + t),
            gray,
        );
        self.fill_rect(
            RectF::new(rect.left, rect.bottom - t, rect.right, rect.bottom),
            gray,
        );
        self.fill_rect(
            RectF::new(rect.left, rect.top, rect.left + t, rect.bottom),
            gray,
        );
        self.fill_rect(
            RectF::new(rect.right - t, rect.top, rect.right, rect.bottom),
            gray,
        );
    }

    pub fn draw_hline(&mut self, x0: f32, x1: f32, y: f32, thickness: f32, gray: u8) {
        let half = thickness.max(1.0) * 0.5;
        self.fill_rect(RectF::new(x0.min(x1), y - half, x0.max(x1), y + half), gray);
    }

    pub fn draw_vline(&mut self, x: f32, y0: f32, y1: f32, thickness: f32, gray: u8) {
        let half = thickness.max(1.0) * 0.5;
        self.fill_rect(RectF::new(x - half, y0.min(y1), x + half, y0.max(y1)), gray);
    }

    /// Draws an anti-aliased line segment from `(x0, y0)` to `(x1, y1)` using pixel-center
    /// distance coverage and `blend_pixel`, suitable for crisp 300 PPI E-Ink icons.
    pub fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, gray: u8) {
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return;
        }
        let half = thickness.max(1.0) * 0.5;
        let pad = half + 1.0;
        let min_x = (x0.min(x1) - pad).floor().max(0.0) as usize;
        let min_y = (y0.min(y1) - pad).floor().max(0.0) as usize;
        let max_x = ((x0.max(x1) + pad).ceil() as usize).min(self.width);
        let max_y = ((y0.max(y1) + pad).ceil() as usize).min(self.height);
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;

        for py in min_y..max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..max_x {
                let fx = px as f32 + 0.5;
                let t = if len_sq <= 1e-6 {
                    0.0
                } else {
                    (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0)
                };
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let dist = (fx - cx).hypot(fy - cy);
                let coverage = (half + 0.5 - dist).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let alpha = (coverage * 255.0).round() as u8;
                    if alpha > 0 {
                        self.blend_pixel(px as i32, py as i32, gray, alpha);
                    }
                }
            }
        }
    }

    /// Draws a symmetrical geometric "×" icon centered at `(center_x, center_y)`.
    pub fn draw_cross(
        &mut self,
        center_x: f32,
        center_y: f32,
        size: f32,
        thickness: f32,
        gray: u8,
    ) {
        let half = size.max(2.0) * 0.5;
        self.draw_line(
            center_x - half,
            center_y - half,
            center_x + half,
            center_y + half,
            thickness,
            gray,
        );
        self.draw_line(
            center_x + half,
            center_y - half,
            center_x - half,
            center_y + half,
            thickness,
            gray,
        );
    }

    /// Blits an 8-bit alpha glyph bitmap onto the canvas at `(dst_x, dst_y)` with optional clipping.
    // Bitmap size, destination, foreground gray, and clip rect are
    // independent blit parameters; bundling them would obscure call sites.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_alpha_bitmap(
        &mut self,
        bitmap: &[u8],
        bw: usize,
        bh: usize,
        dst_x: i32,
        dst_y: i32,
        fg_gray: u8,
        clip: Option<RectF>,
    ) {
        if bw == 0 || bh == 0 || bitmap.len() < bw * bh {
            return;
        }
        let (base_x0, base_y0, base_x1, base_y1) = match clip {
            Some(c) => (
                (c.left.floor() as i32).max(0),
                (c.top.floor() as i32).max(0),
                (c.right.ceil() as i32).min(self.width as i32),
                (c.bottom.ceil() as i32).min(self.height as i32),
            ),
            None => (0, 0, self.width as i32, self.height as i32),
        };
        let (state_x0, state_y0, state_x1, state_y1) = self.clip_bounds();
        let cx0 = base_x0.max(state_x0 as i32);
        let cy0 = base_y0.max(state_y0 as i32);
        let cx1 = base_x1.min(state_x1 as i32);
        let cy1 = base_y1.min(state_y1 as i32);
        for sy in 0..bh {
            let py = dst_y + sy as i32;
            if py < cy0 || py >= cy1 {
                continue;
            }
            let src_row = sy * bw;
            for sx in 0..bw {
                let px = dst_x + sx as i32;
                if px < cx0 || px >= cx1 {
                    continue;
                }
                let alpha = bitmap[src_row + sx];
                if alpha != 0 {
                    self.blend_pixel(px, py, fg_gray, alpha);
                }
            }
        }
    }

    /// Projects this logical canvas into a native Kobo framebuffer (`native_w × native_h`)
    /// matching the exact 4-way orientation transform used for touch inverse-projection.
    pub fn project_to_native(
        &self,
        orientation: ScreenOrientation,
        native_w: usize,
        native_h: usize,
        out_native: &mut [u8],
    ) {
        debug_assert_eq!(out_native.len(), native_w * native_h);
        const TILE: usize = 32;
        match orientation {
            ScreenOrientation::Portrait0 => {
                if self.width == native_w && self.height == native_h {
                    out_native.copy_from_slice(&self.pixels);
                }
            }
            ScreenOrientation::Landscape90 => {
                if self.width != native_h || self.height != native_w {
                    return;
                }
                // nx = native_w - 1 - ly, ny = lx
                for ly_start in (0..self.height).step_by(TILE) {
                    let ly_end = (ly_start + TILE).min(self.height);
                    for lx_start in (0..self.width).step_by(TILE) {
                        let lx_end = (lx_start + TILE).min(self.width);
                        for ly in ly_start..ly_end {
                            let nx = native_w - 1 - ly;
                            let src_row = ly * self.width;
                            for lx in lx_start..lx_end {
                                out_native[lx * native_w + nx] = self.pixels[src_row + lx];
                            }
                        }
                    }
                }
            }
            ScreenOrientation::Portrait180 => {
                if self.width != native_w || self.height != native_h {
                    return;
                }
                // nx = native_w - 1 - lx, ny = native_h - 1 - ly
                for ly in 0..self.height {
                    let ny = native_h - 1 - ly;
                    let src_row = ly * self.width;
                    let dst_row = ny * native_w;
                    for lx in 0..self.width {
                        out_native[dst_row + (native_w - 1 - lx)] = self.pixels[src_row + lx];
                    }
                }
            }
            ScreenOrientation::Landscape270 => {
                if self.width != native_h || self.height != native_w {
                    return;
                }
                // nx = ly, ny = native_h - 1 - lx
                for ly_start in (0..self.height).step_by(TILE) {
                    let ly_end = (ly_start + TILE).min(self.height);
                    for lx_start in (0..self.width).step_by(TILE) {
                        let lx_end = (lx_start + TILE).min(self.width);
                        for ly in ly_start..ly_end {
                            let nx = ly;
                            let src_row = ly * self.width;
                            for lx in lx_start..lx_end {
                                let ny = native_h - 1 - lx;
                                out_native[ny * native_w + nx] = self.pixels[src_row + lx];
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Inverse-projects a native Kobo touch coordinate `(nx, ny)` into logical canvas coordinates `(lx, ly)`.
pub fn native_touch_to_logical(
    orientation: ScreenOrientation,
    native_w: u16,
    native_h: u16,
    nx: u16,
    ny: u16,
) -> (f32, f32) {
    let (lx, ly) = match orientation {
        ScreenOrientation::Portrait0 => (nx, ny),
        ScreenOrientation::Landscape90 => (ny, native_w.saturating_sub(1).saturating_sub(nx)),
        ScreenOrientation::Portrait180 => (
            native_w.saturating_sub(1).saturating_sub(nx),
            native_h.saturating_sub(1).saturating_sub(ny),
        ),
        ScreenOrientation::Landscape270 => (native_h.saturating_sub(1).saturating_sub(ny), nx),
    };
    (lx as f32, ly as f32)
}

/// Projects a logical canvas coordinate `(lx, ly)` into native Kobo touch coordinates `(nx, ny)`,
/// clamping to valid logical canvas bounds first to stay strictly inverse to `native_touch_to_logical`.
pub fn logical_to_native_touch(
    orientation: ScreenOrientation,
    native_w: u16,
    native_h: u16,
    lx: f32,
    ly: f32,
) -> (u16, u16) {
    let (lw, lh) = orientation.logical_size(native_w as usize, native_h as usize);
    let max_lx = lw.saturating_sub(1) as f32;
    let max_ly = lh.saturating_sub(1) as f32;
    let clx = if lx.is_nan() {
        0
    } else {
        lx.clamp(0.0, max_lx).round() as u16
    };
    let cly = if ly.is_nan() {
        0
    } else {
        ly.clamp(0.0, max_ly).round() as u16
    };
    match orientation {
        ScreenOrientation::Portrait0 => (clx, cly),
        ScreenOrientation::Landscape90 => (native_w.saturating_sub(1).saturating_sub(cly), clx),
        ScreenOrientation::Portrait180 => (
            native_w.saturating_sub(1).saturating_sub(clx),
            native_h.saturating_sub(1).saturating_sub(cly),
        ),
        ScreenOrientation::Landscape270 => (cly, native_h.saturating_sub(1).saturating_sub(clx)),
    }
}

#[cfg(test)]
mod tests {
    use super::GrayCanvas;
    use crate::config::ScreenOrientation;

    fn reference_project(
        canvas: &GrayCanvas,
        orientation: ScreenOrientation,
        native_w: usize,
        native_h: usize,
        out_native: &mut [u8],
    ) {
        match orientation {
            ScreenOrientation::Portrait0 => {
                if canvas.width == native_w && canvas.height == native_h {
                    out_native.copy_from_slice(&canvas.pixels);
                }
            }
            ScreenOrientation::Landscape90 => {
                if canvas.width != native_h || canvas.height != native_w {
                    return;
                }
                for ly in 0..canvas.height {
                    let nx = native_w - 1 - ly;
                    let src_row = ly * canvas.width;
                    for lx in 0..canvas.width {
                        out_native[lx * native_w + nx] = canvas.pixels[src_row + lx];
                    }
                }
            }
            ScreenOrientation::Portrait180 => {
                if canvas.width != native_w || canvas.height != native_h {
                    return;
                }
                for ly in 0..canvas.height {
                    let ny = native_h - 1 - ly;
                    let src_row = ly * canvas.width;
                    let dst_row = ny * native_w;
                    for lx in 0..canvas.width {
                        out_native[dst_row + (native_w - 1 - lx)] = canvas.pixels[src_row + lx];
                    }
                }
            }
            ScreenOrientation::Landscape270 => {
                if canvas.width != native_h || canvas.height != native_w {
                    return;
                }
                for ly in 0..canvas.height {
                    let nx = ly;
                    let src_row = ly * canvas.width;
                    for lx in 0..canvas.width {
                        let ny = native_h - 1 - lx;
                        out_native[ny * native_w + nx] = canvas.pixels[src_row + lx];
                    }
                }
            }
        }
    }

    #[test]
    fn project_to_native_matches_reference_for_all_orientations_and_tile_edges() {
        for (width, height) in [(1, 1), (31, 33), (32, 32), (37, 73), (100, 140)] {
            let canvas = GrayCanvas {
                width,
                height,
                pixels: (0..width * height)
                    .map(|index| ((index * 37 + 11) % 256) as u8)
                    .collect(),
                clip: None,
            };
            for orientation in ScreenOrientation::ALL {
                let (native_w, native_h) = match orientation {
                    ScreenOrientation::Portrait0 | ScreenOrientation::Portrait180 => {
                        (width, height)
                    }
                    ScreenOrientation::Landscape90 | ScreenOrientation::Landscape270 => {
                        (height, width)
                    }
                };
                let mut expected = vec![0xA5; native_w * native_h];
                let mut actual = expected.clone();
                reference_project(&canvas, orientation, native_w, native_h, &mut expected);
                canvas.project_to_native(orientation, native_w, native_h, &mut actual);
                assert_eq!(
                    actual, expected,
                    "{orientation:?} projection differed for logical size {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn with_clip_bounds_all_drawing_primitives_and_restores_on_exit() {
        use super::RectF;

        let at = |canvas: &GrayCanvas, x: usize, y: usize| canvas.pixels[y * canvas.width + x];
        let mut canvas = GrayCanvas::new(20, 20);

        canvas.with_clip(RectF::new(5.0, 5.0, 15.0, 15.0), |canvas| {
            canvas.fill_rect(RectF::new(0.0, 0.0, 20.0, 20.0), 0x00);
            canvas.blend_pixel(4, 10, 0x00, 255);
            canvas.blend_pixel(10, 10, 0x00, 255);
            canvas.draw_hline(0.0, 20.0, 2.0, 2.0, 0x00);
            canvas.draw_vline(2.0, 0.0, 20.0, 2.0, 0x00);
            canvas.blit_alpha_bitmap(&[255u8; 16], 4, 4, 13, 13, 0x00, None);
            canvas.blit_alpha_bitmap(&[255u8; 16], 4, 4, 0, 0, 0x00, None);

            // Nested clip intersects with the enclosing clip.
            canvas.with_clip(RectF::new(10.0, 10.0, 20.0, 20.0), |canvas| {
                canvas.fill_rect(RectF::new(0.0, 0.0, 20.0, 20.0), 0x40);
            });
            // Inner clip restored: back to the 5..15 bounds.
            canvas.blend_pixel(6, 6, 0x00, 255);
            canvas.blend_pixel(16, 16, 0x00, 255);
        });

        // Inside the clip: drawing landed.
        assert_eq!(at(&canvas, 10, 10), 0x40);
        assert_eq!(at(&canvas, 6, 6), 0x00);
        assert_eq!(at(&canvas, 14, 14), 0x40);
        // Outside the clip: untouched white, from every primitive.
        for &(x, y) in &[
            (0usize, 0usize),
            (4, 10),
            (10, 2),
            (2, 10),
            (15, 15),
            (19, 19),
            (6, 16),
        ] {
            assert_eq!(at(&canvas, x, y), 0xFF, "pixel ({x}, {y}) escaped the clip");
        }

        // Outer clip restored: unclipped drawing works again.
        canvas.blend_pixel(0, 0, 0x00, 255);
        assert_eq!(at(&canvas, 0, 0), 0x00);
    }

    #[test]
    fn project_to_native_rejects_mismatched_dimensions_without_writing() {
        let canvas = GrayCanvas::new(37, 73);
        for orientation in ScreenOrientation::ALL {
            let native_w = 38;
            let native_h = 73;
            let mut output = vec![0xA5; native_w * native_h];
            canvas.project_to_native(orientation, native_w, native_h, &mut output);
            assert!(
                output.iter().all(|&pixel| pixel == 0xA5),
                "{orientation:?} wrote output despite mismatched dimensions"
            );
        }
    }
}
