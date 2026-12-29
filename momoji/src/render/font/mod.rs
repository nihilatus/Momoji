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
use cmap::{lookup_cmap_format14, map_glyph_id, CmapVariant};
#[cfg(test)]
use gsub::SingleSubstTable;
pub use kana::{
    compose_japanese_nfd_kana, resolve_cluster_parts, resolve_glyph_cluster, ClusterMark,
};
#[cfg(test)]
use raster::{
    fallback_placeholder_advance, fallback_placeholder_glyph, resolve_substituted_gid,
    AdvanceCacheKey, GlyphCacheKey, GlyphTransform, MAX_ADVANCE_CACHE_ENTRIES,
    MAX_BITMAP_CACHE_BYTES, MAX_BITMAP_CACHE_ENTRIES,
};

/// Horizontal shift applied to spacing `゛` (`U+309B`) / `゜` (`U+309C`) when
/// composing unprecomposed dakuten/handakuten clusters (`あ゙`, `ん゙`). In all
/// three bundled fonts those spacing glyphs sit at `x≈0.02..0.30em`; shifting
/// by `0.68em` lands them at `~0.70..0.98em` matching precomposed kana.
const COMBINING_DAKUTEN_SHIFT_X_RATIO: f32 = 0.68;

struct LoadedFont {
    backing: ByteBacking,
    vert: gsub::SingleSubstTable,
    ruby: gsub::SingleSubstTable,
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
    /// Bitmap horizontal bearing (remains unrotated for `Rotate90` glyphs).
    pub left: i32,
    /// Bitmap vertical bearing (remains unrotated for `Rotate90` glyphs).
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
    pub ruby: bool,
}

impl TextStyle {
    pub const fn new(family: WriterFontFamily, size_px: f32, weight: i8, fg_gray: u8) -> Self {
        Self {
            family,
            size_px,
            weight,
            fg_gray,
            ruby: false,
        }
    }

    pub const fn with_ruby(mut self, ruby: bool) -> Self {
        self.ruby = ruby;
        self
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

fn blit_glyph_at(
    canvas: &mut GrayCanvas,
    glyph: &CachedGlyph,
    dst_x: i32,
    dst_y: i32,
    fg_gray: u8,
    clip: Option<RectF>,
) {
    if !glyph.bitmap.is_empty() {
        canvas.blit_alpha_bitmap(AlphaBitmapBlit {
            bitmap: &glyph.bitmap,
            width: glyph.width,
            height: glyph.height,
            dst_x,
            dst_y,
            fg_gray,
            clip,
        });
    }
}

/// Pure-Rust Japanese OpenType/TrueType font engine powered by `swash`.
/// Supports Variable Font `'wght'` axis (`NotoSerifJP-VF`, `NotoSansJP-VF`),
/// optical dilation for static fonts (`KleeOne-Regular`), native OpenType
/// `GSUB vert`/`ruby` substitution, per-glyph `Mincho` fallback, 90° rotated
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
            let (vert, ruby, vertical_baseline_ratio) = {
                let font_ref = FontRef::from_index(backing.as_slice(), 0)
                    .expect("validated font must parse with swash");
                (
                    gsub::SingleSubstTable::parse_with_lang(&font_ref, vertical_gsub_lang_tag),
                    gsub::SingleSubstTable::parse_feature_with_lang(
                        &font_ref,
                        b"ruby",
                        vertical_gsub_lang_tag,
                    ),
                    gsub::vertical_baseline_ratio(&font_ref),
                )
            };
            eprintln!("[font] Loaded {name} ({len_kb} KB)");
            font_data.insert(
                family,
                LoadedFont {
                    backing,
                    vert,
                    ruby,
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
                loaded.vert = gsub::SingleSubstTable::parse_with_lang(&font_ref, lang_tag);
                loaded.ruby =
                    gsub::SingleSubstTable::parse_feature_with_lang(&font_ref, b"ruby", lang_tag);
            }
        }
        self.advance_cache.clear();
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
        weight: i8,
    ) -> f32 {
        self.measure_text_with_ruby(text, family, size_px, weight, false)
    }

    pub fn measure_text_with_ruby(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        _weight: i8,
        ruby: bool,
    ) -> f32 {
        let mut total = 0.0f32;
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        for cluster in text.graphemes(true) {
            let Some((glyph, mark)) = resolve_cluster_parts(cluster) else {
                continue;
            };
            total += self.cached_advance(family, sz, glyph, ruby);
            if let Some(ClusterMark::HalfwidthSpacing(m)) = mark {
                total += self.cached_advance(
                    family,
                    sz,
                    ResolvedGlyph {
                        ch: m,
                        variation_selector: None,
                    },
                    ruby,
                );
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
        style: TextStyle,
        clip: Option<RectF>,
    ) -> f32 {
        let sz = style.size_px.round().clamp(10.0, 220.0) as u16;
        let mut pen_x = x;
        for cluster in text.graphemes(true) {
            let Some((glyph, mark)) = resolve_cluster_parts(cluster) else {
                continue;
            };
            let base_adv = self
                .get_glyph(raster::GlyphRequest {
                    family: style.family,
                    size_px: sz,
                    weight: style.weight,
                    glyph,
                    transform: raster::GlyphTransform::Upright,
                    ruby: style.ruby,
                })
                .map(|g| {
                    blit_glyph_at(
                        canvas,
                        g,
                        pen_x.round() as i32 + g.left,
                        baseline_y.round() as i32 - g.top,
                        style.fg_gray,
                        clip,
                    );
                    g.advance
                });
            let Some(adv) = base_adv else {
                continue;
            };
            match mark {
                Some(ClusterMark::HalfwidthSpacing(m)) => {
                    pen_x += adv;
                    let mark_glyph = ResolvedGlyph {
                        ch: m,
                        variation_selector: None,
                    };
                    if let Some(mg) = self.get_glyph(raster::GlyphRequest {
                        family: style.family,
                        size_px: sz,
                        weight: style.weight,
                        glyph: mark_glyph,
                        transform: raster::GlyphTransform::Upright,
                        ruby: style.ruby,
                    }) {
                        blit_glyph_at(
                            canvas,
                            mg,
                            pen_x.round() as i32 + mg.left,
                            baseline_y.round() as i32 - mg.top,
                            style.fg_gray,
                            clip,
                        );
                        pen_x += mg.advance;
                    }
                }
                Some(ClusterMark::CombiningDakuten(m)) => {
                    let spacing = if m == '\u{3099}' { '゛' } else { '゜' };
                    let mark_glyph = ResolvedGlyph {
                        ch: spacing,
                        variation_selector: None,
                    };
                    if let Some(mg) = self.get_glyph(raster::GlyphRequest {
                        family: style.family,
                        size_px: sz,
                        weight: style.weight,
                        glyph: mark_glyph,
                        transform: raster::GlyphTransform::Upright,
                        ruby: style.ruby,
                    }) {
                        // Spacing `゛`/`゜` glyphs sit near x≈0.02..0.30 of their
                        // full-width em-box in all three bundled fonts; shift right
                        // to match Japanese precomposed dakuten placement (~0.70..0.98em).
                        let mark_dx = style.size_px * COMBINING_DAKUTEN_SHIFT_X_RATIO;
                        blit_glyph_at(
                            canvas,
                            mg,
                            (pen_x + mark_dx).round() as i32 + mg.left,
                            baseline_y.round() as i32 - mg.top,
                            style.fg_gray,
                            clip,
                        );
                    }
                    pen_x += adv;
                }
                None => pen_x += adv,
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
        let w = self.measure_text_with_ruby(
            text,
            style.family,
            style.size_px,
            style.weight,
            style.ruby,
        );
        let x = rect.center_x() - w * 0.5;
        let baseline_y = rect.center_y() + style.size_px * 0.34;
        self.draw_text(canvas, text, x, baseline_y, style, Some(rect));
    }

    /// Returns `true` when the resolved font face (including `Mincho` per-glyph
    /// fallback for missing `cmap` entries) provides a native `GSUB vert` glyph
    /// for `cluster`.
    pub fn has_vertical_glyph(&self, family: WriterFontFamily, cluster: &str) -> bool {
        self.has_vertical_glyph_for_style(family, cluster, false)
    }

    /// Returns `true` when the resolved font face provides a native vertical
    /// glyph for `cluster`, including `ruby -> vert` chaining when `ruby` is set.
    pub fn has_vertical_glyph_for_style(
        &self,
        family: WriterFontFamily,
        cluster: &str,
        ruby: bool,
    ) -> bool {
        let Some((glyph, mark)) = resolve_cluster_parts(cluster) else {
            return false;
        };
        if matches!(mark, Some(ClusterMark::HalfwidthSpacing(_))) {
            return false;
        }
        let Some((_, loaded, _, base_gid)) =
            raster::resolve_glyph_face(&self.font_data, family, glyph)
        else {
            return false;
        };
        base_gid != 0
            && (loaded.vert.lookup(base_gid).is_some()
                || (ruby
                    && loaded
                        .ruby
                        .lookup(base_gid)
                        .and_then(|r| loaded.vert.lookup(r))
                        .is_some()))
    }

    /// Draws a single grapheme cluster centered at `(center_x, center_y)` (supporting
    /// Japanese NFD kana composition, uncomposed/half-width dakuten, SVS/IVS variation
    /// selectors, native `GSUB vert`/`ruby` substitution, `sTypo`-derived em-box vertical
    /// centering, and baseline-aligned 90° clockwise rotation).
    pub fn draw_vertical_glyph_centered(
        &mut self,
        canvas: &mut GrayCanvas,
        spec: VerticalGlyphSpec<'_>,
    ) {
        let Some((glyph, mark)) = resolve_cluster_parts(spec.cluster) else {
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
        let is_placeholder = self.font_data.is_empty();
        let baseline_ratio = self.resolved_vertical_baseline_ratio(style.family, glyph);
        if let Some(ClusterMark::HalfwidthSpacing(m)) = mark {
            // Side-by-side layout assumes both glyphs use upright bearings and advance.
            let Some(g1) = self
                .get_glyph(raster::GlyphRequest {
                    family: style.family,
                    size_px: sz,
                    weight: style.weight,
                    glyph,
                    transform: raster::GlyphTransform::Upright,
                    ruby: style.ruby,
                })
                .cloned()
            else {
                return;
            };
            let mark_glyph = ResolvedGlyph {
                ch: m,
                variation_selector: None,
            };
            let Some(g2) = self.get_glyph(raster::GlyphRequest {
                family: style.family,
                size_px: sz,
                weight: style.weight,
                glyph: mark_glyph,
                transform: raster::GlyphTransform::Upright,
                ruby: style.ruby,
            }) else {
                return;
            };
            let total_w = g1.advance + g2.advance;
            let start_x = spec.center_x - total_w * 0.5;
            let baseline_y = spec.center_y + style.size_px * baseline_ratio;
            blit_glyph_at(
                canvas,
                &g1,
                start_x.round() as i32 + g1.left,
                baseline_y.round() as i32 - g1.top,
                style.fg_gray,
                None,
            );
            blit_glyph_at(
                canvas,
                g2,
                (start_x + g1.advance).round() as i32 + g2.left,
                baseline_y.round() as i32 - g2.top,
                style.fg_gray,
                None,
            );
            return;
        }
        if let Some(g) = self.get_glyph(raster::GlyphRequest {
            family: style.family,
            size_px: sz,
            weight: style.weight,
            glyph,
            transform,
            ruby: style.ruby,
        }) {
            let (dst_x, dst_y) = if transform == raster::GlyphTransform::Rotate90 {
                if !is_placeholder {
                    let x = spec.center_x + g.top as f32
                        - g.width as f32
                        - style.size_px * baseline_ratio;
                    let y = spec.center_y + g.left as f32 - g.advance * 0.5;
                    (x.round() as i32, y.round() as i32)
                } else {
                    (
                        (spec.center_x - g.width as f32 * 0.5).round() as i32,
                        (spec.center_y - g.height as f32 * 0.5).round() as i32,
                    )
                }
            } else {
                let baseline_y = spec.center_y + style.size_px * baseline_ratio;
                (
                    (spec.center_x - g.advance * 0.5).round() as i32 + g.left,
                    baseline_y.round() as i32 - g.top,
                )
            };
            blit_glyph_at(canvas, g, dst_x, dst_y, style.fg_gray, None);
        }
        if let Some(ClusterMark::CombiningDakuten(m)) = mark {
            let spacing = if m == '\u{3099}' { '゛' } else { '゜' };
            let mark_glyph = ResolvedGlyph {
                ch: spacing,
                variation_selector: None,
            };
            if let Some(mg) = self.get_glyph(raster::GlyphRequest {
                family: style.family,
                size_px: sz,
                weight: style.weight,
                glyph: mark_glyph,
                transform: raster::GlyphTransform::Upright,
                ruby: style.ruby,
            }) {
                let baseline_y = spec.center_y + style.size_px * baseline_ratio;
                let mark_dx = style.size_px * COMBINING_DAKUTEN_SHIFT_X_RATIO;
                blit_glyph_at(
                    canvas,
                    mg,
                    (spec.center_x - mg.advance * 0.5 + mark_dx).round() as i32 + mg.left,
                    baseline_y.round() as i32 - mg.top,
                    style.fg_gray,
                    None,
                );
            }
        }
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
