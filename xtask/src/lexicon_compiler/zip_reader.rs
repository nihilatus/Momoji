use flate2::read::DeflateDecoder;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

const EOCD_SIG: &[u8; 4] = b"PK\x05\x06";
const CD_SIG: &[u8; 4] = b"PK\x01\x02";
const LOCAL_SIG: &[u8; 4] = b"PK\x03\x04";

const EOCD_MIN_LEN: usize = 22;
const EOCD_MAX_COMMENT_LEN: usize = 65_535;
const CD_MIN_LEN: usize = 46;
const LOCAL_MIN_LEN: usize = 30;

const COMPRESSION_STORED: u16 = 0;
const COMPRESSION_DEFLATE: u16 = 8;

struct ZipEntry {
    name: String,
    flags: u16,
    compression: u16,
    compressed_size: u32,
    uncompressed_size: u32,
    local_header_offset: u32,
}

pub struct ZipArchive {
    bytes: Vec<u8>,
    entries: Vec<ZipEntry>,
    index_by_name: HashMap<String, usize>,
}

impl ZipArchive {
    pub fn open(path: &Path) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        Self::from_bytes(bytes)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        let eocd_off = find_eocd(&bytes)?;
        let disk_num = read_u16_le(&bytes, eocd_off + 4)?;
        let cd_disk = read_u16_le(&bytes, eocd_off + 6)?;
        let entries_on_disk = read_u16_le(&bytes, eocd_off + 8)?;
        let total_entries = read_u16_le(&bytes, eocd_off + 10)?;
        let cd_size = read_u32_le(&bytes, eocd_off + 12)?;
        let cd_offset = read_u32_le(&bytes, eocd_off + 16)?;

        if entries_on_disk == u16::MAX
            || total_entries == u16::MAX
            || cd_size == u32::MAX
            || cd_offset == u32::MAX
        {
            return Err(invalid_data("ZIP64 archives are not supported"));
        }
        if disk_num != 0 || cd_disk != 0 || entries_on_disk != total_entries {
            return Err(invalid_data("multi-disk ZIP archives are not supported"));
        }

        let cd_start = u32_to_usize(cd_offset, "central directory offset")?;
        let cd_len = u32_to_usize(cd_size, "central directory size")?;
        let cd_end = checked_add(cd_start, cd_len, "central directory end")?;
        if cd_end > bytes.len() {
            return Err(invalid_data("central directory extends past end of file"));
        }

        let mut cursor = cd_start;
        let count = usize::from(total_entries);
        let mut entries = Vec::with_capacity(count);
        let mut index_by_name = HashMap::with_capacity(count);

        for _ in 0..count {
            let entry_end_min = checked_add(cursor, CD_MIN_LEN, "central directory header")?;
            if entry_end_min > cd_end {
                return Err(invalid_data("truncated central directory entry"));
            }
            if bytes.get(cursor..cursor + 4) != Some(CD_SIG.as_slice()) {
                return Err(invalid_data("invalid central directory signature"));
            }

            let flags = read_u16_le(&bytes, cursor + 8)?;
            let compression = read_u16_le(&bytes, cursor + 10)?;
            let compressed_size = read_u32_le(&bytes, cursor + 20)?;
            let uncompressed_size = read_u32_le(&bytes, cursor + 24)?;
            let name_len = usize::from(read_u16_le(&bytes, cursor + 28)?);
            let extra_len = usize::from(read_u16_le(&bytes, cursor + 30)?);
            let comment_len = usize::from(read_u16_le(&bytes, cursor + 32)?);
            let disk_start = read_u16_le(&bytes, cursor + 34)?;
            let local_header_offset = read_u32_le(&bytes, cursor + 42)?;

            if compressed_size == u32::MAX
                || uncompressed_size == u32::MAX
                || local_header_offset == u32::MAX
                || disk_start == u16::MAX
            {
                return Err(invalid_data("ZIP64 entries are not supported"));
            }

            let name_start = entry_end_min;
            let name_end = checked_add(name_start, name_len, "entry name end")?;
            let extra_end = checked_add(name_end, extra_len, "entry extra end")?;
            let next_cursor = checked_add(extra_end, comment_len, "entry comment end")?;
            if next_cursor > cd_end {
                return Err(invalid_data(
                    "central directory entry exceeds directory bounds",
                ));
            }

            let name_bytes = bytes
                .get(name_start..name_end)
                .ok_or_else(|| invalid_data("entry name out of bounds"))?;
            let name = std::str::from_utf8(name_bytes)
                .map_err(|_| invalid_data("ZIP entry name is not valid UTF-8"))?
                .to_string();

            let idx = entries.len();
            index_by_name.insert(name.clone(), idx);
            entries.push(ZipEntry {
                name,
                flags,
                compression,
                compressed_size,
                uncompressed_size,
                local_header_offset,
            });
            cursor = next_cursor;
        }

        Ok(Self {
            bytes,
            entries,
            index_by_name,
        })
    }

    #[cfg(test)]
    pub fn entry_names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }

    pub fn list_term_banks(&self) -> Vec<String> {
        let mut banks: Vec<(u64, String)> = Vec::new();
        for entry in &self.entries {
            if entry.name.starts_with("__MACOSX/") {
                continue;
            }
            let base = entry.name.rsplit('/').next().unwrap_or(&entry.name);
            if let Some(num) = parse_term_bank_number(base) {
                banks.push((num, entry.name.clone()));
            }
        }
        banks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        banks.into_iter().map(|(_, name)| name).collect()
    }

    pub fn read_entry(&self, name: &str) -> io::Result<Vec<u8>> {
        let &idx = self.index_by_name.get(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("ZIP entry not found: {name}"),
            )
        })?;
        let entry = &self.entries[idx];
        if entry.flags & 0x0001 != 0 {
            return Err(invalid_data("encrypted ZIP entries are not supported"));
        }

        let lh_off = u32_to_usize(entry.local_header_offset, "local header offset")?;
        let lh_end = checked_add(lh_off, LOCAL_MIN_LEN, "local header end")?;
        if lh_end > self.bytes.len() {
            return Err(invalid_data("truncated local file header"));
        }
        if self.bytes.get(lh_off..lh_off + 4) != Some(LOCAL_SIG.as_slice()) {
            return Err(invalid_data("invalid local file header signature"));
        }

        let local_name_len = usize::from(read_u16_le(&self.bytes, lh_off + 26)?);
        let local_extra_len = usize::from(read_u16_le(&self.bytes, lh_off + 28)?);
        let after_name = checked_add(lh_end, local_name_len, "local name end")?;
        let data_start = checked_add(after_name, local_extra_len, "entry data start")?;
        // Always trust Central Directory sizes so bit-3 data descriptors work seamlessly.
        let comp_len = u32_to_usize(entry.compressed_size, "compressed size")?;
        let expected_len = u32_to_usize(entry.uncompressed_size, "uncompressed size")?;
        let data_end = checked_add(data_start, comp_len, "entry data end")?;
        let payload = self
            .bytes
            .get(data_start..data_end)
            .ok_or_else(|| invalid_data("ZIP entry payload extends past end of file"))?;

        match entry.compression {
            COMPRESSION_STORED => {
                if comp_len != expected_len {
                    return Err(invalid_data("stored entry size mismatch"));
                }
                Ok(payload.to_vec())
            }
            COMPRESSION_DEFLATE => {
                let mut decoder = DeflateDecoder::new(payload);
                let mut out = Vec::with_capacity(expected_len.min(16 * 1024 * 1024));
                let cap = u64::from(entry.uncompressed_size).saturating_add(1);
                decoder.by_ref().take(cap).read_to_end(&mut out)?;
                if out.len() != expected_len {
                    return Err(invalid_data(format!(
                        "deflate size mismatch for {name}: got {} expected {expected_len}",
                        out.len()
                    )));
                }
                Ok(out)
            }
            method => Err(invalid_data(format!(
                "unsupported ZIP compression method {method} for {name}"
            ))),
        }
    }
}

fn find_eocd(bytes: &[u8]) -> io::Result<usize> {
    if bytes.len() < EOCD_MIN_LEN {
        return Err(invalid_data("ZIP file is shorter than EOCD record"));
    }
    let max_back = EOCD_MIN_LEN + EOCD_MAX_COMMENT_LEN;
    let search_start = bytes.len().saturating_sub(max_back);
    let mut pos = bytes.len() - EOCD_MIN_LEN;
    loop {
        if bytes.get(pos..pos + 4) == Some(EOCD_SIG.as_slice()) {
            let comment_len = usize::from(read_u16_le(bytes, pos + 20)?);
            if pos
                .checked_add(EOCD_MIN_LEN)
                .and_then(|base| base.checked_add(comment_len))
                == Some(bytes.len())
            {
                return Ok(pos);
            }
        }
        if pos == search_start {
            break;
        }
        pos -= 1;
    }
    Err(invalid_data("End of Central Directory record not found"))
}

fn parse_term_bank_number(file_name: &str) -> Option<u64> {
    let rest = file_name.strip_prefix("term_bank_")?;
    let digits = rest.strip_suffix(".json")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

fn invalid_data(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn checked_add(a: usize, b: usize, label: &str) -> io::Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| invalid_data(format!("ZIP offset overflow: {label}")))
}

fn u32_to_usize(value: u32, label: &str) -> io::Result<usize> {
    usize::try_from(value).map_err(|_| invalid_data(format!("ZIP {label} exceeds usize")))
}

fn read_u16_le(bytes: &[u8], off: usize) -> io::Result<u16> {
    let end = checked_add(off, 2, "u16 read")?;
    let slice = bytes
        .get(off..end)
        .ok_or_else(|| invalid_data("truncated ZIP u16 field"))?;
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| invalid_data("invalid ZIP u16 slice"))?;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32_le(bytes: &[u8], off: usize) -> io::Result<u32> {
    let end = checked_add(off, 4, "u32 read")?;
    let slice = bytes
        .get(off..end)
        .ok_or_else(|| invalid_data("truncated ZIP u32 field"))?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| invalid_data("invalid ZIP u32 slice"))?;
    Ok(u32::from_le_bytes(arr))
}
