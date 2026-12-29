use crate::assets::font_file_name;
use crate::kernel::{RectF, TextMeasurer, WriterFontFamily};
use crate::render::canvas::{AlphaBitmapBlit, GrayCanvas};
use crate::sys_util::{ByteBacking, LruCache};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use swash::scale::ScaleContext;
use swash::FontRef;
use unicode_segmentation::UnicodeSegmentation;

mod cmap;
mod gsub;
mod kana;
mod raster;

#[cfg(test)]
use cmap::{lookup_cmap_format14, CmapVariant};
#[cfg(test)]
use gsub::VertSubstTable;
pub use kana::{compose_japanese_nfd_kana, resolve_glyph_cluster};
#[cfg(test)]
use raster::{
    fallback_placeholder_advance, fallback_placeholder_glyph, AdvanceCacheKey, GlyphCacheKey,
    GlyphTransform, MAX_ADVANCE_CACHE_ENTRIES, MAX_BITMAP_CACHE_BYTES, MAX_BITMAP_CACHE_ENTRIES,
};

struct LoadedFont {
    backing: ByteBacking,
    vert: gsub::VertSubstTable,
    vertical_baseline_ratio: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResolvedGlyph {
    pub ch: char,
    pub variation_selector: Option<char>,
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub family: WriterFontFamily,
    pub size_px: f32,
    pub weight: i8,
    pub fg_gray: u8,
}

impl TextStyle {
    pub const fn new(family: WriterFontFamily, size_px: f32, weight: i8, fg_gray: u8) -> Self {
        Self {
            family,
            size_px,
            weight,
            fg_gray,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct VerticalGlyphSpec<'a> {
    pub cluster: &'a str,
    pub center_x: f32,
    pub center_y: f32,
    pub style: TextStyle,
    pub rotate90: bool,
    pub use_vert: bool,
}

/// Pure-Rust Japanese OpenType/TrueType font engine powered by `swash`.
/// Supports Variable Font `'wght'` axis (`NotoSerifJP-VF`, `NotoSansJP-VF`),
/// optical dilation for static fonts (`KleeOne-Regular`), native OpenType
/// `GSUB vert` vertical substitution, per-glyph `Mincho` fallback, 90° rotated
/// vertical fallback glyphs, and an LRU-bounded raster cache for sub-millisecond
/// E-Ink typing repaints.
pub struct SwashFontEngine {
    font_data: HashMap<WriterFontFamily, LoadedFont>,
    scale_ctx: ScaleContext,
    advance_cache: LruCache<raster::AdvanceCacheKey, f32>,
    glyph_cache: LruCache<raster::GlyphCacheKey, CachedGlyph>,
    glyph_cache_bitmap_bytes: usize,
    vertical_gsub_lang_tag: Option<[u8; 4]>,
}

impl SwashFontEngine {
    fn with_font_data(
        font_data: HashMap<WriterFontFamily, LoadedFont>,
        vertical_gsub_lang_tag: Option<[u8; 4]>,
    ) -> Self {
        Self {
            font_data,
            scale_ctx: ScaleContext::new(),
            advance_cache: LruCache::with_capacity(raster::MAX_ADVANCE_CACHE_ENTRIES),
            glyph_cache: LruCache::with_capacity(raster::MAX_BITMAP_CACHE_ENTRIES),
            glyph_cache_bitmap_bytes: 0,
            vertical_gsub_lang_tag,
        }
    }

    fn read_valid_font(path: &Path) -> io::Result<ByteBacking> {
        let backing = ByteBacking::mmap_file(path)?;
        if FontRef::from_index(backing.as_slice(), 0).is_some() {
            return Ok(backing);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid OpenType/TrueType font",
        ))
    }

    pub fn validate_font_file(path: &Path) -> io::Result<()> {
        let err = |e: io::Error| {
            io::Error::new(e.kind(), format!("required font {}: {e}", path.display()))
        };
        Self::read_valid_font(path).map(|_| ()).map_err(err)
    }

    fn load_fonts(
        fonts_dir: &Path,
        strict: bool,
        vertical_gsub_lang_tag: Option<[u8; 4]>,
    ) -> io::Result<Self> {
        let mut font_data = HashMap::new();
        for family in WriterFontFamily::ALL {
            let name = font_file_name(family);
            let path = fonts_dir.join(name);
            let backing = match Self::read_valid_font(&path) {
                Ok(b) => b,
                Err(e) if strict => {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("required font {}: {e}", path.display()),
                    ));
                }
                Err(e) => {
                    eprintln!("[font] Warning: could not load {}: {e}", path.display());
                    continue;
                }
            };
            let len_kb = backing.as_slice().len() / 1024;
            let (vert, vertical_baseline_ratio) = {
                let font_ref = FontRef::from_index(backing.as_slice(), 0)
                    .expect("validated font must parse with swash");
                (
                    gsub::VertSubstTable::parse_with_lang(&font_ref, vertical_gsub_lang_tag),
                    gsub::vertical_baseline_ratio(&font_ref),
                )
            };
            eprintln!("[font] Loaded {name} ({len_kb} KB)");
            font_data.insert(
                family,
                LoadedFont {
                    backing,
                    vert,
                    vertical_baseline_ratio,
                },
            );
        }
        Ok(Self::with_font_data(font_data, vertical_gsub_lang_tag))
    }

    pub fn load_from_dir(fonts_dir: &Path) -> Self {
        Self::load_from_dir_with_lang(fonts_dir, None)
    }

    pub fn load_from_dir_with_lang(
        fonts_dir: &Path,
        vertical_gsub_lang_tag: Option<[u8; 4]>,
    ) -> Self {
        Self::load_fonts(fonts_dir, false, vertical_gsub_lang_tag)
            .expect("best-effort font loading never returns Err")
    }

    pub fn load_from_dir_strict(fonts_dir: &Path) -> io::Result<Self> {
        Self::load_from_dir_strict_with_lang(fonts_dir, None)
    }

    pub fn load_from_dir_strict_with_lang(
        fonts_dir: &Path,
        vertical_gsub_lang_tag: Option<[u8; 4]>,
    ) -> io::Result<Self> {
        Self::load_fonts(fonts_dir, true, vertical_gsub_lang_tag)
    }

    pub fn vertical_gsub_lang_tag(&self) -> Option<[u8; 4]> {
        self.vertical_gsub_lang_tag
    }

    pub fn set_vertical_gsub_lang_tag(&mut self, lang_tag: Option<[u8; 4]>) {
        if self.vertical_gsub_lang_tag == lang_tag {
            return;
        }
        self.vertical_gsub_lang_tag = lang_tag;
        for loaded in self.font_data.values_mut() {
            if let Some(font_ref) = FontRef::from_index(loaded.backing.as_slice(), 0) {
                loaded.vert = gsub::VertSubstTable::parse_with_lang(&font_ref, lang_tag);
            }
        }
        self.glyph_cache.clear();
        self.glyph_cache_bitmap_bytes = 0;
    }

    pub fn empty() -> Self {
        Self {
            font_data: HashMap::new(),
            scale_ctx: ScaleContext::new(),
            advance_cache: LruCache::with_capacity(0),
            glyph_cache: LruCache::with_capacity(0),
            glyph_cache_bitmap_bytes: 0,
            vertical_gsub_lang_tag: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn cached_glyphs(&self) -> Vec<ResolvedGlyph> {
        self.glyph_cache.keys().map(|key| key.glyph).collect()
    }

    pub fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        _weight: i8,
    ) -> f32 {
        let mut total = 0.0f32;
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        for cluster in text.graphemes(true) {
            let Some(glyph) = resolve_glyph_cluster(cluster) else {
                continue;
            };
            total += self.cached_advance(family, sz, glyph);
        }
        total
    }

    pub fn draw_text(
        &mut self,
        canvas: &mut GrayCanvas,
        text: &str,
        x: f32,
        baseline_y: f32,
        style: TextStyle,
        clip: Option<RectF>,
    ) -> f32 {
        let sz = style.size_px.round().clamp(10.0, 220.0) as u16;
        let mut pen_x = x;
        for cluster in text.graphemes(true) {
            let Some(glyph) = resolve_glyph_cluster(cluster) else {
                continue;
            };
            let g = self.get_glyph(
                style.family,
                sz,
                style.weight,
                glyph,
                raster::GlyphTransform::Upright,
            );
            if let Some(g) = g {
                if !g.bitmap.is_empty() {
                    let dst_x = pen_x.round() as i32 + g.left;
                    let dst_y = baseline_y.round() as i32 - g.top;
                    canvas.blit_alpha_bitmap(AlphaBitmapBlit {
                        bitmap: &g.bitmap,
                        width: g.width,
                        height: g.height,
                        dst_x,
                        dst_y,
                        fg_gray: style.fg_gray,
                        clip,
                    });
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
        style: TextStyle,
    ) {
        let w = self.measure_text(text, style.family, style.size_px, style.weight);
        let x = rect.center_x() - w * 0.5;
        let baseline_y = rect.center_y() + style.size_px * 0.34;
        self.draw_text(canvas, text, x, baseline_y, style, Some(rect));
    }

    /// Returns `true` when the resolved font face (including `Mincho` per-glyph
    /// fallback for missing `cmap` entries) provides a native `GSUB vert` glyph
    /// for `cluster`.
    pub fn has_vertical_glyph(&self, family: WriterFontFamily, cluster: &str) -> bool {
        let Some(glyph) = resolve_glyph_cluster(cluster) else {
            return false;
        };
        let Some((_, loaded, _, base_gid)) =
            raster::resolve_glyph_face(&self.font_data, family, glyph)
        else {
            return false;
        };
        base_gid != 0 && loaded.vert.lookup(base_gid).is_some()
    }

    /// Draws a single grapheme cluster centered at `(center_x, center_y)` (supporting
    /// Japanese NFD kana composition, SVS/IVS variation selectors, native `GSUB vert`
    /// substitution, `sTypo`-derived em-box vertical centering, and 90° clockwise rotation).
    pub fn draw_vertical_glyph_centered(
        &mut self,
        canvas: &mut GrayCanvas,
        spec: VerticalGlyphSpec<'_>,
    ) {
        let Some(glyph) = resolve_glyph_cluster(spec.cluster) else {
            return;
        };
        let style = spec.style;
        let sz = style.size_px.round().clamp(10.0, 220.0) as u16;
        let transform = if spec.use_vert {
            raster::GlyphTransform::VerticalSubst
        } else if spec.rotate90 {
            raster::GlyphTransform::Rotate90
        } else {
            raster::GlyphTransform::Upright
        };
        let baseline_ratio = self.resolved_vertical_baseline_ratio(style.family, glyph);
        let Some(g) = self.get_glyph(style.family, sz, style.weight, glyph, transform) else {
            return;
        };
        if g.bitmap.is_empty() {
            return;
        }
        let (dst_x, dst_y) = if transform == raster::GlyphTransform::Rotate90 {
            (
                (spec.center_x - g.width as f32 * 0.5).round() as i32,
                (spec.center_y - g.height as f32 * 0.5).round() as i32,
            )
        } else {
            let baseline_y = spec.center_y + style.size_px * baseline_ratio;
            (
                (spec.center_x - g.advance * 0.5).round() as i32 + g.left,
                baseline_y.round() as i32 - g.top,
            )
        };
        canvas.blit_alpha_bitmap(AlphaBitmapBlit {
            bitmap: &g.bitmap,
            width: g.width,
            height: g.height,
            dst_x,
            dst_y,
            fg_gray: style.fg_gray,
            clip: None,
        });
    }
}

impl TextMeasurer for SwashFontEngine {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        SwashFontEngine::measure_text(self, text, family, size_px, weight)
    }
}

#[cfg(test)]
mod tests;
