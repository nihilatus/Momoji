use crate::config::{
    clamp_font_weight, font_weight_variable_axis, WriterFontFamily,
};
use crate::render::canvas::{GrayCanvas, RectF};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;
use swash::FontRef;

const MAX_GLYPH_CACHE_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    family: WriterFontFamily,
    size_px: u16,
    weight: i8,
    ch: char,
    rotate90: bool,
}

#[derive(Debug, Clone)]
pub struct CachedGlyph {
    pub width: usize,
    pub height: usize,
    pub left: i32,
    pub top: i32,
    pub advance: f32,
    pub bitmap: Vec<u8>,
}

/// Pure-Rust Japanese OpenType/TrueType font engine powered by `swash`.
/// Supports Variable Font `'wght'` axis (`NotoSerifJP-VF`, `NotoSansJP-VF`),
/// optical dilation for static fonts (`KleeOne-Regular`), 90° rotated vertical glyphs,
/// and an LRU-bounded raster cache for sub-millisecond E-Ink typing repaints.
pub struct SwashFontEngine {
    font_data: HashMap<WriterFontFamily, Vec<u8>>,
    scale_ctx: ScaleContext,
    glyph_cache: HashMap<GlyphCacheKey, CachedGlyph>,
}

impl SwashFontEngine {
    pub fn load_from_dir(fonts_dir: &Path) -> Self {
        let mut font_data = HashMap::new();
        for family in WriterFontFamily::ALL {
            let path = fonts_dir.join(family.asset_file());
            if let Ok(bytes) = fs::read(&path) {
                eprintln!("[font] Loaded {} ({} KB)", family.asset_file(), bytes.len() / 1024);
                font_data.insert(family, bytes);
            } else {
                eprintln!("[font] Warning: missing font {}", path.display());
            }
        }
        Self {
            font_data,
            scale_ctx: ScaleContext::new(),
            glyph_cache: HashMap::with_capacity(1024),
        }
    }

    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            font_data: HashMap::new(),
            scale_ctx: ScaleContext::new(),
            glyph_cache: HashMap::new(),
        }
    }

    pub fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        let mut total = 0.0f32;
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        for ch in text.chars() {
            if let Some(g) = self.get_glyph(family, sz, weight, ch, false) {
                total += g.advance;
            }
        }
        total
    }

    pub fn draw_text(
        &mut self,
        canvas: &mut GrayCanvas,
        text: &str,
        x: f32,
        baseline_y: f32,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
        fg_gray: u8,
        clip: Option<RectF>,
    ) -> f32 {
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        let mut pen_x = x;
        for ch in text.chars() {
            let g = self.get_glyph(family, sz, weight, ch, false).cloned();
            if let Some(g) = g {
                if !g.bitmap.is_empty() {
                    let dst_x = pen_x.round() as i32 + g.left;
                    let dst_y = baseline_y.round() as i32 - g.top;
                    canvas.blit_alpha_bitmap(&g.bitmap, g.width, g.height, dst_x, dst_y, fg_gray, clip);
                }
                pen_x += g.advance;
            }
        }
        pen_x - x
    }

    pub fn draw_text_centered(
        &mut self,
        canvas: &mut GrayCanvas,
        text: &str,
        rect: RectF,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
        fg_gray: u8,
    ) {
        let w = self.measure_text(text, family, size_px, weight);
        let x = rect.center_x() - w * 0.5;
        let baseline_y = rect.center_y() + size_px * 0.34;
        self.draw_text(canvas, text, x, baseline_y, family, size_px, weight, fg_gray, Some(rect));
    }

    /// Draws a single glyph centered at `(center_x, center_y)` (supporting 90° clockwise rotation
    /// for vertical Japanese punctuation, dashes, and ASCII letters).
    pub fn draw_vertical_glyph_centered(
        &mut self,
        canvas: &mut GrayCanvas,
        ch: char,
        center_x: f32,
        center_y: f32,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
        rotate90: bool,
        fg_gray: u8,
    ) {
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        let Some(g) = self.get_glyph(family, sz, weight, ch, rotate90).cloned() else {
            return;
        };
        if g.bitmap.is_empty() {
            return;
        }
        if rotate90 {
            let dst_x = (center_x - g.width as f32 * 0.5).round() as i32;
            let dst_y = (center_y - g.height as f32 * 0.5).round() as i32;
            canvas.blit_alpha_bitmap(&g.bitmap, g.width, g.height, dst_x, dst_y, fg_gray, None);
        } else {
            let baseline_y = center_y + size_px * 0.36;
            let dst_x = (center_x - g.advance * 0.5).round() as i32 + g.left;
            let dst_y = baseline_y.round() as i32 - g.top;
            canvas.blit_alpha_bitmap(&g.bitmap, g.width, g.height, dst_x, dst_y, fg_gray, None);
        }
    }

    fn get_glyph(
        &mut self,
        family: WriterFontFamily,
        size_px: u16,
        weight: i8,
        ch: char,
        rotate90: bool,
    ) -> Option<&CachedGlyph> {
        let clamped_w = clamp_font_weight(weight);
        let key = GlyphCacheKey {
            family,
            size_px,
            weight: clamped_w,
            ch,
            rotate90,
        };
        if self.glyph_cache.contains_key(&key) {
            return self.glyph_cache.get(&key);
        }
        if self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES {
            self.glyph_cache.clear();
        }
        let glyph = self.rasterize_glyph(family, size_px, clamped_w, ch, rotate90);
        self.glyph_cache.insert(key, glyph);
        self.glyph_cache.get(&key)
    }

    fn rasterize_glyph(
        &mut self,
        family: WriterFontFamily,
        size_px: u16,
        weight: i8,
        ch: char,
        rotate90: bool,
    ) -> CachedGlyph {
        let resolved_family = if self.font_data.contains_key(&family) {
            family
        } else if let Some(&fallback) = self.font_data.keys().next() {
            fallback
        } else {
            return fallback_placeholder_glyph(ch, size_px as f32);
        };

        let bytes = &self.font_data[&resolved_family];
        let Some(font_ref) = FontRef::from_index(bytes, 0) else {
            return fallback_placeholder_glyph(ch, size_px as f32);
        };

        let glyph_id = font_ref.charmap().map(ch);
        let fsize = size_px as f32;

        let var_axis = font_weight_variable_axis(weight);
        let mut builder = self.scale_ctx.builder(font_ref).size(fsize).hint(true);
        if resolved_family.is_variable_weight() {
            builder = builder.variations(&[("wght", var_axis)]);
        }
        let mut scaler = builder.build();

        let metrics = font_ref.metrics(&[]);
        let scale_factor = if metrics.units_per_em > 0 {
            fsize / metrics.units_per_em as f32
        } else {
            fsize / 1000.0
        };
        let advance = font_ref.glyph_metrics(&[]).advance_width(glyph_id) * scale_factor;

        let embolden = if !resolved_family.is_variable_weight() && weight > -2 {
            // Smooth optical stroke thickening for static fonts (Klee One)
            match weight {
                -1 => fsize * 0.004,
                0 => fsize * 0.008,
                1 => fsize * 0.014,
                2 => fsize * 0.020,
                3 => fsize * 0.028,
                _ => fsize * 0.036,
            }
        } else {
            0.0
        };

        let mut render = Render::new(&[Source::Outline]);
        render.format(Format::Alpha);
        if embolden > 0.01 {
            render.embolden(embolden);
        }

        let Some(image) = render.render(&mut scaler, glyph_id) else {
            return CachedGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance: if advance > 0.0 { advance } else { fsize * 0.5 },
                bitmap: Vec::new(),
            };
        };

        let bw = image.placement.width as usize;
        let bh = image.placement.height as usize;

        if rotate90 && bw > 0 && bh > 0 {
            // Rotate bitmap 90° clockwise: dst(bh - 1 - sy, sx) = src(sx, sy)
            let rw = bh;
            let rh = bw;
            let mut rotated = vec![0u8; rw * rh];
            for sy in 0..bh {
                for sx in 0..bw {
                    let dx = bh - 1 - sy;
                    let dy = sx;
                    rotated[dy * rw + dx] = image.data[sy * bw + sx];
                }
            }
            CachedGlyph {
                width: rw,
                height: rh,
                left: 0,
                top: 0,
                advance: if advance > 0.0 { advance } else { fsize },
                bitmap: rotated,
            }
        } else {
            CachedGlyph {
                width: bw,
                height: bh,
                left: image.placement.left,
                top: image.placement.top,
                advance: if advance > 0.0 { advance } else { fsize },
                bitmap: image.data,
            }
        }
    }
}

fn fallback_placeholder_glyph(ch: char, size_px: f32) -> CachedGlyph {
    if ch.is_whitespace() {
        let adv = if ch == '\u{3000}' {
            size_px
        } else {
            size_px * 0.35
        };
        return CachedGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            advance: adv,
            bitmap: Vec::new(),
        };
    }
    let w = (size_px * if ch.is_ascii() { 0.55 } else { 0.85 }).round().max(4.0) as usize;
    let h = (size_px * 0.75).round().max(4.0) as usize;
    let mut bmp = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            if x == 0 || x + 1 == w || y == 0 || y + 1 == h {
                bmp[y * w + x] = 255;
            }
        }
    }
    CachedGlyph {
        width: w,
        height: h,
        left: 1,
        top: (h as i32) - 1,
        advance: (w as f32) + 2.0,
        bitmap: bmp,
    }
}
