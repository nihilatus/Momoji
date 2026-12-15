#[cfg(unix)]
use std::fs::File;
use std::io;
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd};
use std::path::Path;
#[cfg(unix)]
use std::ptr::NonNull;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosRole {
    Content = 0,
    Functional = 1,
    Prefix = 2,
}

impl PosRole {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Functional,
            2 => Self::Prefix,
            _ => Self::Content,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictToken {
    pub yomi: String,
    pub surface: String,
    pub lid: usize,
    pub rid: usize,
    pub cost: i32,
    pub role: PosRole,
    pub comment: Option<String>,
}

pub trait KkcDictionary {
    fn pos_count(&self) -> usize;
    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken>;
    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
        per_reading_limit: usize,
    ) -> Vec<DictToken>;
    fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32;
    fn pos_role(&self, lid: usize) -> PosRole;
}

pub struct EmptyKkcDictionary;

impl KkcDictionary for EmptyKkcDictionary {
    fn pos_count(&self) -> usize {
        1
    }
    fn lookup_exact(&self, _yomi: &str, _max_results: usize) -> Vec<DictToken> {
        Vec::new()
    }
    fn lookup_common_prefixes(
        &self,
        _text: &str,
        _start_byte: usize,
        _max_chars: usize,
        _per_reading_limit: usize,
    ) -> Vec<DictToken> {
        Vec::new()
    }
    fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
        0
    }
    fn pos_role(&self, _lid: usize) -> PosRole {
        PosRole::Content
    }
}

fn validate_mmap_len(file_len: u64) -> io::Result<usize> {
    let len = usize::try_from(file_len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds platform address space",
        )
    })?;
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty file"));
    }
    if len > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds slice maximum",
        ));
    }
    Ok(len)
}

/// Backing storage that can either be a zero-copy `mmap` file mapping or an owned `Vec<u8>` (for tests).
pub enum ByteBacking {
    #[cfg(any(test, not(unix)))]
    Owned(Vec<u8>),
    #[cfg(unix)]
    Mmap { ptr: NonNull<u8>, len: usize },
}

// SAFETY: `ByteBacking::Mmap` maps a private read-only (`PROT_READ | MAP_PRIVATE`) region whose
// backing memory is never mutated through `ptr` and remains valid until `Drop` calls `munmap`.
unsafe impl Send for ByteBacking {}
// SAFETY: Concurrent readers only borrow `&[u8]` over an immutable read-only mapping (`PROT_READ`).
unsafe impl Sync for ByteBacking {}

impl ByteBacking {
    #[cfg(unix)]
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = validate_mmap_len(file.metadata()?.len())?;
        let fd = file.as_fd();
        // SAFETY: `fd` refers to a live open file, `len` is non-zero and validated within `isize::MAX`,
        // `MAP_PRIVATE | PROT_READ` requests a read-only mapping, and offset 0 is page-aligned.
        let raw_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd.as_raw_fd(),
                0,
            )
        };
        if raw_ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(raw_ptr.cast::<u8>()) else {
            // SAFETY: `raw_ptr` came from a successful `libc::mmap` call with length `len`.
            unsafe { libc::munmap(raw_ptr, len) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mmap returned null pointer",
            ));
        };
        Ok(ByteBacking::Mmap { ptr, len })
    }

    #[cfg(not(unix))]
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        let mut file = std::fs::File::open(path)?;
        let len = validate_mmap_len(file.metadata()?.len())?;
        let mut bytes = Vec::with_capacity(len);
        io::Read::read_to_end(&mut file, &mut bytes)?;
        validate_mmap_len(bytes.len() as u64)?;
        Ok(ByteBacking::Owned(bytes))
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(any(test, not(unix)))]
            ByteBacking::Owned(v) => v.as_slice(),
            #[cfg(unix)]
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` is non-null, points to a live read-only `mmap` of `*len` bytes
                // (validated <= `isize::MAX`), and is unmapped only in `Drop` after borrows end.
                unsafe { std::slice::from_raw_parts(ptr.as_ptr(), *len) }
            }
        }
    }
}

impl Drop for ByteBacking {
    fn drop(&mut self) {
        match self {
            #[cfg(any(test, not(unix)))]
            ByteBacking::Owned(_) => {}
            #[cfg(unix)]
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` and `*len` come directly from the matching `libc::mmap` call,
                // and `Drop` executes once when the `ByteBacking` is destroyed.
                unsafe {
                    libc::munmap(ptr.as_ptr().cast(), *len);
                }
            }
        }
    }
}

const HEADER_BYTES: usize = 32;
const TOKEN_STRIDE: usize = 12;
const DEFAULT_CONN_PENALTY: i32 = 4000;

/// Zero-copy `mmap`-backed reader for `momoji_mozc.bin` (`KDMD` v1)
/// and `momoji_conn.bin` (`KDCN` v1).
pub struct MozcMmapDictionary {
    dict: ByteBacking,
    conn: ByteBacking,
    reading_count: usize,
    total_tokens: usize,
    pos_count: usize,
    pos_roles_off: usize,
    yomi_offsets_off: usize,
    tok_offsets_off: usize,
    tokens_off: usize,
    yomi_blob_off: usize,
    yomi_blob_len: usize,
    surface_blob_off: usize,
    surface_blob_len: usize,
}

impl MozcMmapDictionary {
    pub fn open(dict_path: &Path, conn_path: &Path) -> io::Result<Self> {
        let dict = ByteBacking::mmap_file(dict_path)?;
        let conn = ByteBacking::mmap_file(conn_path)?;
        Self::from_backings(dict, conn)
    }

    #[cfg(test)]
    pub fn from_bytes(dict_bytes: Vec<u8>, conn_bytes: Vec<u8>) -> io::Result<Self> {
        Self::from_backings(
            ByteBacking::Owned(dict_bytes),
            ByteBacking::Owned(conn_bytes),
        )
    }

    fn from_backings(dict: ByteBacking, conn: ByteBacking) -> io::Result<Self> {
        let d = dict.as_slice();
        if d.len() < HEADER_BYTES || &d[0..4] != b"KDMD" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid KDMD dictionary header",
            ));
        }
        let version = read_u32_le(d, 4);
        if version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported KDMD version {}", version),
            ));
        }
        let reading_count = read_u32_le(d, 8) as usize;
        let total_tokens = read_u32_le(d, 12) as usize;
        let pos_count = read_u32_le(d, 16) as usize;
        let yomi_blob_len = read_u32_le(d, 20) as usize;
        let surface_blob_len = read_u32_le(d, 24) as usize;

        let aligned_pos = checked_layout_add(pos_count, 3)? & !3;
        let pos_roles_off = HEADER_BYTES;
        let offset_table_bytes = checked_layout_mul(checked_layout_add(reading_count, 1)?, 4)?;
        let yomi_offsets_off = checked_layout_add(pos_roles_off, aligned_pos)?;
        let tok_offsets_off = checked_layout_add(yomi_offsets_off, offset_table_bytes)?;
        let tokens_off = checked_layout_add(tok_offsets_off, offset_table_bytes)?;
        let token_bytes = checked_layout_mul(total_tokens, TOKEN_STRIDE)?;
        let yomi_blob_off = checked_layout_add(tokens_off, token_bytes)?;
        let surface_blob_off = checked_layout_add(yomi_blob_off, yomi_blob_len)?;
        let expected_dict_len = checked_layout_add(surface_blob_off, surface_blob_len)?;
        if d.len() < expected_dict_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("truncated KDMD file: {} < {}", d.len(), expected_dict_len),
            ));
        }

        let c = conn.as_slice();
        if c.len() < 8 || &c[0..4] != b"KDCN" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid KDCN connection matrix header",
            ));
        }
        let conn_pos_count = read_u32_le(c, 4) as usize;
        let conn_cells = checked_layout_mul(conn_pos_count, conn_pos_count)?;
        let expected_conn_len = checked_layout_add(8, checked_layout_mul(conn_cells, 2)?)?;
        if conn_pos_count != pos_count || c.len() < expected_conn_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "KDCN mismatch/truncated: pos={} (expected {}), len={} (expected {})",
                    conn_pos_count,
                    pos_count,
                    c.len(),
                    expected_conn_len
                ),
            ));
        }

        Ok(Self {
            dict,
            conn,
            reading_count,
            total_tokens,
            pos_count,
            pos_roles_off,
            yomi_offsets_off,
            tok_offsets_off,
            tokens_off,
            yomi_blob_off,
            yomi_blob_len,
            surface_blob_off,
            surface_blob_len,
        })
    }

    fn yomi_slice(&self, idx: usize) -> Option<&[u8]> {
        if idx >= self.reading_count {
            return None;
        }
        let d = self.dict.as_slice();
        let start_off = self.yomi_offsets_off.checked_add(idx.checked_mul(4)?)?;
        let end_off = start_off.checked_add(4)?;
        let start = read_u32_le_checked(d, start_off)? as usize;
        let end = read_u32_le_checked(d, end_off)? as usize;
        if start > end || end > self.yomi_blob_len {
            return None;
        }
        let start = self.yomi_blob_off.checked_add(start)?;
        let end = self.yomi_blob_off.checked_add(end)?;
        d.get(start..end)
    }

    fn find_reading_index(&self, target: &[u8]) -> Option<usize> {
        if self.reading_count == 0 {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = self.reading_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let yomi = self.yomi_slice(mid)?;
            match yomi.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    fn read_tokens_at(
        &self,
        reading_idx: usize,
        yomi: &str,
        limit: usize,
        out: &mut Vec<DictToken>,
    ) {
        if reading_idx >= self.reading_count || limit == 0 {
            return;
        }
        let d = self.dict.as_slice();
        let start_off = match reading_idx
            .checked_mul(4)
            .and_then(|offset| self.tok_offsets_off.checked_add(offset))
        {
            Some(offset) => offset,
            None => return,
        };
        let end_off = match start_off.checked_add(4) {
            Some(offset) => offset,
            None => return,
        };
        let (Some(tok_start), Some(tok_end)) = (
            read_u32_le_checked(d, start_off).map(|offset| offset as usize),
            read_u32_le_checked(d, end_off).map(|offset| offset as usize),
        ) else {
            return;
        };
        if tok_start > tok_end || tok_end > self.total_tokens {
            return;
        }
        let count = (tok_end - tok_start).min(limit);

        for k in 0..count {
            let Some(base) = tok_start
                .checked_add(k)
                .and_then(|index| index.checked_mul(TOKEN_STRIDE))
                .and_then(|offset| self.tokens_off.checked_add(offset))
            else {
                return;
            };
            let Some(token) = base
                .checked_add(TOKEN_STRIDE)
                .and_then(|end| d.get(base..end))
            else {
                return;
            };
            let surface_ref = read_i32_le(token, 0);
            let lid = read_u16_le(token, 4) as usize;
            let rid = read_u16_le(token, 6) as usize;
            let cost = read_i16_le(token, 8) as i32;

            let surface = if surface_ref < 0 {
                yomi.to_string()
            } else {
                let s_off = surface_ref as usize;
                let parsed_surface = s_off
                    .checked_add(2)
                    .filter(|header_end| *header_end <= self.surface_blob_len)
                    .and_then(|_| self.surface_blob_off.checked_add(s_off))
                    .and_then(|header_start| {
                        header_start
                            .checked_add(2)
                            .and_then(|header_end| d.get(header_start..header_end))
                    })
                    .and_then(|header| {
                        let s_len = read_u16_le(header, 0) as usize;
                        let start = self.surface_blob_off.checked_add(s_off)?.checked_add(2)?;
                        let end = start.checked_add(s_len)?;
                        let blob_end = self.surface_blob_off.checked_add(self.surface_blob_len)?;
                        if end > blob_end {
                            return None;
                        }
                        Some(String::from_utf8_lossy(d.get(start..end)?).into_owned())
                    });
                parsed_surface.unwrap_or_else(|| yomi.to_string())
            };

            out.push(DictToken {
                yomi: yomi.to_string(),
                surface,
                lid,
                rid,
                cost,
                role: self.pos_role(lid),
                comment: None,
            });
        }
    }
}

impl KkcDictionary for MozcMmapDictionary {
    fn pos_count(&self) -> usize {
        self.pos_count
    }

    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
        if yomi.is_empty() || max_results == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(idx) = self.find_reading_index(yomi.as_bytes()) {
            self.read_tokens_at(idx, yomi, max_results, &mut out);
        }
        out
    }

    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
        per_reading_limit: usize,
    ) -> Vec<DictToken> {
        if start_byte >= text.len() || !text.is_char_boundary(start_byte) {
            return Vec::new();
        }
        let tail = &text[start_byte..];
        let mut out = Vec::new();
        let mut char_count = 0usize;
        for (rel_idx, ch) in tail.char_indices() {
            let end = rel_idx + ch.len_utf8();
            char_count += 1;
            if char_count > max_chars {
                break;
            }
            let sub = &tail[..end];
            if let Some(idx) = self.find_reading_index(sub.as_bytes()) {
                self.read_tokens_at(idx, sub, per_reading_limit, &mut out);
            }
        }
        out
    }

    fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32 {
        if prev_rid >= self.pos_count || next_lid >= self.pos_count {
            return DEFAULT_CONN_PENALTY;
        }
        let cell = prev_rid * self.pos_count + next_lid;
        read_i16_le(self.conn.as_slice(), 8 + cell * 2) as i32
    }

    fn pos_role(&self, lid: usize) -> PosRole {
        if lid >= self.pos_count {
            return PosRole::Content;
        }
        PosRole::from_code(self.dict.as_slice()[self.pos_roles_off + lid])
    }
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
fn read_i16_le(buf: &[u8], off: usize) -> i16 {
    i16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_i32_le(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_u32_le_checked(buf: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    Some(u32::from_le_bytes(buf.get(off..end)?.try_into().ok()?))
}

fn checked_layout_add(a: usize, b: usize) -> io::Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "KDMD/KDCN layout overflow"))
}

fn checked_layout_mul(a: usize, b: usize) -> io::Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "KDMD/KDCN layout overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictionary_bytes() -> (Vec<u8>, Vec<u8>) {
        let mut dict = vec![0; HEADER_BYTES];
        dict[0..4].copy_from_slice(b"KDMD");
        dict[4..8].copy_from_slice(&1u32.to_le_bytes());
        dict[8..12].copy_from_slice(&1u32.to_le_bytes());
        dict[12..16].copy_from_slice(&1u32.to_le_bytes());
        dict[16..20].copy_from_slice(&1u32.to_le_bytes());
        dict[20..24].copy_from_slice(&1u32.to_le_bytes());

        dict.extend_from_slice(&[0; 4]);
        dict.extend_from_slice(&0u32.to_le_bytes());
        dict.extend_from_slice(&1u32.to_le_bytes());
        dict.extend_from_slice(&0u32.to_le_bytes());
        dict.extend_from_slice(&1u32.to_le_bytes());
        dict.extend_from_slice(&(-1i32).to_le_bytes());
        dict.extend_from_slice(&[0; TOKEN_STRIDE - 4]);
        dict.push(b'a');

        let mut conn = b"KDCN".to_vec();
        conn.extend_from_slice(&1u32.to_le_bytes());
        conn.extend_from_slice(&[0; 2]);
        (dict, conn)
    }

    #[test]
    fn rejects_layout_arithmetic_overflow() {
        assert!(checked_layout_add(usize::MAX, 1).is_err());
        assert!(checked_layout_mul(usize::MAX, 2).is_err());
    }

    #[test]
    fn rejects_reading_count_that_overflows_layout() {
        let mut dict = vec![0; HEADER_BYTES];
        dict[0..4].copy_from_slice(b"KDMD");
        dict[4..8].copy_from_slice(&1u32.to_le_bytes());
        dict[8..12].copy_from_slice(&u32::MAX.to_le_bytes());

        let mut conn = b"KDCN".to_vec();
        conn.extend_from_slice(&0u32.to_le_bytes());
        assert!(MozcMmapDictionary::from_bytes(dict, conn).is_err());
    }

    #[test]
    fn valid_offsets_still_return_the_token() {
        let (dict, conn) = dictionary_bytes();
        let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();

        let tokens = dictionary.lookup_exact("a", 1);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].surface, "a");
    }

    #[test]
    fn malformed_yomi_offsets_do_not_panic_or_match() {
        let (mut dict, conn) = dictionary_bytes();
        dict[36..40].copy_from_slice(&2u32.to_le_bytes());
        dict[40..44].copy_from_slice(&1u32.to_le_bytes());

        let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();
        assert!(dictionary.lookup_exact("a", 1).is_empty());
    }

    #[test]
    fn malformed_token_offsets_do_not_panic_or_read_outside_table() {
        let (mut dict, conn) = dictionary_bytes();
        dict[48..52].copy_from_slice(&2u32.to_le_bytes());

        let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();
        assert!(dictionary.lookup_exact("a", 1).is_empty());
    }

    #[test]
    fn validate_mmap_len_rejects_zero_and_oversized_lengths() {
        assert_eq!(
            validate_mmap_len(0).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(validate_mmap_len(1).unwrap(), 1);
        assert_eq!(
            validate_mmap_len(isize::MAX as u64).unwrap(),
            isize::MAX as usize
        );
        assert_eq!(
            validate_mmap_len((isize::MAX as u64) + 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            validate_mmap_len(u64::MAX).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn mmap_open_round_trip_and_error_cases() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momoji_mozc_mmap_test_{}_{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&root).unwrap();

        let (dict, conn) = dictionary_bytes();
        let dict_path = root.join("momoji_mozc.bin");
        let conn_path = root.join("momoji_conn.bin");
        std::fs::write(&dict_path, &dict).unwrap();
        std::fs::write(&conn_path, &conn).unwrap();

        let dictionary = MozcMmapDictionary::open(&dict_path, &conn_path).unwrap();
        let tokens = dictionary.lookup_exact("a", 1);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].surface, "a");

        let empty_path = root.join("empty.bin");
        std::fs::write(&empty_path, b"").unwrap();
        assert_eq!(
            ByteBacking::mmap_file(&empty_path).err().map(|e| e.kind()),
            Some(io::ErrorKind::InvalidData)
        );

        let missing_path = root.join("missing.bin");
        assert_eq!(
            ByteBacking::mmap_file(&missing_path)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::NotFound)
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
