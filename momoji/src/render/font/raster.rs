use super::cmap::{map_glyph_id, scaled_glyph_id_advance};
use super::gsub::{SingleSubstTable, DEFAULT_VERTICAL_BASELINE_RATIO};
use super::{CachedGlyph, LoadedFont, ResolvedGlyph, SwashFontEngine};
use crate::kernel::{clamp_font_weight, font_weight_variable_axis, WriterFontFamily};
use std::collections::HashMap;
use swash::scale::{Render, Source};
use swash::zeno::Format;
use swash::FontRef;

pub(super) const MAX_ADVANCE_CACHE_ENTRIES: usize = 16_384;
pub(super) const MAX_BITMAP_CACHE_ENTRIES: usize = 8192;
pub(super) const MAX_BITMAP_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum GlyphTransform {
    Upright,
    Rotate90,
    VerticalSubst,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct GlyphRequest {
    pub(super) family: WriterFontFamily,
    pub(super) size_px: u16,
    pub(super) weight: i8,
    pub(super) glyph: ResolvedGlyph,
    pub(super) transform: GlyphTransform,
    pub(super) ruby: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct GlyphCacheKey {
    pub(super) family: WriterFontFamily,
    pub(super) size_px: u16,
    pub(super) weight: i8,
    pub(super) glyph: ResolvedGlyph,
    pub(super) transform: GlyphTransform,
    pub(super) ruby: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct AdvanceCacheKey {
    pub(super) family: WriterFontFamily,
    pub(super) size_px: u16,
    pub(super) glyph: ResolvedGlyph,
    pub(super) ruby: bool,
}

/// Resolves the final GID after optional `ruby` and `vert` single substitutions.
pub(super) fn resolve_substituted_gid(
    vert: &SingleSubstTable,
    ruby: &SingleSubstTable,
    base_gid: u16,
    transform: GlyphTransform,
    use_ruby: bool,
) -> u16 {
    match (transform, use_ruby) {
        (GlyphTransform::VerticalSubst, true) => ruby
            .lookup(base_gid)
            .and_then(|r| vert.lookup(r))
            .or_else(|| vert.lookup(base_gid).and_then(|v| ruby.lookup(v)))
            .or_else(|| vert.lookup(base_gid))
            .or_else(|| ruby.lookup(base_gid))
            .unwrap_or(base_gid),
        (GlyphTransform::VerticalSubst, false) => vert.lookup(base_gid).unwrap_or(base_gid),
        (_, true) => ruby.lookup(base_gid).unwrap_or(base_gid),
        (_, false) => base_gid,
    }
}

pub(super) fn resolve_glyph_face<'a>(
    font_data: &'a HashMap<WriterFontFamily, LoadedFont>,
    family: WriterFontFamily,
    glyph: ResolvedGlyph,
) -> Option<(WriterFontFamily, &'a LoadedFont, FontRef<'a>, u16)> {
    let resolved = font_data
        .contains_key(&family)
        .then_some(family)
        .or_else(|| font_data.keys().next().copied())?;
    let loaded = &font_data[&resolved];
    let font_ref = FontRef::from_index(loaded.backing.as_slice(), 0)?;
    let gid = map_glyph_id(&font_ref, glyph);
    if gid == 0 && resolved != WriterFontFamily::Mincho {
        if let Some(mincho) = font_data.get(&WriterFontFamily::Mincho) {
            if let Some(mincho_ref) = FontRef::from_index(mincho.backing.as_slice(), 0) {
                let fb_gid = map_glyph_id(&mincho_ref, glyph);
                if fb_gid != 0 {
                    return Some((WriterFontFamily::Mincho, mincho, mincho_ref, fb_gid));
                }
            }
        }
    }
    Some((resolved, loaded, font_ref, gid))
}

impl SwashFontEngine {
    pub(super) fn resolved_vertical_baseline_ratio(
        &self,
        family: WriterFontFamily,
        glyph: ResolvedGlyph,
    ) -> f32 {
        resolve_glyph_face(&self.font_data, family, glyph)
            .map_or(DEFAULT_VERTICAL_BASELINE_RATIO, |(_, loaded, _, _)| {
                loaded.vertical_baseline_ratio
            })
    }

    pub(super) fn cached_advance(
        &mut self,
        family: WriterFontFamily,
        size_px: u16,
        glyph: ResolvedGlyph,
        ruby: bool,
    ) -> f32 {
        let key = AdvanceCacheKey {
            family,
            size_px,
            glyph,
            ruby,
        };
        if let Some(&advance) = self.advance_cache.get(&key) {
            return advance;
        }

        let advance = self.compute_advance(family, size_px, glyph, ruby);
        if self.advance_cache.len() >= MAX_ADVANCE_CACHE_ENTRIES {
            self.advance_cache.remove_lru();
        }
        self.advance_cache.insert(key, advance);
        advance
    }

    fn compute_advance(
        &self,
        family: WriterFontFamily,
        size_px: u16,
        glyph: ResolvedGlyph,
        ruby: bool,
    ) -> f32 {
        let Some((_, loaded, font_ref, base_gid)) =
            resolve_glyph_face(&self.font_data, family, glyph)
        else {
            return fallback_placeholder_advance(glyph.ch, size_px as f32);
        };
        let glyph_id = if ruby {
            loaded.ruby.lookup(base_gid).unwrap_or(base_gid)
        } else {
            base_gid
        };
        scaled_glyph_id_advance(&font_ref, glyph_id, glyph.ch, size_px as f32)
    }

    pub(super) fn cache_bitmap_glyph(&mut self, key: GlyphCacheKey, glyph: CachedGlyph) {
        if let Some((_, old)) = self.glyph_cache.remove(&key) {
            self.glyph_cache_bitmap_bytes -= old.bitmap.len();
        }

        let bitmap_len = glyph.bitmap.len();
        while !self.glyph_cache.is_empty()
            && (self.glyph_cache.len() >= MAX_BITMAP_CACHE_ENTRIES
                || self.glyph_cache_bitmap_bytes.saturating_add(bitmap_len)
                    > MAX_BITMAP_CACHE_BYTES)
        {
            let (_, evicted) = self
                .glyph_cache
                .remove_lru()
                .expect("non-empty glyph cache must have an LRU entry");
            self.glyph_cache_bitmap_bytes -= evicted.bitmap.len();
        }

        self.glyph_cache_bitmap_bytes += bitmap_len;
        let old = self.glyph_cache.insert(key, glyph);
        debug_assert!(old.is_none());
    }

    pub(super) fn get_glyph(&mut self, req: GlyphRequest) -> Option<&CachedGlyph> {
        let clamped_w = clamp_font_weight(req.weight);
        let key = GlyphCacheKey {
            family: req.family,
            size_px: req.size_px,
            weight: clamped_w,
            glyph: req.glyph,
            transform: req.transform,
            ruby: req.ruby,
        };
        if self.glyph_cache.contains_key(&key) {
            return self.glyph_cache.get(&key);
        }
        let rasterized = self.rasterize_glyph(GlyphRequest {
            weight: clamped_w,
            ..req
        });
        self.cache_bitmap_glyph(key, rasterized);
        self.glyph_cache.get(&key)
    }

    fn rasterize_glyph(&mut self, req: GlyphRequest) -> CachedGlyph {
        let Some((resolved_family, loaded, font_ref, base_gid)) =
            resolve_glyph_face(&self.font_data, req.family, req.glyph)
        else {
            return fallback_placeholder_glyph(req.glyph.ch, req.size_px as f32);
        };

        let glyph_id = resolve_substituted_gid(
            &loaded.vert,
            &loaded.ruby,
            base_gid,
            req.transform,
            req.ruby,
        );
        let fsize = req.size_px as f32;

        let var_axis = font_weight_variable_axis(req.weight);
        let mut builder = self.scale_ctx.builder(font_ref).size(fsize).hint(true);
        if resolved_family.is_variable_weight() {
            builder = builder.variations(&[("wght", var_axis)]);
        }
        let mut scaler = builder.build();

        let advance = scaled_glyph_id_advance(&font_ref, glyph_id, req.glyph.ch, fsize);

        let embolden = if !resolved_family.is_variable_weight() && req.weight > -2 {
            // Smooth optical stroke thickening for static fonts (Klee One)
            fsize
                * [0.004, 0.008, 0.014, 0.020, 0.028, 0.036][(req.weight + 1).clamp(0, 5) as usize]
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
                advance,
                bitmap: Vec::new(),
            };
        };

        let (Ok(bw), Ok(bh)) = (
            usize::try_from(image.placement.width),
            usize::try_from(image.placement.height),
        ) else {
            return CachedGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance,
                bitmap: Vec::new(),
            };
        };

        if req.transform == GlyphTransform::Rotate90 && bw > 0 && bh > 0 {
            // Rotate bitmap 90° clockwise: dst(bh - 1 - sy, sx) = src(sx, sy)
            let rw = bh;
            let rh = bw;
            let Some(rotated_len) = rw.checked_mul(rh) else {
                return CachedGlyph {
                    width: 0,
                    height: 0,
                    left: 0,
                    top: 0,
                    advance,
                    bitmap: Vec::new(),
                };
            };
            let mut rotated = vec![0u8; rotated_len];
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
                left: image.placement.left,
                top: image.placement.top,
                advance,
                bitmap: rotated,
            }
        } else {
            CachedGlyph {
                width: bw,
                height: bh,
                left: image.placement.left,
                top: image.placement.top,
                advance,
                bitmap: image.data,
            }
        }
    }
}

fn fallback_placeholder_size(ch: char, size_px: f32) -> usize {
    let scale = if ch.is_ascii() { 0.55 } else { 0.85 };
    (size_px * scale).round().max(4.0) as usize
}

pub(super) fn fallback_placeholder_advance(ch: char, size_px: f32) -> f32 {
    match ch {
        '\u{3000}' => size_px,
        c if c.is_whitespace() => size_px * 0.35,
        c => (fallback_placeholder_size(c, size_px) as f32) + 2.0,
    }
}

pub(super) fn fallback_placeholder_glyph(ch: char, size_px: f32) -> CachedGlyph {
    let advance = fallback_placeholder_advance(ch, size_px);
    if ch.is_whitespace() {
        return CachedGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            advance,
            bitmap: Vec::new(),
        };
    }
    let (w, h) = (
        fallback_placeholder_size(ch, size_px),
        (size_px * 0.75).round().max(4.0) as usize,
    );
    let mut bitmap = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            if x == 0 || x + 1 == w || y == 0 || y + 1 == h {
                bitmap[y * w + x] = 255;
            }
        }
    }
    CachedGlyph {
        width: w,
        height: h,
        left: 1,
        top: (h as i32) - 1,
        advance,
        bitmap,
    }
}
