use swash::{tag_from_bytes, FontRef, TableProvider};

/// Default `(sTypoAscender + sTypoDescender) / (2 * upem)` ratio for standard
/// Japanese em-box fonts (`(880 + -120) / 2000 = 0.38`).
pub(super) const DEFAULT_VERTICAL_BASELINE_RATIO: f32 = 0.38;

fn read_be_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_be_i16(data: &[u8], offset: usize) -> Option<i16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(i16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_be_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Computes the em-box vertical midpoint offset below cell center (`baseline_y - center_y`)
/// in `font_size_px` units from `OS/2` `sTypoAscender`/`sTypoDescender`.
pub(super) fn vertical_baseline_ratio(font_ref: &FontRef<'_>) -> f32 {
    let Some(os2) = font_ref.table_by_tag(tag_from_bytes(b"OS/2")) else {
        return DEFAULT_VERTICAL_BASELINE_RATIO;
    };
    let (Some(typo_asc), Some(typo_desc)) = (read_be_i16(os2, 68), read_be_i16(os2, 70)) else {
        return DEFAULT_VERTICAL_BASELINE_RATIO;
    };
    let upem = font_ref.metrics(&[]).units_per_em;
    if upem == 0 {
        return DEFAULT_VERTICAL_BASELINE_RATIO;
    }
    let ratio = (f32::from(typo_asc) + f32::from(typo_desc)) / (2.0 * f32::from(upem));
    if ratio.is_finite() && (0.25..=0.50).contains(&ratio) {
        ratio
    } else {
        DEFAULT_VERTICAL_BASELINE_RATIO
    }
}

/// Pre-parsed OpenType `GSUB` single-substitution table for a feature tag (e.g.
/// `vert` or `ruby`), mapping `base_gid -> subst_gid`.
/// Sorted and deduplicated by `base_gid` for compact memory (~1.5 KiB per CJK font)
/// and O(log n) lookup on glyph-cache misses.
#[derive(Debug, Clone, Default)]
pub(super) struct SingleSubstTable {
    entries: Vec<(u16, u16)>,
}

impl SingleSubstTable {
    pub(super) fn parse_with_lang(font_ref: &FontRef<'_>, lang_tag: Option<[u8; 4]>) -> Self {
        Self::parse_feature_with_lang(font_ref, b"vert", lang_tag)
    }

    pub(super) fn parse_feature_with_lang(
        font_ref: &FontRef<'_>,
        feature_tag: &[u8; 4],
        lang_tag: Option<[u8; 4]>,
    ) -> Self {
        let Some(gsub) = font_ref.table_by_tag(tag_from_bytes(b"GSUB")) else {
            return Self::default();
        };
        Self::parse_bytes_feature_with_lang(gsub, feature_tag, lang_tag)
    }

    #[cfg(test)]
    pub(super) fn parse_bytes(gsub: &[u8]) -> Self {
        Self::parse_bytes_with_lang(gsub, None)
    }

    #[cfg(test)]
    pub(super) fn parse_bytes_with_lang(gsub: &[u8], lang_tag: Option<[u8; 4]>) -> Self {
        Self::parse_bytes_feature_with_lang(gsub, b"vert", lang_tag)
    }

    pub(super) fn parse_bytes_feature_with_lang(
        gsub: &[u8],
        feature_tag: &[u8; 4],
        lang_tag: Option<[u8; 4]>,
    ) -> Self {
        let Some(feature_list_off) = read_be_u16(gsub, 6).map(usize::from) else {
            return Self::default();
        };
        let Some(lookup_list_off) = read_be_u16(gsub, 8).map(usize::from) else {
            return Self::default();
        };
        let lookup_indices = match lang_tag {
            Some(tag) => {
                let by_lang = collect_feature_lookup_indices_for_lang(
                    gsub,
                    feature_list_off,
                    feature_tag,
                    tag,
                );
                if by_lang.is_empty() {
                    collect_feature_lookup_indices(gsub, feature_list_off, feature_tag)
                } else {
                    by_lang
                }
            }
            None => collect_feature_lookup_indices(gsub, feature_list_off, feature_tag),
        };
        if lookup_indices.is_empty() {
            return Self::default();
        }
        let Some(lookup_count) = read_be_u16(gsub, lookup_list_off).map(usize::from) else {
            return Self::default();
        };

        let mut entries = Vec::new();
        for lookup_idx in lookup_indices {
            let idx = usize::from(lookup_idx);
            if idx >= lookup_count {
                continue;
            }
            let Some(rec_off) = idx
                .checked_mul(2)
                .and_then(|d| lookup_list_off.checked_add(2)?.checked_add(d))
            else {
                continue;
            };
            let Some(rel_lookup_off) = read_be_u16(gsub, rec_off).map(usize::from) else {
                continue;
            };
            let Some(lookup_off) = lookup_list_off.checked_add(rel_lookup_off) else {
                continue;
            };
            parse_lookup(gsub, lookup_off, &mut entries);
        }

        // Stable sort preserves earlier lookup precedence when deduplicating.
        entries.sort_by_key(|&(base_gid, _)| base_gid);
        entries.dedup_by_key(|entry| entry.0);
        Self { entries }
    }

    pub(super) fn lookup(&self, gid: u16) -> Option<u16> {
        self.entries
            .binary_search_by_key(&gid, |&(base_gid, _)| base_gid)
            .ok()
            .map(|idx| self.entries[idx].1)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn find_script_table(gsub: &[u8], script_list_off: usize, target_tag: &[u8; 4]) -> Option<usize> {
    let script_count = read_be_u16(gsub, script_list_off).map(usize::from)?;
    let records_off = script_list_off.checked_add(2)?;
    for i in 0..script_count {
        let rec_off = i.checked_mul(6).and_then(|d| records_off.checked_add(d))?;
        let tag_end = rec_off.checked_add(4)?;
        let tag = gsub.get(rec_off..tag_end)?;
        if tag == target_tag {
            let rel_off = read_be_u16(gsub, tag_end).map(usize::from)?;
            return script_list_off.checked_add(rel_off);
        }
    }
    None
}

fn find_lang_sys_table(gsub: &[u8], script_off: usize, lang_tag: [u8; 4]) -> Option<usize> {
    let default_rel = read_be_u16(gsub, script_off).map(usize::from)?;
    let lang_count = script_off
        .checked_add(2)
        .and_then(|o| read_be_u16(gsub, o))
        .map(usize::from)?;
    let records_off = script_off.checked_add(4)?;
    for i in 0..lang_count {
        let rec_off = i.checked_mul(6).and_then(|d| records_off.checked_add(d))?;
        let tag_end = rec_off.checked_add(4)?;
        let tag = gsub.get(rec_off..tag_end)?;
        if tag == lang_tag {
            let rel_off = read_be_u16(gsub, tag_end).map(usize::from)?;
            return script_off.checked_add(rel_off);
        }
    }
    if default_rel != 0 {
        script_off.checked_add(default_rel)
    } else {
        None
    }
}

fn collect_lang_sys_feature_indices(gsub: &[u8], lang_sys_off: usize) -> Vec<u16> {
    let mut feat_indices = Vec::new();
    if let Some(req_idx) = lang_sys_off
        .checked_add(2)
        .and_then(|o| read_be_u16(gsub, o))
    {
        if req_idx != 0xFFFF {
            feat_indices.push(req_idx);
        }
    }
    let Some(feat_count) = lang_sys_off
        .checked_add(4)
        .and_then(|o| read_be_u16(gsub, o))
        .map(usize::from)
    else {
        return feat_indices;
    };
    let Some(arr_off) = lang_sys_off.checked_add(6) else {
        return feat_indices;
    };
    for i in 0..feat_count {
        let Some(item_off) = i.checked_mul(2).and_then(|d| arr_off.checked_add(d)) else {
            break;
        };
        let Some(feat_idx) = read_be_u16(gsub, item_off) else {
            break;
        };
        feat_indices.push(feat_idx);
    }
    feat_indices
}

fn push_feature_lookups(
    gsub: &[u8],
    feature_list_off: usize,
    tag_end: usize,
    indices: &mut Vec<u16>,
) {
    let Some(rel_feat_off) = read_be_u16(gsub, tag_end).map(usize::from) else {
        return;
    };
    let Some(feat_off) = feature_list_off.checked_add(rel_feat_off) else {
        return;
    };
    let Some(lookup_idx_count) = feat_off
        .checked_add(2)
        .and_then(|o| read_be_u16(gsub, o))
        .map(usize::from)
    else {
        return;
    };
    let Some(arr_off) = feat_off.checked_add(4) else {
        return;
    };
    for j in 0..lookup_idx_count {
        let Some(item_off) = j.checked_mul(2).and_then(|d| arr_off.checked_add(d)) else {
            break;
        };
        let Some(lookup_idx) = read_be_u16(gsub, item_off) else {
            break;
        };
        indices.push(lookup_idx);
    }
}

fn collect_feature_lookup_indices_for_lang(
    gsub: &[u8],
    feature_list_off: usize,
    feature_tag: &[u8; 4],
    lang_tag: [u8; 4],
) -> Vec<u16> {
    let Some(script_list_off) = read_be_u16(gsub, 4).map(usize::from) else {
        return Vec::new();
    };
    if script_list_off == 0 {
        return Vec::new();
    }
    let Some(feature_count) = read_be_u16(gsub, feature_list_off).map(usize::from) else {
        return Vec::new();
    };
    let Some(records_off) = feature_list_off.checked_add(2) else {
        return Vec::new();
    };
    for script_tag in [b"hani", b"kana", b"DFLT"] {
        let Some(script_off) = find_script_table(gsub, script_list_off, script_tag) else {
            continue;
        };
        let Some(lang_sys_off) = find_lang_sys_table(gsub, script_off, lang_tag) else {
            continue;
        };
        let feat_indices = collect_lang_sys_feature_indices(gsub, lang_sys_off);
        let mut indices = Vec::new();
        for feat_idx in feat_indices {
            let idx = usize::from(feat_idx);
            if idx >= feature_count {
                continue;
            }
            let Some(rec_off) = idx.checked_mul(6).and_then(|d| records_off.checked_add(d)) else {
                continue;
            };
            let Some(tag_end) = rec_off.checked_add(4) else {
                continue;
            };
            let Some(tag) = gsub.get(rec_off..tag_end) else {
                continue;
            };
            if tag == feature_tag {
                push_feature_lookups(gsub, feature_list_off, tag_end, &mut indices);
            }
        }
        if !indices.is_empty() {
            indices.sort_unstable();
            indices.dedup();
            return indices;
        }
    }
    Vec::new()
}

fn collect_feature_lookup_indices(
    gsub: &[u8],
    feature_list_off: usize,
    feature_tag: &[u8; 4],
) -> Vec<u16> {
    let Some(feature_count) = read_be_u16(gsub, feature_list_off).map(usize::from) else {
        return Vec::new();
    };
    let Some(records_off) = feature_list_off.checked_add(2) else {
        return Vec::new();
    };
    let mut indices = Vec::new();
    for i in 0..feature_count {
        let Some(rec_off) = i.checked_mul(6).and_then(|d| records_off.checked_add(d)) else {
            break;
        };
        let Some(tag_end) = rec_off.checked_add(4) else {
            break;
        };
        let Some(tag) = gsub.get(rec_off..tag_end) else {
            break;
        };
        if tag != feature_tag {
            continue;
        }
        push_feature_lookups(gsub, feature_list_off, tag_end, &mut indices);
    }
    indices.sort_unstable();
    indices.dedup();
    indices
}

fn parse_lookup(gsub: &[u8], lookup_off: usize, out: &mut Vec<(u16, u16)>) {
    let Some(lookup_type) = read_be_u16(gsub, lookup_off) else {
        return;
    };
    let Some(subtable_count) = lookup_off
        .checked_add(4)
        .and_then(|o| read_be_u16(gsub, o))
        .map(usize::from)
    else {
        return;
    };
    let Some(arr_off) = lookup_off.checked_add(6) else {
        return;
    };

    for i in 0..subtable_count {
        let Some(off_pos) = i.checked_mul(2).and_then(|d| arr_off.checked_add(d)) else {
            break;
        };
        let Some(rel_sub_off) = read_be_u16(gsub, off_pos).map(usize::from) else {
            break;
        };
        let Some(sub_off) = lookup_off.checked_add(rel_sub_off) else {
            continue;
        };
        let (actual_type, actual_off) = if lookup_type == 7 {
            let Some(format) = read_be_u16(gsub, sub_off) else {
                continue;
            };
            if format != 1 {
                continue;
            }
            let Some(ext_type) = sub_off.checked_add(2).and_then(|o| read_be_u16(gsub, o)) else {
                continue;
            };
            let Some(ext_off) = sub_off
                .checked_add(4)
                .and_then(|o| read_be_u32(gsub, o))
                .and_then(|v| usize::try_from(v).ok())
                .and_then(|d| sub_off.checked_add(d))
            else {
                continue;
            };
            (ext_type, ext_off)
        } else {
            (lookup_type, sub_off)
        };
        if actual_type == 1 {
            parse_single_subst(gsub, actual_off, out);
        }
    }
}

fn parse_single_subst(gsub: &[u8], sub_off: usize, out: &mut Vec<(u16, u16)>) {
    let Some(format) = read_be_u16(gsub, sub_off) else {
        return;
    };
    let Some(cov_rel_off) = sub_off
        .checked_add(2)
        .and_then(|o| read_be_u16(gsub, o))
        .map(usize::from)
    else {
        return;
    };
    let Some(cov_off) = sub_off.checked_add(cov_rel_off) else {
        return;
    };
    let Some(covered) = parse_coverage(gsub, cov_off) else {
        return;
    };

    match format {
        1 => {
            let Some(delta) = sub_off.checked_add(4).and_then(|o| read_be_i16(gsub, o)) else {
                return;
            };
            for base_gid in covered {
                out.push((base_gid, base_gid.wrapping_add(delta as u16)));
            }
        }
        2 => {
            let Some(glyph_count) = sub_off
                .checked_add(4)
                .and_then(|o| read_be_u16(gsub, o))
                .map(usize::from)
            else {
                return;
            };
            let Some(arr_off) = sub_off.checked_add(6) else {
                return;
            };
            let count = glyph_count.min(covered.len());
            for (i, &base_gid) in covered.iter().take(count).enumerate() {
                let Some(item_off) = i.checked_mul(2).and_then(|d| arr_off.checked_add(d)) else {
                    break;
                };
                let Some(sub_gid) = read_be_u16(gsub, item_off) else {
                    break;
                };
                out.push((base_gid, sub_gid));
            }
        }
        _ => {}
    }
}

fn parse_coverage(gsub: &[u8], cov_off: usize) -> Option<Vec<u16>> {
    let format = read_be_u16(gsub, cov_off)?;
    let count = usize::from(read_be_u16(gsub, cov_off.checked_add(2)?)?);
    let arr_off = cov_off.checked_add(4)?;
    match format {
        1 => {
            let bytes = count.checked_mul(2)?;
            let _ = gsub.get(arr_off..arr_off.checked_add(bytes)?)?;
            let mut gids = Vec::with_capacity(count);
            for i in 0..count {
                gids.push(read_be_u16(gsub, arr_off + i * 2)?);
            }
            Some(gids)
        }
        2 => {
            let bytes = count.checked_mul(6)?;
            let _ = gsub.get(arr_off..arr_off.checked_add(bytes)?)?;
            let mut gids = Vec::new();
            for i in 0..count {
                let rec = arr_off + i * 6;
                let start = read_be_u16(gsub, rec)?;
                let end = read_be_u16(gsub, rec + 2)?;
                if start > end {
                    return None;
                }
                gids.extend(start..=end);
            }
            Some(gids)
        }
        _ => None,
    }
}
