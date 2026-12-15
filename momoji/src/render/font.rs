use crate::config::{clamp_font_weight, font_weight_variable_axis, WriterFontFamily};
use crate::render::canvas::{GrayCanvas, RectF};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;
use swash::{tag_from_bytes, FontRef, TableProvider};
use unicode_segmentation::UnicodeSegmentation;

const MAX_GLYPH_CACHE_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResolvedGlyph {
    pub ch: char,
    pub variation_selector: Option<char>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    family: WriterFontFamily,
    size_px: u16,
    weight: i8,
    glyph: ResolvedGlyph,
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

/// Composes a Japanese base kana character with combining dakuten (`U+3099`)
/// or handakuten (`U+309A`) into its canonical NFC single-codepoint form.
pub fn compose_japanese_nfd_kana(base: char, mark: char) -> Option<char> {
    match mark {
        '\u{3099}' => match base {
            'う' => Some('ゔ'),
            'か' => Some('が'),
            'き' => Some('ぎ'),
            'く' => Some('ぐ'),
            'け' => Some('げ'),
            'こ' => Some('ご'),
            'さ' => Some('ざ'),
            'し' => Some('じ'),
            'す' => Some('ず'),
            'せ' => Some('ぜ'),
            'そ' => Some('ぞ'),
            'た' => Some('だ'),
            'ち' => Some('ぢ'),
            'つ' => Some('づ'),
            'て' => Some('で'),
            'と' => Some('ど'),
            'は' => Some('ば'),
            'ひ' => Some('び'),
            'ふ' => Some('ぶ'),
            'へ' => Some('べ'),
            'ほ' => Some('ぼ'),
            'ゝ' => Some('ゞ'),
            'ウ' => Some('ヴ'),
            'カ' => Some('ガ'),
            'キ' => Some('ギ'),
            'ク' => Some('グ'),
            'ケ' => Some('ゲ'),
            'コ' => Some('ゴ'),
            'サ' => Some('ザ'),
            'シ' => Some('ジ'),
            'ス' => Some('ズ'),
            'セ' => Some('ゼ'),
            'ソ' => Some('ゾ'),
            'タ' => Some('ダ'),
            'チ' => Some('ヂ'),
            'ツ' => Some('ヅ'),
            'テ' => Some('デ'),
            'ト' => Some('ド'),
            'ハ' => Some('バ'),
            'ヒ' => Some('ビ'),
            'フ' => Some('ブ'),
            'ヘ' => Some('ベ'),
            'ホ' => Some('ボ'),
            'ワ' => Some('ヷ'),
            'ヰ' => Some('ヸ'),
            'ヱ' => Some('ヹ'),
            'ヲ' => Some('ヺ'),
            'ヽ' => Some('ヾ'),
            _ => None,
        },
        '\u{309A}' => match base {
            'は' => Some('ぱ'),
            'ひ' => Some('ぴ'),
            'ふ' => Some('ぷ'),
            'へ' => Some('ぺ'),
            'ほ' => Some('ぽ'),
            'ハ' => Some('パ'),
            'ヒ' => Some('ピ'),
            'フ' => Some('プ'),
            'ヘ' => Some('ペ'),
            'ホ' => Some('ポ'),
            _ => None,
        },
        _ => None,
    }
}

fn is_variation_selector(ch: char) -> bool {
    let cp = ch as u32;
    (0xFE00..=0xFE0F).contains(&cp) || (0xE0100..=0xE01EF).contains(&cp)
}

pub fn resolve_glyph_cluster(cluster: &str) -> Option<ResolvedGlyph> {
    let mut chars = cluster.chars();
    let first = chars.next()?;
    let Some(second) = chars.next() else {
        return Some(ResolvedGlyph {
            ch: first,
            variation_selector: None,
        });
    };

    if let Some(composed) = compose_japanese_nfd_kana(first, second) {
        let variation_selector = chars.next().filter(|&ch| is_variation_selector(ch));
        return Some(ResolvedGlyph {
            ch: composed,
            variation_selector,
        });
    }

    if is_variation_selector(second) {
        return Some(ResolvedGlyph {
            ch: first,
            variation_selector: Some(second),
        });
    }

    Some(ResolvedGlyph {
        ch: first,
        variation_selector: None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmapVariant {
    UseDefault,
    NonDefault(u16),
}

fn read_be_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_be_u24(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(3)?)?;
    Some((u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]))
}

fn read_be_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn lookup_cmap_format14(
    cmap: &[u8],
    codepoint: u32,
    variation_selector: u32,
) -> Option<CmapVariant> {
    let num_tables = usize::from(read_be_u16(cmap, 2)?);
    let records_bytes = num_tables.checked_mul(8)?;
    let _records = cmap.get(4..4usize.checked_add(records_bytes)?)?;

    for idx in 0..num_tables {
        let rec_off = 4 + idx * 8;
        let subtable_off = usize::try_from(read_be_u32(cmap, rec_off + 4)?).ok()?;
        if read_be_u16(cmap, subtable_off) != Some(14) {
            continue;
        }
        let subtable_len = usize::try_from(read_be_u32(cmap, subtable_off + 2)?).ok()?;
        let subtable_end = subtable_off.checked_add(subtable_len)?;
        let subtable = cmap.get(subtable_off..subtable_end)?;
        if let Some(variant) = lookup_format14_subtable(subtable, codepoint, variation_selector) {
            return Some(variant);
        }
    }
    None
}

fn lookup_format14_subtable(
    subtable: &[u8],
    codepoint: u32,
    variation_selector: u32,
) -> Option<CmapVariant> {
    let num_selectors = usize::try_from(read_be_u32(subtable, 6)?).ok()?;
    let selectors_bytes = num_selectors.checked_mul(11)?;
    let selectors_end = 10usize.checked_add(selectors_bytes)?;
    let _selectors = subtable.get(10..selectors_end)?;

    let mut lo = 0usize;
    let mut hi = num_selectors;
    let mut default_off = 0usize;
    let mut non_default_off = 0usize;
    let mut found = false;

    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let rec = 10 + mid * 11;
        let vs = read_be_u24(subtable, rec)?;
        match variation_selector.cmp(&vs) {
            std::cmp::Ordering::Less => hi = mid,
            std::cmp::Ordering::Greater => lo = mid + 1,
            std::cmp::Ordering::Equal => {
                default_off = usize::try_from(read_be_u32(subtable, rec + 3)?).ok()?;
                non_default_off = usize::try_from(read_be_u32(subtable, rec + 7)?).ok()?;
                found = true;
                break;
            }
        }
    }
    if !found {
        return None;
    }

    if default_off != 0 {
        let range_count = usize::try_from(read_be_u32(subtable, default_off)?).ok()?;
        let ranges_start = default_off.checked_add(4)?;
        let ranges_bytes = range_count.checked_mul(4)?;
        let _ranges = subtable.get(ranges_start..ranges_start.checked_add(ranges_bytes)?)?;
        let mut lo = 0usize;
        let mut hi = range_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec = ranges_start + mid * 4;
            let start = read_be_u24(subtable, rec)?;
            let additional = u32::from(*subtable.get(rec + 3)?);
            let end = start.saturating_add(additional);
            if codepoint < start {
                hi = mid;
            } else if codepoint > end {
                lo = mid + 1;
            } else {
                return Some(CmapVariant::UseDefault);
            }
        }
    }

    if non_default_off != 0 {
        let map_count = usize::try_from(read_be_u32(subtable, non_default_off)?).ok()?;
        let maps_start = non_default_off.checked_add(4)?;
        let maps_bytes = map_count.checked_mul(5)?;
        let _maps = subtable.get(maps_start..maps_start.checked_add(maps_bytes)?)?;
        let mut lo = 0usize;
        let mut hi = map_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec = maps_start + mid * 5;
            let unicode_value = read_be_u24(subtable, rec)?;
            match codepoint.cmp(&unicode_value) {
                std::cmp::Ordering::Less => hi = mid,
                std::cmp::Ordering::Greater => lo = mid + 1,
                std::cmp::Ordering::Equal => {
                    return Some(CmapVariant::NonDefault(read_be_u16(subtable, rec + 3)?));
                }
            }
        }
    }

    None
}

fn map_glyph_id(font_ref: &FontRef<'_>, glyph: ResolvedGlyph) -> u16 {
    if let Some(vs) = glyph.variation_selector {
        if let Some(cmap) = font_ref.table_by_tag(tag_from_bytes(b"cmap")) {
            if let Some(CmapVariant::NonDefault(gid)) =
                lookup_cmap_format14(cmap, glyph.ch as u32, vs as u32)
            {
                if gid != 0 {
                    return gid;
                }
            }
        }
    }
    font_ref.charmap().map(glyph.ch)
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
                eprintln!(
                    "[font] Loaded {} ({} KB)",
                    family.asset_file(),
                    bytes.len() / 1024
                );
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

    #[cfg(test)]
    pub(crate) fn cached_glyphs(&self) -> Vec<ResolvedGlyph> {
        self.glyph_cache.keys().map(|k| k.glyph).collect()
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
        for cluster in text.graphemes(true) {
            let Some(glyph) = resolve_glyph_cluster(cluster) else {
                continue;
            };
            if let Some(g) = self.get_glyph(family, sz, weight, glyph, false) {
                total += g.advance;
            }
        }
        total
    }

    #[allow(clippy::too_many_arguments)]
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
        for cluster in text.graphemes(true) {
            let Some(glyph) = resolve_glyph_cluster(cluster) else {
                continue;
            };
            let g = self.get_glyph(family, sz, weight, glyph, false).cloned();
            if let Some(g) = g {
                if !g.bitmap.is_empty() {
                    let dst_x = pen_x.round() as i32 + g.left;
                    let dst_y = baseline_y.round() as i32 - g.top;
                    canvas.blit_alpha_bitmap(
                        &g.bitmap, g.width, g.height, dst_x, dst_y, fg_gray, clip,
                    );
                }
                pen_x += g.advance;
            }
        }
        pen_x - x
    }

    #[allow(clippy::too_many_arguments)]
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
        self.draw_text(
            canvas,
            text,
            x,
            baseline_y,
            family,
            size_px,
            weight,
            fg_gray,
            Some(rect),
        );
    }

    /// Draws a single grapheme cluster centered at `(center_x, center_y)` (supporting
    /// Japanese NFD kana composition, SVS/IVS variation selectors, and 90° clockwise rotation).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_vertical_glyph_centered(
        &mut self,
        canvas: &mut GrayCanvas,
        cluster: &str,
        center_x: f32,
        center_y: f32,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
        rotate90: bool,
        fg_gray: u8,
    ) {
        let Some(glyph) = resolve_glyph_cluster(cluster) else {
            return;
        };
        let sz = size_px.round().clamp(10.0, 220.0) as u16;
        let Some(g) = self.get_glyph(family, sz, weight, glyph, rotate90).cloned() else {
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
        glyph: ResolvedGlyph,
        rotate90: bool,
    ) -> Option<&CachedGlyph> {
        let clamped_w = clamp_font_weight(weight);
        let key = GlyphCacheKey {
            family,
            size_px,
            weight: clamped_w,
            glyph,
            rotate90,
        };
        if self.glyph_cache.contains_key(&key) {
            return self.glyph_cache.get(&key);
        }
        if self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES {
            self.glyph_cache.clear();
        }
        let rasterized = self.rasterize_glyph(family, size_px, clamped_w, glyph, rotate90);
        self.glyph_cache.insert(key, rasterized);
        self.glyph_cache.get(&key)
    }

    fn rasterize_glyph(
        &mut self,
        family: WriterFontFamily,
        size_px: u16,
        weight: i8,
        glyph: ResolvedGlyph,
        rotate90: bool,
    ) -> CachedGlyph {
        let resolved_family = if self.font_data.contains_key(&family) {
            family
        } else if let Some(&fallback) = self.font_data.keys().next() {
            fallback
        } else {
            return fallback_placeholder_glyph(glyph.ch, size_px as f32);
        };

        let bytes = &self.font_data[&resolved_family];
        let Some(font_ref) = FontRef::from_index(bytes, 0) else {
            return fallback_placeholder_glyph(glyph.ch, size_px as f32);
        };

        let glyph_id = map_glyph_id(&font_ref, glyph);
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
    let w = (size_px * if ch.is_ascii() { 0.55 } else { 0.85 })
        .round()
        .max(4.0) as usize;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u16(buf: &mut Vec<u8>, v: u16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    fn push_u24(buf: &mut Vec<u8>, v: u32) {
        let bytes = v.to_be_bytes();
        buf.extend_from_slice(&bytes[1..4]);
    }

    fn push_u32(buf: &mut Vec<u8>, v: u32) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    fn synthetic_cmap_format14() -> Vec<u8> {
        let mut subtable = Vec::new();
        push_u16(&mut subtable, 14); // format
        push_u32(&mut subtable, 0); // length placeholder
        push_u32(&mut subtable, 1); // numVarSelectorRecords

        // VarSelectorRecord for U+E0100: default_off placeholder, non_default_off placeholder
        push_u24(&mut subtable, 0xE0100);
        let default_off_pos = subtable.len();
        push_u32(&mut subtable, 0);
        let non_default_off_pos = subtable.len();
        push_u32(&mut subtable, 0);

        let default_off = subtable.len() as u32;
        push_u32(&mut subtable, 1); // numUnicodeValueRanges
        push_u24(&mut subtable, 0x845B); // '葛'
        subtable.push(2); // covers 0x845B..=0x845D

        let non_default_off = subtable.len() as u32;
        push_u32(&mut subtable, 1); // numUVSMappings
        push_u24(&mut subtable, 0x908A); // '邊'
        push_u16(&mut subtable, 4321); // variant glyph id

        let subtable_len = subtable.len() as u32;
        subtable[2..6].copy_from_slice(&subtable_len.to_be_bytes());
        subtable[default_off_pos..default_off_pos + 4].copy_from_slice(&default_off.to_be_bytes());
        subtable[non_default_off_pos..non_default_off_pos + 4]
            .copy_from_slice(&non_default_off.to_be_bytes());

        let mut cmap = Vec::new();
        push_u16(&mut cmap, 0); // version
        push_u16(&mut cmap, 1); // numTables
        push_u16(&mut cmap, 0); // platformID (Unicode)
        push_u16(&mut cmap, 5); // encodingID (UVS)
        push_u32(&mut cmap, 12); // subtableOffset
        cmap.extend_from_slice(&subtable);
        cmap
    }

    #[test]
    fn normalizes_japanese_nfd_dakuten_and_handakuten_kana() {
        let dakuten_cases = [
            ('う', 'ゔ'),
            ('か', 'が'),
            ('き', 'ぎ'),
            ('く', 'ぐ'),
            ('け', 'げ'),
            ('こ', 'ご'),
            ('さ', 'ざ'),
            ('し', 'じ'),
            ('す', 'ず'),
            ('せ', 'ぜ'),
            ('そ', 'ぞ'),
            ('た', 'だ'),
            ('ち', 'ぢ'),
            ('つ', 'づ'),
            ('て', 'で'),
            ('と', 'ど'),
            ('は', 'ば'),
            ('ひ', 'び'),
            ('ふ', 'ぶ'),
            ('へ', 'べ'),
            ('ほ', 'ぼ'),
            ('ゝ', 'ゞ'),
            ('ウ', 'ヴ'),
            ('カ', 'ガ'),
            ('キ', 'ギ'),
            ('ク', 'グ'),
            ('ケ', 'ゲ'),
            ('コ', 'ゴ'),
            ('サ', 'ザ'),
            ('シ', 'ジ'),
            ('ス', 'ズ'),
            ('セ', 'ゼ'),
            ('ソ', 'ゾ'),
            ('タ', 'ダ'),
            ('チ', 'ヂ'),
            ('ツ', 'ヅ'),
            ('テ', 'デ'),
            ('ト', 'ド'),
            ('ハ', 'バ'),
            ('ヒ', 'ビ'),
            ('フ', 'ブ'),
            ('ヘ', 'ベ'),
            ('ホ', 'ボ'),
            ('ワ', 'ヷ'),
            ('ヰ', 'ヸ'),
            ('ヱ', 'ヹ'),
            ('ヲ', 'ヺ'),
            ('ヽ', 'ヾ'),
        ];
        for (base, expected) in dakuten_cases {
            assert_eq!(compose_japanese_nfd_kana(base, '\u{3099}'), Some(expected));
            let nfd = format!("{}\u{3099}", base);
            assert_eq!(
                resolve_glyph_cluster(&nfd),
                Some(ResolvedGlyph {
                    ch: expected,
                    variation_selector: None,
                })
            );
        }

        let handakuten_cases = [
            ('は', 'ぱ'),
            ('ひ', 'ぴ'),
            ('ふ', 'ぷ'),
            ('へ', 'ぺ'),
            ('ほ', 'ぽ'),
            ('ハ', 'パ'),
            ('ヒ', 'ピ'),
            ('フ', 'プ'),
            ('ヘ', 'ペ'),
            ('ホ', 'ポ'),
        ];
        for (base, expected) in handakuten_cases {
            assert_eq!(compose_japanese_nfd_kana(base, '\u{309A}'), Some(expected));
            let nfd = format!("{}\u{309A}", base);
            assert_eq!(
                resolve_glyph_cluster(&nfd),
                Some(ResolvedGlyph {
                    ch: expected,
                    variation_selector: None,
                })
            );
        }

        // Non-composable base falls back cleanly to the base char.
        assert_eq!(
            resolve_glyph_cluster("あ\u{3099}"),
            Some(ResolvedGlyph {
                ch: 'あ',
                variation_selector: None,
            })
        );
        assert_eq!(resolve_glyph_cluster(""), None);
    }

    #[test]
    fn resolves_svs_and_ivs_clusters() {
        assert_eq!(
            resolve_glyph_cluster("葛\u{E0100}"),
            Some(ResolvedGlyph {
                ch: '葛',
                variation_selector: Some('\u{E0100}'),
            })
        );
        assert_eq!(
            resolve_glyph_cluster("葛\u{FE00}"),
            Some(ResolvedGlyph {
                ch: '葛',
                variation_selector: Some('\u{FE00}'),
            })
        );
        assert_eq!(
            resolve_glyph_cluster("か\u{3099}\u{FE00}"),
            Some(ResolvedGlyph {
                ch: 'が',
                variation_selector: Some('\u{FE00}'),
            })
        );
    }

    #[test]
    fn cmap_format14_lookup_handles_default_non_default_and_truncated_data() {
        let cmap = synthetic_cmap_format14();
        assert_eq!(
            lookup_cmap_format14(&cmap, 0x908A, 0xE0100),
            Some(CmapVariant::NonDefault(4321))
        );
        assert_eq!(
            lookup_cmap_format14(&cmap, 0x845B, 0xE0100),
            Some(CmapVariant::UseDefault)
        );
        assert_eq!(
            lookup_cmap_format14(&cmap, 0x845D, 0xE0100),
            Some(CmapVariant::UseDefault)
        );
        assert_eq!(lookup_cmap_format14(&cmap, 0x845E, 0xE0100), None);
        assert_eq!(lookup_cmap_format14(&cmap, 0x908A, 0xE0101), None);

        for truncate in 0..cmap.len() {
            assert_eq!(
                lookup_cmap_format14(&cmap[..truncate], 0x908A, 0xE0100),
                None
            );
        }
    }

    #[test]
    fn vertical_glyph_cache_stores_composed_nfd_kana_and_ivs() {
        let mut fonts = SwashFontEngine::empty();
        let mut canvas = GrayCanvas::new(128, 128);

        for cluster in ["か\u{3099}", "は\u{309A}", "ウ\u{3099}", "葛\u{E0100}"] {
            fonts.draw_vertical_glyph_centered(
                &mut canvas,
                cluster,
                64.0,
                64.0,
                WriterFontFamily::Mincho,
                32.0,
                0,
                false,
                0x00,
            );
        }

        let cached = fonts.cached_glyphs();
        for expected in [
            ResolvedGlyph {
                ch: 'が',
                variation_selector: None,
            },
            ResolvedGlyph {
                ch: 'ぱ',
                variation_selector: None,
            },
            ResolvedGlyph {
                ch: 'ヴ',
                variation_selector: None,
            },
            ResolvedGlyph {
                ch: '葛',
                variation_selector: Some('\u{E0100}'),
            },
        ] {
            assert!(cached.contains(&expected), "missing {:?}", expected);
        }
        for unexpected_base in ['か', 'は', 'ウ'] {
            assert!(!cached.contains(&ResolvedGlyph {
                ch: unexpected_base,
                variation_selector: None,
            }));
        }
    }
}
