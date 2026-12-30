use momoji::assets::{LEXICON_MAGIC, LEXICON_VERSION};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

const HEADER_BYTES: usize = 40;
const ENTRY_STRIDE: usize = 32;
const READING_INDEX_STRIDE: usize = 4;
const HEADWORD_SYN_STRIDE: usize = 12;
const SYNONYM_GROUP_STRIDE: usize = 24;
const SYNONYM_MEMBER_STRIDE: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledEntry {
    pub headword: String,
    pub reading: String,
    pub brief_note: String,
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CompiledMember {
    pub surface: String,
    pub reading: String,
    pub usage: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CompiledGroup {
    pub label: String,
    pub usage_notes: String,
    pub members: Vec<CompiledMember>,
}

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
        if u32::try_from(new_len).is_err() {
            return Err(overflow_err("string blob exceeds u32 max"));
        }
        self.blob.extend_from_slice(value.as_bytes());
        self.offsets.insert(value.to_string(), (off, len));
        Ok((off, len))
    }
}

fn overflow_err(label: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("MMLX v2 overflow: {label}"),
    )
}

fn checked_add(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_add(b).ok_or_else(|| overflow_err(label))
}

fn checked_mul(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_mul(b).ok_or_else(|| overflow_err(label))
}

pub fn build_mmlx_v2_bytes(
    entries: &[CompiledEntry],
    groups: &[CompiledGroup],
    links: &[(String, u32)],
) -> io::Result<Vec<u8>> {
    let mut sorted_entries: Vec<&CompiledEntry> = entries.iter().collect();
    // Stable sort preserves insertion order for duplicate (headword, reading) pairs.
    sorted_entries.sort_by(|a, b| {
        a.headword
            .as_bytes()
            .cmp(b.headword.as_bytes())
            .then_with(|| a.reading.as_bytes().cmp(b.reading.as_bytes()))
    });

    let mut reading_order: Vec<usize> = (0..sorted_entries.len()).collect();
    reading_order.sort_by(|&a, &b| {
        let ea = sorted_entries[a];
        let eb = sorted_entries[b];
        ea.reading
            .as_bytes()
            .cmp(eb.reading.as_bytes())
            .then_with(|| ea.headword.as_bytes().cmp(eb.headword.as_bytes()))
    });

    let group_count_u32 = u32::try_from(groups.len()).map_err(|_| overflow_err("group count"))?;
    let mut sorted_links: Vec<(&str, u32)> = Vec::with_capacity(links.len());
    for (headword, group_id) in links {
        if *group_id >= group_count_u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "headword synonym link group_id {group_id} out of range (count={group_count_u32})"
                ),
            ));
        }
        sorted_links.push((headword.as_str(), *group_id));
    }
    sorted_links.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.cmp(&b.1))
    });
    sorted_links.dedup();

    let mut interner = StringInterner::new();

    let mut encoded_entries: Vec<[u32; 8]> = Vec::with_capacity(sorted_entries.len());
    for entry in &sorted_entries {
        let (hw_off, hw_len) = interner.intern(&entry.headword)?;
        let (rd_off, rd_len) = interner.intern(&entry.reading)?;
        let (bn_off, bn_len) = interner.intern(&entry.brief_note)?;
        let (df_off, df_len) = interner.intern(&entry.definition)?;
        encoded_entries.push([
            hw_off, hw_len, rd_off, rd_len, bn_off, bn_len, df_off, df_len,
        ]);
    }

    let mut encoded_reading_idx: Vec<u32> = Vec::with_capacity(reading_order.len());
    for idx in reading_order {
        encoded_reading_idx.push(u32::try_from(idx).map_err(|_| overflow_err("reading index"))?);
    }

    let mut encoded_links: Vec<[u32; 3]> = Vec::with_capacity(sorted_links.len());
    for (headword, group_id) in sorted_links {
        let (hw_off, hw_len) = interner.intern(headword)?;
        encoded_links.push([hw_off, hw_len, group_id]);
    }

    let mut encoded_groups: Vec<[u32; 6]> = Vec::with_capacity(groups.len());
    let mut encoded_members: Vec<[u32; 6]> = Vec::new();
    for group in groups {
        let member_start =
            u32::try_from(encoded_members.len()).map_err(|_| overflow_err("member_start"))?;
        let member_count =
            u32::try_from(group.members.len()).map_err(|_| overflow_err("member_count"))?;
        let (lb_off, lb_len) = interner.intern(&group.label)?;
        let (un_off, un_len) = interner.intern(&group.usage_notes)?;
        encoded_groups.push([lb_off, lb_len, un_off, un_len, member_start, member_count]);
        for member in &group.members {
            let (sf_off, sf_len) = interner.intern(&member.surface)?;
            let (rd_off, rd_len) = interner.intern(&member.reading)?;
            let (us_off, us_len) = interner.intern(&member.usage)?;
            encoded_members.push([sf_off, sf_len, rd_off, rd_len, us_off, us_len]);
        }
    }

    let entry_count = u32::try_from(encoded_entries.len()).map_err(|_| overflow_err("entries"))?;
    let member_count =
        u32::try_from(encoded_members.len()).map_err(|_| overflow_err("synonym members"))?;
    let link_count =
        u32::try_from(encoded_links.len()).map_err(|_| overflow_err("headword syn links"))?;
    let blob_len = u32::try_from(interner.blob.len()).map_err(|_| overflow_err("string blob"))?;

    let mut total_size = HEADER_BYTES;
    total_size = checked_add(
        total_size,
        checked_mul(encoded_entries.len(), ENTRY_STRIDE, "entry table")?,
        "total size",
    )?;
    total_size = checked_add(
        total_size,
        checked_mul(
            encoded_reading_idx.len(),
            READING_INDEX_STRIDE,
            "reading index",
        )?,
        "total size",
    )?;
    total_size = checked_add(
        total_size,
        checked_mul(encoded_links.len(), HEADWORD_SYN_STRIDE, "headword syn")?,
        "total size",
    )?;
    total_size = checked_add(
        total_size,
        checked_mul(encoded_groups.len(), SYNONYM_GROUP_STRIDE, "group table")?,
        "total size",
    )?;
    total_size = checked_add(
        total_size,
        checked_mul(encoded_members.len(), SYNONYM_MEMBER_STRIDE, "member table")?,
        "total size",
    )?;
    total_size = checked_add(total_size, interner.blob.len(), "total size")?;

    let mut out = Vec::with_capacity(total_size);
    // 40-byte header
    out.extend_from_slice(LEXICON_MAGIC);
    out.extend_from_slice(&LEXICON_VERSION.to_le_bytes());
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&group_count_u32.to_le_bytes());
    out.extend_from_slice(&member_count.to_le_bytes());
    out.extend_from_slice(&link_count.to_le_bytes());
    out.extend_from_slice(&blob_len.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved0
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved1

    for rec in encoded_entries {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    for idx in encoded_reading_idx {
        out.extend_from_slice(&idx.to_le_bytes());
    }
    for rec in encoded_links {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    for rec in encoded_groups {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    for rec in encoded_members {
        for field in rec {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    out.extend_from_slice(&interner.blob);
    Ok(out)
}

pub fn write_mmlx_v2_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
