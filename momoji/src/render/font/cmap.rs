use super::ResolvedGlyph;
use swash::{tag_from_bytes, FontRef, TableProvider};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CmapVariant {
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

pub(super) fn lookup_cmap_format14(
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

pub(super) fn map_glyph_id(font_ref: &FontRef<'_>, glyph: ResolvedGlyph) -> u16 {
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

pub(super) fn scaled_glyph_advance(
    font_ref: &FontRef<'_>,
    glyph: ResolvedGlyph,
    fsize: f32,
) -> f32 {
    scaled_glyph_id_advance(font_ref, map_glyph_id(font_ref, glyph), glyph.ch, fsize)
}

pub(super) fn scaled_glyph_id_advance(
    font_ref: &FontRef<'_>,
    glyph_id: u16,
    ch: char,
    fsize: f32,
) -> f32 {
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
