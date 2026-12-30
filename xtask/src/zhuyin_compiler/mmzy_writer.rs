//! Binary writer for `momoji_zhuyin.bin` (`MMZY` v1).

use super::corpus::CompiledSkeleton;
use momoji::assets::{ZHUYIN_MAGIC, ZHUYIN_VERSION};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

const HEADER_BYTES: usize = 40;
const BUCKET_STRIDE: usize = 12;
const KANJI_STRIDE: usize = 8;
const SKELETON_STRIDE: usize = 16;
const ENTRY_STRIDE: usize = 20;

struct StringInterner {
    blob: Vec<u8>,
    offsets: HashMap<String, (u32, u32)>,
}

impl StringInterner {
    fn new() -> Self {
        Self {
            blob: Vec::new(),
            offsets: HashMap::new(),
        }
    }

    fn intern(&mut self, value: &str) -> io::Result<(u32, u32)> {
        if value.is_empty() {
            return Ok((0, 0));
        }
        if let Some(&span) = self.offsets.get(value) {
            return Ok(span);
        }
        let off = u32::try_from(self.blob.len()).map_err(|_| overflow_err("string blob offset"))?;
        let len = u32::try_from(value.len()).map_err(|_| overflow_err("string length"))?;
        let new_len = self
            .blob
            .len()
            .checked_add(value.len())
            .ok_or_else(|| overflow_err("string blob size"))?;
        if u32::try_from(new_len).is_err() || new_len > isize::MAX as usize {
            return Err(overflow_err("string blob exceeds addressable limit"));
        }
        self.blob.extend_from_slice(value.as_bytes());
        self.offsets.insert(value.to_string(), (off, len));
        Ok((off, len))
    }
}

/// Serializes syllable buckets and compiled skeletons into `MMZY` v1 bytes
/// matching `momoji::lexicon::zhuyin::ZhuyinStore` byte-for-byte.
pub fn build_mmzy_v1_bytes(
    buckets: &[(u32, Vec<(char, u16)>)],
    skeletons: &[CompiledSkeleton],
) -> io::Result<Vec<u8>> {
    let mut sorted_buckets: Vec<&(u32, Vec<(char, u16)>)> = buckets.iter().collect();
    sorted_buckets.sort_by_key(|(key, _)| *key);
    for pair in sorted_buckets.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("duplicate MMZY syllable bucket key {}", pair[0].0),
            ));
        }
    }

    let mut sorted_skeletons: Vec<&CompiledSkeleton> = skeletons.iter().collect();
    sorted_skeletons.sort_by(|a, b| a.skeleton.as_bytes().cmp(b.skeleton.as_bytes()));
    for pair in sorted_skeletons.windows(2) {
        if pair[0].skeleton == pair[1].skeleton {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("duplicate MMZY skeleton '{}'", pair[0].skeleton),
            ));
        }
    }

    let mut sec1_buckets: Vec<[u32; 3]> = Vec::with_capacity(sorted_buckets.len());
    let mut sec2_kanji: Vec<(u32, u16)> = Vec::new();
    for bucket in &sorted_buckets {
        let key = bucket.0;
        let items = &bucket.1;
        let start = u32::try_from(sec2_kanji.len()).map_err(|_| overflow_err("kanji start"))?;
        let count = u32::try_from(items.len()).map_err(|_| overflow_err("kanji count"))?;
        sec1_buckets.push([key, start, count]);
        for &(ch, weight) in items {
            sec2_kanji.push((ch as u32, weight));
        }
    }

    let mut interner = StringInterner::new();
    let mut sec3_skeletons: Vec<[u32; 4]> = Vec::with_capacity(sorted_skeletons.len());
    let mut sec4_entries: Vec<([u32; 4], u16, u8)> = Vec::new();
    for skel in &sorted_skeletons {
        let (skel_off, skel_len) = interner.intern(&skel.skeleton)?;
        let entry_start =
            u32::try_from(sec4_entries.len()).map_err(|_| overflow_err("entry start"))?;
        let entry_count =
            u32::try_from(skel.entries.len()).map_err(|_| overflow_err("entry count"))?;
        sec3_skeletons.push([skel_off, skel_len, entry_start, entry_count]);
        for entry in &skel.entries {
            let (surf_off, surf_len) = interner.intern(&entry.surface)?;
            let (read_off, read_len) = interner.intern(&entry.reading)?;
            sec4_entries.push((
                [surf_off, surf_len, read_off, read_len],
                entry.rank,
                entry.flags,
            ));
        }
    }

    let bucket_count = u32::try_from(sec1_buckets.len()).map_err(|_| overflow_err("buckets"))?;
    let kanji_count = u32::try_from(sec2_kanji.len()).map_err(|_| overflow_err("kanji items"))?;
    let skeleton_count =
        u32::try_from(sec3_skeletons.len()).map_err(|_| overflow_err("skeletons"))?;
    let entry_count = u32::try_from(sec4_entries.len()).map_err(|_| overflow_err("entries"))?;
    let blob_len = u32::try_from(interner.blob.len()).map_err(|_| overflow_err("string blob"))?;

    let total_size = compute_total_size(
        sec1_buckets.len(),
        sec2_kanji.len(),
        sec3_skeletons.len(),
        sec4_entries.len(),
        interner.blob.len(),
    )?;

    let mut out = Vec::with_capacity(total_size);
    // 40-byte header
    out.extend_from_slice(ZHUYIN_MAGIC);
    out.extend_from_slice(&ZHUYIN_VERSION.to_le_bytes());
    out.extend_from_slice(&bucket_count.to_le_bytes());
    out.extend_from_slice(&kanji_count.to_le_bytes());
    out.extend_from_slice(&skeleton_count.to_le_bytes());
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&blob_len.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved0
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved1

    for rec in sec1_buckets {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    for (cp, weight) in sec2_kanji {
        out.extend_from_slice(&cp.to_le_bytes());
        out.extend_from_slice(&weight.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    for rec in sec3_skeletons {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    for (spans, rank, flags) in sec4_entries {
        for field in spans {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&rank.to_le_bytes());
        out.push(flags);
        out.push(0u8);
    }
    out.extend_from_slice(&interner.blob);
    Ok(out)
}

pub fn write_mmzy_v1_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid output path: {}", path.display()),
        )
    })?;
    let tmp_path = path.with_file_name(format!("{}.tmp", file_name.to_string_lossy()));
    let write_result = (|| -> io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn compute_total_size(
    buckets: usize,
    kanji: usize,
    skeletons: usize,
    entries: usize,
    blob_len: usize,
) -> io::Result<usize> {
    let mut total = HEADER_BYTES;
    total = checked_add(
        total,
        checked_mul(buckets, BUCKET_STRIDE, "syllable buckets")?,
        "total size",
    )?;
    total = checked_add(
        total,
        checked_mul(kanji, KANJI_STRIDE, "syllable kanji")?,
        "total size",
    )?;
    total = checked_add(
        total,
        checked_mul(skeletons, SKELETON_STRIDE, "skeleton table")?,
        "total size",
    )?;
    total = checked_add(
        total,
        checked_mul(entries, ENTRY_STRIDE, "entry table")?,
        "total size",
    )?;
    checked_add(total, blob_len, "total size")
}

fn overflow_err(label: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("MMZY v1 overflow: {label}"),
    )
}

fn checked_add(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_add(b)
        .filter(|&v| v <= isize::MAX as usize)
        .ok_or_else(|| overflow_err(label))
}

fn checked_mul(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_mul(b)
        .filter(|&v| v <= isize::MAX as usize)
        .ok_or_else(|| overflow_err(label))
}
