//! Zero-copy read-only `mmap` reader for optional `momoji_zhuyin.bin` (`MMZY` v1).
//!
//! Layout (all integers little-endian):
//! - Header (40 bytes): magic `MMZY`, version `1`, `syllable_bucket_count`,
//!   `syllable_kanji_count`, `skeleton_count`, `entry_count`, `string_blob_len`,
//!   `flags` (must be `0`), `reserved0` (must be `0`), `reserved1` (must be `0`).
//! - Section 1 (`syllable_bucket_count * 12` bytes), sorted by `key` ascending:
//!   `key: u32` (`(base << 3) | tone`), `kanji_start: u32`, `kanji_count: u32`.
//! - Section 2 (`syllable_kanji_count * 8` bytes):
//!   `kanji_cp: u32`, `weight: u16`, `reserved: u16`.
//! - Section 3 (`skeleton_count * 16` bytes), sorted by skeleton UTF-8 bytes asc:
//!   `skel_off: u32`, `skel_len: u32`, `entry_start: u32`, `entry_count: u32`.
//! - Section 4 (`entry_count * 20` bytes):
//!   `surface_off: u32`, `surface_len: u32`, `reading_off: u32`, `reading_len: u32`,
//!   `rank: u16`, `flags: u8` (`0x01` okurigana, `0x02` in_lexicon), `reserved: u8`.
//! - Section 5: UTF-8 string blob (`string_blob_len` bytes).

use super::syllable::{pack_syllable_key, ZhuyinSyllable};
use crate::assets::{AssetId, ZHUYIN_MAGIC, ZHUYIN_VERSION};
use crate::sys_util::ByteBacking;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;
use std::path::Path;

const HEADER_BYTES: usize = 40;
const BUCKET_STRIDE: usize = 12;
const KANJI_STRIDE: usize = 8;
const SKELETON_STRIDE: usize = 16;
const ENTRY_STRIDE: usize = 20;
const MAX_SEARCH_PROBES: usize = 8_192;
const MAX_PREFIX_EXTENDED_PER_BRANCH: usize = 4;
const TONE_RELAX_THRESHOLD: usize = 6;

pub const ZHUYIN_FLAG_HAS_OKURIGANA: u8 = 0x01;
pub const ZHUYIN_FLAG_IN_LEXICON: u8 = 0x02;

/// One ranked Japanese word hit returned by [`ZhuyinStore::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhuyinHit {
    pub surface: String,
    pub reading: String,
    pub has_okurigana: bool,
    pub in_lexicon: bool,
    pub tone_exact: bool,
    pub prefix_extended: bool,
    pub score: u32,
}

#[derive(Debug, Clone, Copy)]
struct BranchChar {
    ch: char,
    weight: u16,
    tone_mismatch: u8,
}

struct HitRank {
    tone_mismatches: usize,
    prefix_extended: bool,
    effective_rank: u32,
    has_okurigana: bool,
    in_lexicon: bool,
}

struct DfsCtx<'a> {
    store: &'a ZhuyinStore,
    branches: &'a [Vec<BranchChar>],
    max_results: usize,
    probes_left: usize,
    exact_hits: usize,
    hits: HashMap<(String, String), HitRank>,
}

/// Zero-copy `mmap`-backed reader for `momoji_zhuyin.bin` (`MMZY` v1).
pub struct ZhuyinStore {
    backing: ByteBacking,
    bucket_count: usize,
    kanji_count: usize,
    skeleton_count: usize,
    entry_count: usize,
    buckets_off: usize,
    kanji_off: usize,
    skeletons_off: usize,
    entries_off: usize,
    blob_off: usize,
    blob_len: usize,
}

impl ZhuyinStore {
    pub fn open(path: &Path) -> io::Result<Self> {
        let backing = ByteBacking::mmap_file(path)?;
        Self::from_backing(backing)
    }

    /// Opens the optional Zhuyin index under `base_dir`, returning `Ok(None)`
    /// only when absent while propagating format/IO errors.
    pub fn open_optional(base_dir: &Path) -> io::Result<Option<Self>> {
        let path = AssetId::ZhuyinIndex.path_under_base(base_dir);
        match Self::open(&path) {
            Ok(store) => Ok(Some(store)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    #[cfg(test)]
    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        Self::from_backing(ByteBacking::Owned(bytes))
    }

    pub fn syllable_bucket_count(&self) -> usize {
        self.bucket_count
    }

    pub fn skeleton_count(&self) -> usize {
        self.skeleton_count
    }

    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    fn from_backing(backing: ByteBacking) -> io::Result<Self> {
        let buf = backing.as_slice();
        if buf.len() < HEADER_BYTES || &buf[0..4] != ZHUYIN_MAGIC {
            return Err(invalid_data("invalid MMZY Zhuyin index header"));
        }
        let version = read_u32_le(buf, 4)?;
        if version != ZHUYIN_VERSION {
            return Err(invalid_data(format!("unsupported MMZY version {version}")));
        }
        let bucket_count = u32_to_safe_usize(read_u32_le(buf, 8)?, "syllable_bucket_count")?;
        let kanji_count = u32_to_safe_usize(read_u32_le(buf, 12)?, "syllable_kanji_count")?;
        let skeleton_count = u32_to_safe_usize(read_u32_le(buf, 16)?, "skeleton_count")?;
        let entry_count = u32_to_safe_usize(read_u32_le(buf, 20)?, "entry_count")?;
        let blob_len = u32_to_safe_usize(read_u32_le(buf, 24)?, "string_blob_len")?;
        let flags = read_u32_le(buf, 28)?;
        let reserved0 = read_u32_le(buf, 32)?;
        let reserved1 = read_u32_le(buf, 36)?;
        if flags != 0 || reserved0 != 0 || reserved1 != 0 {
            return Err(invalid_data("non-zero reserved MMZY header fields"));
        }
        if buf.len() > isize::MAX as usize {
            return Err(invalid_data("MMZY file exceeds addressable size"));
        }

        let buckets_off = HEADER_BYTES;
        let buckets_bytes = checked_mul(bucket_count, BUCKET_STRIDE, "syllable buckets")?;
        let kanji_off = checked_add(buckets_off, buckets_bytes, "kanji section")?;
        let kanji_bytes = checked_mul(kanji_count, KANJI_STRIDE, "syllable kanji")?;
        let skeletons_off = checked_add(kanji_off, kanji_bytes, "skeleton section")?;
        let skeletons_bytes = checked_mul(skeleton_count, SKELETON_STRIDE, "skeleton table")?;
        let entries_off = checked_add(skeletons_off, skeletons_bytes, "entry section")?;
        let entries_bytes = checked_mul(entry_count, ENTRY_STRIDE, "entry table")?;
        let blob_off = checked_add(entries_off, entries_bytes, "string blob")?;
        let expected_len = checked_add(blob_off, blob_len, "MMZY total length")?;
        if buf.len() < expected_len {
            return Err(invalid_data("truncated MMZY Zhuyin index"));
        }

        Ok(Self {
            backing,
            bucket_count,
            kanji_count,
            skeleton_count,
            entry_count,
            buckets_off,
            kanji_off,
            skeletons_off,
            entries_off,
            blob_off,
            blob_len,
        })
    }

    /// Searches for Japanese words whose kanji skeleton matches `query`
    /// syllables. Exact-tone matches run first; if fewer than 6 hits are found
    /// and any query syllable carried an explicit tone, a tone-relaxed pass
    /// appends penalized near-misses.
    pub fn search(&self, query: &[ZhuyinSyllable], max_results: usize) -> Vec<ZhuyinHit> {
        if query.is_empty() || max_results == 0 || self.skeleton_count == 0 {
            return Vec::new();
        }
        let mut hits: HashMap<(String, String), HitRank> = HashMap::new();
        let strict_branches = self.collect_branches(query, false);
        if strict_branches.iter().all(|b| !b.is_empty()) {
            let mut ctx = DfsCtx {
                store: self,
                branches: &strict_branches,
                max_results,
                probes_left: MAX_SEARCH_PROBES,
                exact_hits: 0,
                hits: std::mem::take(&mut hits),
            };
            let mut prefix = String::new();
            ctx.dfs(0, 0, self.skeleton_count, 0, 0, &mut prefix);
            hits = ctx.hits;
        }

        let has_explicit_tone = query.iter().any(|s| s.tone != 0);
        if hits.len() < TONE_RELAX_THRESHOLD && has_explicit_tone {
            let relaxed_branches = self.collect_branches(query, true);
            if relaxed_branches.iter().all(|b| !b.is_empty()) {
                let mut ctx = DfsCtx {
                    store: self,
                    branches: &relaxed_branches,
                    max_results,
                    probes_left: MAX_SEARCH_PROBES,
                    exact_hits: 0,
                    hits,
                };
                let mut prefix = String::new();
                ctx.dfs(0, 0, self.skeleton_count, 0, 0, &mut prefix);
                hits = ctx.hits;
            }
        }

        let mut out: Vec<ZhuyinHit> = hits
            .into_iter()
            .map(|((surface, reading), rank)| {
                let score = rank
                    .effective_rank
                    .saturating_add((rank.tone_mismatches as u32).saturating_mul(10_000))
                    .saturating_add(if rank.prefix_extended { 5_000 } else { 0 });
                ZhuyinHit {
                    surface,
                    reading,
                    has_okurigana: rank.has_okurigana,
                    in_lexicon: rank.in_lexicon,
                    tone_exact: rank.tone_mismatches == 0,
                    prefix_extended: rank.prefix_extended,
                    score,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.tone_exact
                .cmp(&a.tone_exact)
                .then_with(|| a.prefix_extended.cmp(&b.prefix_extended))
                .then_with(|| a.score.cmp(&b.score))
                .then_with(|| a.surface.cmp(&b.surface))
                .then_with(|| a.reading.cmp(&b.reading))
        });
        out.truncate(max_results);
        out
    }

    fn collect_branches(&self, query: &[ZhuyinSyllable], relax_tone: bool) -> Vec<Vec<BranchChar>> {
        query
            .iter()
            .map(|syl| self.candidates_for_syllable(*syl, relax_tone))
            .collect()
    }

    fn candidates_for_syllable(&self, syl: ZhuyinSyllable, relax_tone: bool) -> Vec<BranchChar> {
        let mut by_char: HashMap<char, (u16, u8)> = HashMap::new();
        let tones: &[u8] = if !relax_tone && syl.tone != 0 {
            std::slice::from_ref(&syl.tone)
        } else {
            &[1, 2, 3, 4, 5]
        };
        for &tone in tones {
            let key = pack_syllable_key(syl.base, tone);
            let mismatch = u8::from(syl.tone != 0 && tone != syl.tone);
            if let Some((start, count)) = self.find_bucket(key) {
                for idx in start..start.saturating_add(count).min(self.kanji_count) {
                    let Some((ch, weight)) = self.read_kanji_item(idx) else {
                        continue;
                    };
                    match by_char.get_mut(&ch) {
                        Some(existing) => {
                            if (mismatch, weight) < (existing.1, existing.0) {
                                *existing = (weight, mismatch);
                            }
                        }
                        None => {
                            by_char.insert(ch, (weight, mismatch));
                        }
                    }
                }
            }
        }
        let mut list: Vec<BranchChar> = by_char
            .into_iter()
            .map(|(ch, (weight, tone_mismatch))| BranchChar {
                ch,
                weight,
                tone_mismatch,
            })
            .collect();
        list.sort_by(|a, b| {
            a.tone_mismatch
                .cmp(&b.tone_mismatch)
                .then_with(|| a.weight.cmp(&b.weight))
                .then_with(|| a.ch.cmp(&b.ch))
        });
        list
    }

    fn find_bucket(&self, target_key: u32) -> Option<(usize, usize)> {
        let buf = self.backing.as_slice();
        let mut lo = 0usize;
        let mut hi = self.bucket_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let off = self
                .buckets_off
                .checked_add(mid.checked_mul(BUCKET_STRIDE)?)?;
            let key = read_u32_in(buf, off)?;
            match key.cmp(&target_key) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let start = read_u32_in(buf, off + 4)? as usize;
                    let count = read_u32_in(buf, off + 8)? as usize;
                    return Some((start, count));
                }
            }
        }
        None
    }

    fn read_kanji_item(&self, idx: usize) -> Option<(char, u16)> {
        let buf = self.backing.as_slice();
        let off = self.kanji_off.checked_add(idx.checked_mul(KANJI_STRIDE)?)?;
        let cp = read_u32_in(buf, off)?;
        let weight = read_u16_in(buf, off + 4)?;
        Some((char::from_u32(cp)?, weight))
    }

    fn skeleton_bytes(&self, idx: usize) -> Option<&[u8]> {
        if idx >= self.skeleton_count {
            return None;
        }
        let buf = self.backing.as_slice();
        let off = self
            .skeletons_off
            .checked_add(idx.checked_mul(SKELETON_STRIDE)?)?;
        let skel_off = read_u32_in(buf, off)? as usize;
        let skel_len = read_u32_in(buf, off + 4)? as usize;
        self.blob_slice(skel_off, skel_len)
    }

    fn skeleton_entries_span(&self, idx: usize) -> Option<(usize, usize)> {
        if idx >= self.skeleton_count {
            return None;
        }
        let buf = self.backing.as_slice();
        let off = self
            .skeletons_off
            .checked_add(idx.checked_mul(SKELETON_STRIDE)?)?;
        let start = read_u32_in(buf, off + 8)? as usize;
        let count = read_u32_in(buf, off + 12)? as usize;
        let end = start.checked_add(count)?.min(self.entry_count);
        Some((start.min(self.entry_count), end))
    }

    fn narrow_prefix(&self, lo: usize, hi: usize, prefix: &[u8]) -> (usize, usize) {
        let mut l = lo;
        let mut r = hi;
        while l < r {
            let mid = l + (r - l) / 2;
            match self.skeleton_bytes(mid) {
                Some(bytes) if bytes < prefix => l = mid + 1,
                _ => r = mid,
            }
        }
        let new_lo = l;
        let mut r2 = hi;
        while l < r2 {
            let mid = l + (r2 - l) / 2;
            match self.skeleton_bytes(mid) {
                Some(bytes) if bytes < prefix || bytes.starts_with(prefix) => l = mid + 1,
                _ => r2 = mid,
            }
        }
        (new_lo, l)
    }

    fn blob_slice(&self, rel_off: usize, len: usize) -> Option<&[u8]> {
        let end = rel_off.checked_add(len)?;
        if end > self.blob_len {
            return None;
        }
        let abs_start = self.blob_off.checked_add(rel_off)?;
        let abs_end = abs_start.checked_add(len)?;
        self.backing.as_slice().get(abs_start..abs_end)
    }

    fn blob_str(&self, rel_off: u32, len: u32) -> Option<&str> {
        let slice = self.blob_slice(rel_off as usize, len as usize)?;
        std::str::from_utf8(slice).ok()
    }

    fn read_entry(&self, idx: usize) -> Option<(&str, &str, u16, u8)> {
        if idx >= self.entry_count {
            return None;
        }
        let buf = self.backing.as_slice();
        let off = self
            .entries_off
            .checked_add(idx.checked_mul(ENTRY_STRIDE)?)?;
        let surface = self.blob_str(read_u32_in(buf, off)?, read_u32_in(buf, off + 4)?)?;
        let reading = self.blob_str(read_u32_in(buf, off + 8)?, read_u32_in(buf, off + 12)?)?;
        let rank = read_u16_in(buf, off + 16)?;
        let flags = *buf.get(off + 18)?;
        Some((surface, reading, rank, flags))
    }
}

impl DfsCtx<'_> {
    fn dfs(
        &mut self,
        depth: usize,
        lo: usize,
        hi: usize,
        mismatches: usize,
        weight_sum: u32,
        prefix: &mut String,
    ) {
        if lo >= hi || self.probes_left == 0 {
            return;
        }
        if depth == self.branches.len() {
            let pbytes = prefix.as_bytes();
            let mut ext_start = lo;
            if self.store.skeleton_bytes(lo) == Some(pbytes) {
                self.collect_skeleton(lo, mismatches, weight_sum, false);
                ext_start = lo + 1;
            }
            if self.exact_hits < self.max_results {
                let ext_end = hi.min(ext_start.saturating_add(MAX_PREFIX_EXTENDED_PER_BRANCH));
                for skel_idx in ext_start..ext_end {
                    self.collect_skeleton(skel_idx, mismatches, weight_sum, true);
                }
            }
            return;
        }

        let prev_len = prefix.len();
        for cand in &self.branches[depth] {
            if self.probes_left == 0 {
                break;
            }
            self.probes_left -= 1;
            prefix.push(cand.ch);
            let (nlo, nhi) = self.store.narrow_prefix(lo, hi, prefix.as_bytes());
            if nlo < nhi {
                self.dfs(
                    depth + 1,
                    nlo,
                    nhi,
                    mismatches.saturating_add(cand.tone_mismatch as usize),
                    weight_sum.saturating_add(cand.weight as u32),
                    prefix,
                );
            }
            prefix.truncate(prev_len);
        }
    }

    fn collect_skeleton(
        &mut self,
        skel_idx: usize,
        mismatches: usize,
        weight_sum: u32,
        prefix_extended: bool,
    ) {
        let Some((start, end)) = self.store.skeleton_entries_span(skel_idx) else {
            return;
        };
        let penalty = weight_sum.min(100);
        for entry_idx in start..end {
            let Some((surface, reading, rank, flags)) = self.store.read_entry(entry_idx) else {
                continue;
            };
            let effective_rank = (rank as u32).saturating_add(penalty);
            let has_okurigana = (flags & ZHUYIN_FLAG_HAS_OKURIGANA) != 0;
            let in_lexicon = (flags & ZHUYIN_FLAG_IN_LEXICON) != 0;
            let key = (surface.to_string(), reading.to_string());
            let new_tuple = (mismatches, prefix_extended, effective_rank);
            match self.hits.get_mut(&key) {
                Some(existing) => {
                    let old_tuple = (
                        existing.tone_mismatches,
                        existing.prefix_extended,
                        existing.effective_rank,
                    );
                    if new_tuple < old_tuple {
                        if !prefix_extended && existing.prefix_extended {
                            self.exact_hits += 1;
                        }
                        *existing = HitRank {
                            tone_mismatches: mismatches,
                            prefix_extended,
                            effective_rank,
                            has_okurigana,
                            in_lexicon,
                        };
                    }
                }
                None => {
                    if !prefix_extended {
                        self.exact_hits += 1;
                    }
                    self.hits.insert(
                        key,
                        HitRank {
                            tone_mismatches: mismatches,
                            prefix_extended,
                            effective_rank,
                            has_okurigana,
                            in_lexicon,
                        },
                    );
                }
            }
        }
    }
}

fn invalid_data(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn u32_to_safe_usize(val: u32, label: &str) -> io::Result<usize> {
    let out = usize::try_from(val).map_err(|_| invalid_data(format!("MMZY {label} overflow")))?;
    if out > isize::MAX as usize {
        return Err(invalid_data(format!("MMZY {label} exceeds isize::MAX")));
    }
    Ok(out)
}

fn checked_add(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_add(b)
        .filter(|&v| v <= isize::MAX as usize)
        .ok_or_else(|| invalid_data(format!("MMZY layout overflow at {label}")))
}

fn checked_mul(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_mul(b)
        .filter(|&v| v <= isize::MAX as usize)
        .ok_or_else(|| invalid_data(format!("MMZY layout overflow at {label}")))
}

fn read_u32_le(buf: &[u8], off: usize) -> io::Result<u32> {
    read_u32_in(buf, off).ok_or_else(|| invalid_data("truncated MMZY u32 field"))
}

fn read_u32_in(buf: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let slice = buf.get(off..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u16_in(buf: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let slice = buf.get(off..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}
