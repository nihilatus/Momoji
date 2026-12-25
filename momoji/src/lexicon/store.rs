use crate::assets::{AssetId, LEXICON_MAGIC, LEXICON_VERSION};
use crate::lexicon::model::{LexiconEntry, LexiconQuery, SynonymGroup};
use crate::sys_util::ByteBacking;
use std::cmp::Ordering;
use std::io;
use std::path::Path;

const HEADER_BYTES: usize = 32;
const ENTRY_STRIDE: usize = 36;
const READING_INDEX_STRIDE: usize = 4;
const SYNONYM_GROUP_STRIDE: usize = 16;
const SYNONYM_MEMBER_STRIDE: usize = 8;
const NO_SYNONYM_GROUP: u32 = u32::MAX;

/// Zero-copy read-only `mmap` reader for optional `momoji_lexicon.bin`
/// (`MMLX` v1).
///
/// Layout (all integers little-endian):
/// - Header (32 bytes): magic `MMLX`, version `1`, `entry_count`,
///   `synonym_group_count`, `synonym_member_count`, `string_blob_len`,
///   `flags` (must be `0`), `reserved` (must be `0`).
/// - Entry table (`entry_count * 36` bytes), sorted by `(headword, reading)`.
/// - Reading index (`entry_count * 4` bytes): `u32` entry indices sorted by
///   `(reading, headword)`.
/// - Synonym group table (`synonym_group_count * 16` bytes).
/// - Synonym member table (`synonym_member_count * 8` bytes).
/// - UTF-8 string blob (`string_blob_len` bytes).
pub struct LexiconStore {
    backing: ByteBacking,
    entry_count: usize,
    synonym_group_count: usize,
    synonym_member_count: usize,
    entries_off: usize,
    reading_index_off: usize,
    synonym_groups_off: usize,
    synonym_members_off: usize,
    string_blob_off: usize,
    string_blob_len: usize,
}

impl LexiconStore {
    pub fn open(path: &Path) -> io::Result<Self> {
        let backing = ByteBacking::mmap_file(path)?;
        Self::from_backing(backing)
    }

    /// Opens the optional lexicon asset under `base_dir`, returning `Ok(None)`
    /// when the file is absent while still propagating format/IO errors.
    pub fn open_optional(base_dir: &Path) -> io::Result<Option<Self>> {
        let path = AssetId::LexiconDict.path_under_base(base_dir);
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

    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    pub fn synonym_group_count(&self) -> usize {
        self.synonym_group_count
    }

    fn from_backing(backing: ByteBacking) -> io::Result<Self> {
        let buf = backing.as_slice();
        if buf.len() < HEADER_BYTES || &buf[0..4] != LEXICON_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid MMLX lexicon header",
            ));
        }
        let version = read_u32_le(buf, 4)?;
        if version != LEXICON_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported MMLX version {version}"),
            ));
        }
        let entry_count = u32_to_safe_usize(read_u32_le(buf, 8)?)?;
        let synonym_group_count = u32_to_safe_usize(read_u32_le(buf, 12)?)?;
        let synonym_member_count = u32_to_safe_usize(read_u32_le(buf, 16)?)?;
        let string_blob_len = u32_to_safe_usize(read_u32_le(buf, 20)?)?;
        let flags = read_u32_le(buf, 24)?;
        let reserved = read_u32_le(buf, 28)?;
        if flags != 0 || reserved != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported MMLX header flags={flags} reserved={reserved}"),
            ));
        }

        let entries_off = HEADER_BYTES;
        let entries_bytes = checked_layout_mul(entry_count, ENTRY_STRIDE)?;
        let reading_index_off = checked_layout_add(entries_off, entries_bytes)?;
        let reading_index_bytes = checked_layout_mul(entry_count, READING_INDEX_STRIDE)?;
        let synonym_groups_off = checked_layout_add(reading_index_off, reading_index_bytes)?;
        let synonym_groups_bytes = checked_layout_mul(synonym_group_count, SYNONYM_GROUP_STRIDE)?;
        let synonym_members_off = checked_layout_add(synonym_groups_off, synonym_groups_bytes)?;
        let synonym_members_bytes =
            checked_layout_mul(synonym_member_count, SYNONYM_MEMBER_STRIDE)?;
        let string_blob_off = checked_layout_add(synonym_members_off, synonym_members_bytes)?;
        let expected_len = checked_layout_add(string_blob_off, string_blob_len)?;
        if buf.len() < expected_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("truncated MMLX file: {} < {expected_len}", buf.len()),
            ));
        }

        Ok(Self {
            backing,
            entry_count,
            synonym_group_count,
            synonym_member_count,
            entries_off,
            reading_index_off,
            synonym_groups_off,
            synonym_members_off,
            string_blob_off,
            string_blob_len,
        })
    }

    fn blob_slice(&self, off: u32, len: u32) -> Option<&[u8]> {
        let off = usize::try_from(off).ok()?;
        let len = usize::try_from(len).ok()?;
        let rel_end = off.checked_add(len)?;
        if rel_end > self.string_blob_len {
            return None;
        }
        let abs_start = self.string_blob_off.checked_add(off)?;
        let abs_end = self.string_blob_off.checked_add(rel_end)?;
        self.backing.as_slice().get(abs_start..abs_end)
    }

    fn blob_str(&self, off: u32, len: u32) -> Option<&str> {
        let bytes = self.blob_slice(off, len)?;
        std::str::from_utf8(bytes).ok()
    }

    fn raw_entry_bytes(&self, entry_idx: usize) -> Option<&[u8]> {
        if entry_idx >= self.entry_count {
            return None;
        }
        let off = entry_idx
            .checked_mul(ENTRY_STRIDE)
            .and_then(|rel| self.entries_off.checked_add(rel))?;
        let end = off.checked_add(ENTRY_STRIDE)?;
        self.backing.as_slice().get(off..end)
    }

    fn entry_key_bytes(&self, entry_idx: usize) -> Option<(&[u8], &[u8])> {
        let rec = self.raw_entry_bytes(entry_idx)?;
        let headword = self.blob_slice(read_u32_in(rec, 0)?, read_u32_in(rec, 4)?)?;
        let reading = self.blob_slice(read_u32_in(rec, 8)?, read_u32_in(rec, 12)?)?;
        Some((headword, reading))
    }

    fn decode_entry(&self, entry_idx: usize) -> Option<LexiconEntry> {
        let rec = self.raw_entry_bytes(entry_idx)?;
        let headword = self.blob_str(read_u32_in(rec, 0)?, read_u32_in(rec, 4)?)?;
        let reading = self.blob_str(read_u32_in(rec, 8)?, read_u32_in(rec, 12)?)?;
        let brief_note = self.blob_str(read_u32_in(rec, 16)?, read_u32_in(rec, 20)?)?;
        let definition = self.blob_str(read_u32_in(rec, 24)?, read_u32_in(rec, 28)?)?;
        let raw_group = read_u32_in(rec, 32)?;
        let synonym_group_id = if raw_group == NO_SYNONYM_GROUP {
            None
        } else {
            let group_idx = usize::try_from(raw_group).ok()?;
            if group_idx >= self.synonym_group_count {
                return None;
            }
            Some(raw_group)
        };
        Some(LexiconEntry {
            headword: headword.to_string(),
            reading: reading.to_string(),
            brief_note: brief_note.to_string(),
            definition: definition.to_string(),
            synonym_group_id,
        })
    }

    fn reading_index_entry(&self, pos: usize) -> Option<usize> {
        if pos >= self.entry_count {
            return None;
        }
        let off = pos
            .checked_mul(READING_INDEX_STRIDE)
            .and_then(|rel| self.reading_index_off.checked_add(rel))?;
        let end = off.checked_add(READING_INDEX_STRIDE)?;
        let raw = self.backing.as_slice().get(off..end)?;
        let idx = usize::try_from(u32::from_le_bytes(raw.try_into().ok()?)).ok()?;
        (idx < self.entry_count).then_some(idx)
    }

    fn lower_bound_headword(&self, target: &[u8]) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.entry_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (headword, _) = self.entry_key_bytes(mid)?;
            if headword < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some(lo)
    }

    fn lower_bound_reading(&self, target: &[u8]) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.entry_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let entry_idx = self.reading_index_entry(mid)?;
            let (_, reading) = self.entry_key_bytes(entry_idx)?;
            if reading.cmp(target) == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some(lo)
    }

    fn decode_synonym_group(&self, group_id: u32) -> Option<SynonymGroup> {
        let group_idx = usize::try_from(group_id).ok()?;
        if group_idx >= self.synonym_group_count {
            return None;
        }
        let off = group_idx
            .checked_mul(SYNONYM_GROUP_STRIDE)
            .and_then(|rel| self.synonym_groups_off.checked_add(rel))?;
        let end = off.checked_add(SYNONYM_GROUP_STRIDE)?;
        let rec = self.backing.as_slice().get(off..end)?;
        let label = self.blob_str(read_u32_in(rec, 0)?, read_u32_in(rec, 4)?)?;
        let member_start = usize::try_from(read_u32_in(rec, 8)?).ok()?;
        let member_count = usize::try_from(read_u32_in(rec, 12)?).ok()?;
        let member_end = member_start.checked_add(member_count)?;
        if member_end > self.synonym_member_count {
            return None;
        }

        let mut members = Vec::with_capacity(member_count.min(256));
        for member_idx in member_start..member_end {
            let m_off = member_idx
                .checked_mul(SYNONYM_MEMBER_STRIDE)
                .and_then(|rel| self.synonym_members_off.checked_add(rel))?;
            let m_end = m_off.checked_add(SYNONYM_MEMBER_STRIDE)?;
            let m_rec = self.backing.as_slice().get(m_off..m_end)?;
            let member = self.blob_str(read_u32_in(m_rec, 0)?, read_u32_in(m_rec, 4)?)?;
            members.push(member.to_string());
        }

        Some(SynonymGroup {
            group_id,
            label: label.to_string(),
            members,
        })
    }
}

impl LexiconQuery for LexiconStore {
    fn lookup_brief_note(&self, reading: &str, surface: &str) -> Option<String> {
        if reading.is_empty() || surface.is_empty() || self.entry_count == 0 {
            return None;
        }
        let target_head = surface.as_bytes();
        let target_reading = reading.as_bytes();
        let mut idx = self.lower_bound_headword(target_head)?;
        while idx < self.entry_count {
            let (head, yomi) = self.entry_key_bytes(idx)?;
            if head != target_head {
                break;
            }
            if yomi == target_reading {
                let entry = self.decode_entry(idx)?;
                return (!entry.brief_note.trim().is_empty()).then_some(entry.brief_note);
            }
            idx += 1;
        }
        None
    }

    fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry> {
        if headword.is_empty() || self.entry_count == 0 {
            return Vec::new();
        }
        let target = headword.as_bytes();
        let Some(mut idx) = self.lower_bound_headword(target) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while idx < self.entry_count {
            let Some((head, _)) = self.entry_key_bytes(idx) else {
                break;
            };
            if head != target {
                break;
            }
            if let Some(entry) = self.decode_entry(idx) {
                out.push(entry);
            }
            idx += 1;
        }
        out
    }

    fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry> {
        if reading.is_empty() || self.entry_count == 0 {
            return Vec::new();
        }
        let target = reading.as_bytes();
        let Some(mut pos) = self.lower_bound_reading(target) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while pos < self.entry_count {
            let Some(entry_idx) = self.reading_index_entry(pos) else {
                break;
            };
            let Some((_, yomi)) = self.entry_key_bytes(entry_idx) else {
                break;
            };
            if yomi != target {
                break;
            }
            if let Some(entry) = self.decode_entry(entry_idx) {
                out.push(entry);
            }
            pos += 1;
        }
        out
    }

    fn lookup_synonyms(&self, headword: &str) -> Vec<SynonymGroup> {
        let mut groups = Vec::new();
        let mut seen_ids = Vec::new();
        for entry in self.lookup_entries(headword) {
            if let Some(group_id) = entry.synonym_group_id {
                if !seen_ids.contains(&group_id) {
                    if let Some(group) = self.decode_synonym_group(group_id) {
                        seen_ids.push(group_id);
                        groups.push(group);
                    }
                }
            }
        }
        groups
    }
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> io::Result<u32> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MMLX offset overflow"))?;
    let bytes = buf
        .get(off..end)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated MMLX header"))?;
    let arr: [u8; 4] = bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid MMLX integer width"))?;
    Ok(u32::from_le_bytes(arr))
}

#[inline]
fn read_u32_in(buf: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let arr: [u8; 4] = buf.get(off..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

fn u32_to_safe_usize_with_limit(value: u32, max_isize: usize) -> io::Result<usize> {
    let out = usize::try_from(value).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "MMLX length exceeds platform address space",
        )
    })?;
    if out > max_isize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MMLX length exceeds slice maximum",
        ));
    }
    Ok(out)
}

fn u32_to_safe_usize(value: u32) -> io::Result<usize> {
    u32_to_safe_usize_with_limit(value, isize::MAX as usize)
}

fn checked_layout_add(a: usize, b: usize) -> io::Result<usize> {
    let sum = a
        .checked_add(b)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MMLX layout overflow"))?;
    if sum > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MMLX layout exceeds slice maximum",
        ));
    }
    Ok(sum)
}

fn checked_layout_mul(a: usize, b: usize) -> io::Result<usize> {
    let prod = a
        .checked_mul(b)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MMLX layout overflow"))?;
    if prod > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MMLX layout exceeds slice maximum",
        ));
    }
    Ok(prod)
}

#[cfg(test)]
mod tests;
