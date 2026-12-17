use crate::config::{clamp_font_weight, font_weight_variable_axis, WriterFontFamily};
use crate::render::canvas::{GrayCanvas, RectF};
use crate::sys_util::ByteBacking;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::Path;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;
use swash::{tag_from_bytes, FontRef, TableProvider};
use unicode_segmentation::UnicodeSegmentation;

const MAX_ADVANCE_CACHE_ENTRIES: usize = 16_384;
const MAX_BITMAP_CACHE_ENTRIES: usize = 4096;
const MAX_BITMAP_CACHE_BYTES: usize = 4 * 1024 * 1024;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AdvanceCacheKey {
    family: WriterFontFamily,
    size_px: u16,
    glyph: ResolvedGlyph,
}

struct LruEntry<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// An O(1) LRU whose indices remain stable until their entries are removed.
/// The head is the most recently used entry and the tail is the eviction candidate.
struct LruCache<K, V> {
    entries: Vec<Option<LruEntry<K, V>>>,
    indices: HashMap<K, usize>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Copy + Eq + Hash, V> LruCache<K, V> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity.min(1024)),
            indices: HashMap::with_capacity(capacity.min(1024)),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn len(&self) -> usize {
        self.indices.len()
    }

    fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    fn contains_key(&self, key: &K) -> bool {
        self.indices.contains_key(key)
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        let index = self.indices.get(key).copied()?;
        self.touch(index);
        self.entries[index].as_ref().map(|entry| &entry.value)
    }

    fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(index) = self.indices.get(&key).copied() {
            let old_value = {
                let entry = self.entries[index]
                    .as_mut()
                    .expect("LRU index must reference a live entry");
                std::mem::replace(&mut entry.value, value)
            };
            self.touch(index);
            return Some(old_value);
        }

        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = self.entries.len();
            self.entries.push(None);
            index
        };
        self.entries[index] = Some(LruEntry {
            key,
            value,
            prev: None,
            next: None,
        });
        let previous = self.indices.insert(key, index);
        debug_assert!(previous.is_none());
        self.link_front(index);
        None
    }

    fn remove(&mut self, key: &K) -> Option<(K, V)> {
        let index = self.indices.remove(key)?;
        self.unlink(index);
        let entry = self.entries[index]
            .take()
            .expect("LRU index must reference a live entry");
        self.free.push(index);
        Some((entry.key, entry.value))
    }

    fn remove_lru(&mut self) -> Option<(K, V)> {
        let key = self.entries[self.tail?]
            .as_ref()
            .expect("LRU tail must reference a live entry")
            .key;
        self.remove(&key)
    }

    fn touch(&mut self, index: usize) {
        if self.head == Some(index) {
            return;
        }
        self.unlink(index);
        self.link_front(index);
    }

    fn unlink(&mut self, index: usize) {
        let (prev, next) = {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            let links = (entry.prev, entry.next);
            entry.prev = None;
            entry.next = None;
            links
        };
        if let Some(prev) = prev {
            self.entries[prev]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .next = next;
        } else {
            self.head = next;
        }
        if let Some(next) = next {
            self.entries[next]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn link_front(&mut self, index: usize) {
        let old_head = self.head;
        {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            entry.prev = None;
            entry.next = old_head;
        }
        if let Some(old_head) = old_head {
            self.entries[old_head]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = Some(index);
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
    }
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

fn scaled_glyph_advance(font_ref: &FontRef<'_>, glyph: ResolvedGlyph, fsize: f32) -> f32 {
    scaled_glyph_id_advance(font_ref, map_glyph_id(font_ref, glyph), glyph.ch, fsize)
}

fn scaled_glyph_id_advance(font_ref: &FontRef<'_>, glyph_id: u16, ch: char, fsize: f32) -> f32 {
    let metrics = font_ref.metrics(&[]);
    let scale_factor = if metrics.units_per_em > 0 {
        fsize / metrics.units_per_em as f32
    } else {
        fsize / 1000.0
    };
    let advance = font_ref.glyph_metrics(&[]).advance_width(glyph_id) * scale_factor;
    if advance > 0.0 {
        advance
    } else if ch.is_whitespace() {
        fsize * 0.5
    } else {
        fsize
    }
}

/// Pure-Rust Japanese OpenType/TrueType font engine powered by `swash`.
/// Supports Variable Font `'wght'` axis (`NotoSerifJP-VF`, `NotoSansJP-VF`),
/// optical dilation for static fonts (`KleeOne-Regular`), 90° rotated vertical glyphs,
/// and an LRU-bounded raster cache for sub-millisecond E-Ink typing repaints.
pub struct SwashFontEngine {
    font_data: HashMap<WriterFontFamily, ByteBacking>,
    scale_ctx: ScaleContext,
    advance_cache: LruCache<AdvanceCacheKey, f32>,
    glyph_cache: LruCache<GlyphCacheKey, CachedGlyph>,
    glyph_cache_bitmap_bytes: usize,
}

impl SwashFontEngine {
    pub fn load_from_dir(fonts_dir: &Path) -> Self {
        let mut font_data = HashMap::new();
        for family in WriterFontFamily::ALL {
            let path = fonts_dir.join(family.asset_file());
            if let Ok(backing) = ByteBacking::mmap_file(&path) {
                eprintln!(
                    "[font] Loaded {} ({} KB)",
                    family.asset_file(),
                    backing.as_slice().len() / 1024
                );
                font_data.insert(family, backing);
            } else {
                eprintln!("[font] Warning: missing font {}", path.display());
            }
        }
        Self {
            font_data,
            scale_ctx: ScaleContext::new(),
            advance_cache: LruCache::with_capacity(MAX_ADVANCE_CACHE_ENTRIES),
            glyph_cache: LruCache::with_capacity(MAX_BITMAP_CACHE_ENTRIES),
            glyph_cache_bitmap_bytes: 0,
        }
    }

    pub fn empty() -> Self {
        // Zero-capacity caches: an empty engine must not preallocate the
        // 16k/4k-slot LRU tables that `load_from_dir` reserves. The caches
        // still grow on demand and evict at the same `MAX_*` limits.
        Self {
            font_data: HashMap::new(),
            scale_ctx: ScaleContext::new(),
            advance_cache: LruCache::with_capacity(0),
            glyph_cache: LruCache::with_capacity(0),
            glyph_cache_bitmap_bytes: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn cached_glyphs(&self) -> Vec<ResolvedGlyph> {
        self.glyph_cache
            .entries
            .iter()
            .filter_map(|entry| entry.as_ref().map(|entry| entry.key.glyph))
            .collect()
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
            let g = self.get_glyph(family, sz, weight, glyph, false);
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
        let Some(g) = self.get_glyph(family, sz, weight, glyph, rotate90) else {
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

    fn cached_advance(
        &mut self,
        family: WriterFontFamily,
        size_px: u16,
        glyph: ResolvedGlyph,
    ) -> f32 {
        let key = AdvanceCacheKey {
            family,
            size_px,
            glyph,
        };
        if let Some(&advance) = self.advance_cache.get(&key) {
            return advance;
        }

        let advance = self.compute_advance(family, size_px, glyph);
        if self.advance_cache.len() >= MAX_ADVANCE_CACHE_ENTRIES {
            self.advance_cache.remove_lru();
        }
        self.advance_cache.insert(key, advance);
        advance
    }

    fn compute_advance(&self, family: WriterFontFamily, size_px: u16, glyph: ResolvedGlyph) -> f32 {
        let resolved_family = if self.font_data.contains_key(&family) {
            family
        } else if let Some(&fallback) = self.font_data.keys().next() {
            fallback
        } else {
            return fallback_placeholder_advance(glyph.ch, size_px as f32);
        };
        let bytes = self.font_data[&resolved_family].as_slice();
        let Some(font_ref) = FontRef::from_index(bytes, 0) else {
            return fallback_placeholder_advance(glyph.ch, size_px as f32);
        };
        scaled_glyph_advance(&font_ref, glyph, size_px as f32)
    }

    fn cache_bitmap_glyph(&mut self, key: GlyphCacheKey, glyph: CachedGlyph) {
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
        let rasterized = self.rasterize_glyph(family, size_px, clamped_w, glyph, rotate90);
        self.cache_bitmap_glyph(key, rasterized);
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

        let bytes = self.font_data[&resolved_family].as_slice();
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

        let advance = scaled_glyph_id_advance(&font_ref, glyph_id, glyph.ch, fsize);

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
                advance,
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

fn fallback_placeholder_advance(ch: char, size_px: f32) -> f32 {
    if ch.is_whitespace() {
        return if ch == '\u{3000}' {
            size_px
        } else {
            size_px * 0.35
        };
    }
    let w = (size_px * if ch.is_ascii() { 0.55 } else { 0.85 })
        .round()
        .max(4.0) as usize;
    (w as f32) + 2.0
}

fn fallback_placeholder_glyph(ch: char, size_px: f32) -> CachedGlyph {
    if ch.is_whitespace() {
        return CachedGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            advance: fallback_placeholder_advance(ch, size_px),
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
        advance: fallback_placeholder_advance(ch, size_px),
        bitmap: bmp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_glyph_key(ch: char) -> GlyphCacheKey {
        GlyphCacheKey {
            family: WriterFontFamily::Mincho,
            size_px: 32,
            weight: 0,
            glyph: ResolvedGlyph {
                ch,
                variation_selector: None,
            },
            rotate90: false,
        }
    }

    fn test_cached_glyph(bitmap_len: usize) -> CachedGlyph {
        CachedGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            advance: 0.0,
            bitmap: vec![0; bitmap_len],
        }
    }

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
    fn measure_text_populates_advance_cache_without_rasterizing_bitmaps() {
        let mut fonts = SwashFontEngine::empty();
        let text = "Aあ \u{3000}";
        let expected = text.graphemes(true).fold(0.0f32, |total, cluster| {
            total
                + fallback_placeholder_glyph(resolve_glyph_cluster(cluster).unwrap().ch, 32.0)
                    .advance
        });

        let measured = fonts.measure_text(text, WriterFontFamily::Mincho, 32.0, 0);
        assert_eq!(measured.to_bits(), expected.to_bits());
        assert_eq!(fonts.advance_cache.len(), 4);
        assert_eq!(fonts.glyph_cache.len(), 0);
        assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);

        let measured_again = fonts.measure_text(text, WriterFontFamily::Mincho, 32.0, 3);
        assert_eq!(measured_again.to_bits(), expected.to_bits());
        assert_eq!(fonts.advance_cache.len(), 4);
        assert_eq!(fonts.glyph_cache.len(), 0);
        assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);

        let mut canvas = GrayCanvas::new(128, 64);
        let drawn = fonts.draw_text(
            &mut canvas,
            text,
            0.0,
            40.0,
            WriterFontFamily::Mincho,
            32.0,
            0,
            0,
            None,
        );
        assert_eq!(drawn.to_bits(), measured.to_bits());
        assert!(!fonts.glyph_cache.is_empty());
    }

    #[test]
    fn advance_cache_evicts_only_the_lru_entry_at_capacity() {
        let mut fonts = SwashFontEngine::empty();
        for index in 0..MAX_ADVANCE_CACHE_ENTRIES {
            let glyph = ResolvedGlyph {
                ch: char::from_u32(index as u32).unwrap(),
                variation_selector: None,
            };
            fonts.cached_advance(WriterFontFamily::Mincho, 32, glyph);
        }
        let retained = ResolvedGlyph {
            ch: '\0',
            variation_selector: None,
        };
        let evicted = ResolvedGlyph {
            ch: '\u{1}',
            variation_selector: None,
        };
        fonts.cached_advance(WriterFontFamily::Mincho, 32, retained);
        let newest = ResolvedGlyph {
            ch: char::from_u32(MAX_ADVANCE_CACHE_ENTRIES as u32).unwrap(),
            variation_selector: None,
        };
        fonts.cached_advance(WriterFontFamily::Mincho, 32, newest);

        let retained_key = AdvanceCacheKey {
            family: WriterFontFamily::Mincho,
            size_px: 32,
            glyph: retained,
        };
        let evicted_key = AdvanceCacheKey {
            glyph: evicted,
            ..retained_key
        };
        let newest_key = AdvanceCacheKey {
            glyph: newest,
            ..retained_key
        };
        assert_eq!(fonts.advance_cache.len(), MAX_ADVANCE_CACHE_ENTRIES);
        assert!(fonts.advance_cache.contains_key(&retained_key));
        assert!(!fonts.advance_cache.contains_key(&evicted_key));
        assert!(fonts.advance_cache.contains_key(&newest_key));
        assert_eq!(fonts.glyph_cache.len(), 0);
    }

    #[test]
    fn bitmap_cache_lru_evicts_oldest_entries_instead_of_clearing_all() {
        let mut fonts = SwashFontEngine::empty();
        let a = test_glyph_key('a');
        let b = test_glyph_key('b');
        let c = test_glyph_key('c');
        let half_budget = MAX_BITMAP_CACHE_BYTES / 2;

        fonts.cache_bitmap_glyph(a, test_cached_glyph(half_budget));
        fonts.cache_bitmap_glyph(b, test_cached_glyph(half_budget));
        assert_eq!(fonts.glyph_cache_bitmap_bytes, MAX_BITMAP_CACHE_BYTES);

        assert!(fonts.glyph_cache.get(&a).is_some());
        fonts.cache_bitmap_glyph(c, test_cached_glyph(half_budget));

        assert_eq!(fonts.glyph_cache.len(), 2);
        assert!(fonts.glyph_cache.contains_key(&a));
        assert!(!fonts.glyph_cache.contains_key(&b));
        assert!(fonts.glyph_cache.contains_key(&c));
        assert_eq!(fonts.glyph_cache_bitmap_bytes, MAX_BITMAP_CACHE_BYTES);

        let oversized = test_glyph_key('大');
        let oversized_len = MAX_BITMAP_CACHE_BYTES + 1;
        fonts.cache_bitmap_glyph(oversized, test_cached_glyph(oversized_len));
        assert_eq!(fonts.glyph_cache.len(), 1);
        assert!(fonts.glyph_cache.contains_key(&oversized));
        assert_eq!(fonts.glyph_cache_bitmap_bytes, oversized_len);

        let small = test_glyph_key('小');
        fonts.cache_bitmap_glyph(small, test_cached_glyph(1));
        assert_eq!(fonts.glyph_cache.len(), 1);
        assert!(!fonts.glyph_cache.contains_key(&oversized));
        assert!(fonts.glyph_cache.contains_key(&small));
        assert_eq!(fonts.glyph_cache_bitmap_bytes, 1);
    }

    #[test]
    fn bitmap_cache_enforces_entry_limit_without_clearing() {
        let mut fonts = SwashFontEngine::empty();
        for index in 0..=MAX_BITMAP_CACHE_ENTRIES {
            let ch = char::from_u32(index as u32).unwrap();
            fonts.cache_bitmap_glyph(test_glyph_key(ch), test_cached_glyph(0));
        }

        assert_eq!(fonts.glyph_cache.len(), MAX_BITMAP_CACHE_ENTRIES);
        assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);
        assert!(!fonts.glyph_cache.contains_key(&test_glyph_key('\0')));
        assert!(fonts.glyph_cache.contains_key(&test_glyph_key('\u{1}')));
        assert!(fonts.glyph_cache.contains_key(&test_glyph_key(
            char::from_u32(MAX_BITMAP_CACHE_ENTRIES as u32).unwrap()
        )));
    }

    #[test]
    fn empty_engine_does_not_preallocate_lru_caches() {
        let fonts = SwashFontEngine::empty();
        assert_eq!(fonts.advance_cache.entries.capacity(), 0);
        assert_eq!(fonts.advance_cache.indices.capacity(), 0);
        assert_eq!(fonts.glyph_cache.entries.capacity(), 0);
        assert_eq!(fonts.glyph_cache.indices.capacity(), 0);
        assert!(fonts.advance_cache.is_empty());
        assert!(fonts.glyph_cache.is_empty());
    }

    #[test]
    fn fallback_advance_is_bitwise_identical_to_placeholder_glyph() {
        for size_px in [10.0, 32.0, 220.0] {
            for ch in ['A', 'あ', ' ', '\u{3000}'] {
                assert_eq!(
                    fallback_placeholder_advance(ch, size_px).to_bits(),
                    fallback_placeholder_glyph(ch, size_px).advance.to_bits()
                );
            }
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

    #[test]
    fn real_swash_font_variable_weight_integration() {
        let require_real_assets = crate::sys_util::env_flag_enabled("MOMOJI_REQUIRE_REAL_ASSETS");
        let assets_root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
        let fonts_dir = assets_root.join("fonts");
        let serif_path = fonts_dir.join("NotoSerifJP-VF.ttf");
        if serif_path.is_file() {
            let mut fonts = SwashFontEngine::load_from_dir(&fonts_dir);
            let mut c_thin = GrayCanvas::new(128, 128);
            let mut c_bold = GrayCanvas::new(128, 128);
            fonts.draw_text(
                &mut c_thin,
                "漢",
                16.0,
                96.0,
                WriterFontFamily::Mincho,
                64.0,
                -2,
                0x00,
                None,
            );
            fonts.draw_text(
                &mut c_bold,
                "漢",
                16.0,
                96.0,
                WriterFontFamily::Mincho,
                64.0,
                4,
                0x00,
                None,
            );
            let ink_thin: u64 = c_thin.pixels.iter().map(|&p| (255 - p) as u64).sum();
            let ink_bold: u64 = c_bold.pixels.iter().map(|&p| (255 - p) as u64).sum();
            assert!(ink_thin > 0, "thin kanji glyph must render non-empty ink");
            assert!(
                ink_bold > ink_thin,
                "variable font weight +4 ({}) must be darker than -2 ({})",
                ink_bold,
                ink_thin
            );
        } else if require_real_assets {
            panic!(
                "MOMOJI_REQUIRE_REAL_ASSETS=1 requires {}; run `cargo run --release -p xtask -- prepare-assets` first",
                serif_path.display()
            );
        }
    }
}
