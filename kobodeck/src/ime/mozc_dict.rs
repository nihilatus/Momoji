use std::fs::File;
use std::io;
use std::path::Path;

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

/// Backing storage that can either be a zero-copy `mmap` file mapping or an owned `Vec<u8>` (for tests).
pub enum ByteBacking {
    Owned(Vec<u8>),
    #[cfg(unix)]
    Mmap {
        ptr: *mut libc::c_void,
        len: usize,
    },
}

// SAFETY: Read-only mmap regions are immutable and safe to send/share across threads.
unsafe impl Send for ByteBacking {}
unsafe impl Sync for ByteBacking {}

impl ByteBacking {
    #[cfg(unix)]
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        use std::os::unix::io::AsRawFd;
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "empty file"));
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(ByteBacking::Mmap { ptr, len })
    }

    #[cfg(not(unix))]
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        Ok(ByteBacking::Owned(std::fs::read(path)?))
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            ByteBacking::Owned(v) => v.as_slice(),
            #[cfg(unix)]
            ByteBacking::Mmap { ptr, len } => unsafe {
                std::slice::from_raw_parts(*ptr as *const u8, *len)
            },
        }
    }
}

impl Drop for ByteBacking {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let ByteBacking::Mmap { ptr, len } = self {
            unsafe {
                libc::munmap(*ptr, *len);
            }
        }
    }
}

const HEADER_BYTES: usize = 32;
const TOKEN_STRIDE: usize = 12;
const DEFAULT_CONN_PENALTY: i32 = 4000;

/// Zero-copy `mmap`-backed reader for `kobodeck_mozc.bin` (`KDMD` v1)
/// and `kobodeck_conn.bin` (`KDCN` v1).
pub struct MozcMmapDictionary {
    dict: ByteBacking,
    conn: ByteBacking,
    reading_count: usize,
    pos_count: usize,
    pos_roles_off: usize,
    yomi_offsets_off: usize,
    tok_offsets_off: usize,
    tokens_off: usize,
    yomi_blob_off: usize,
    surface_blob_off: usize,
    surface_blob_len: usize,
}

impl MozcMmapDictionary {
    pub fn open(dict_path: &Path, conn_path: &Path) -> io::Result<Self> {
        let dict = ByteBacking::mmap_file(dict_path)?;
        let conn = ByteBacking::mmap_file(conn_path)?;
        Self::from_backings(dict, conn)
    }

    pub fn from_bytes(dict_bytes: Vec<u8>, conn_bytes: Vec<u8>) -> io::Result<Self> {
        Self::from_backings(ByteBacking::Owned(dict_bytes), ByteBacking::Owned(conn_bytes))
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

        let aligned_pos = (pos_count + 3) & !3;
        let pos_roles_off = HEADER_BYTES;
        let yomi_offsets_off = pos_roles_off + aligned_pos;
        let tok_offsets_off = yomi_offsets_off + (reading_count + 1) * 4;
        let tokens_off = tok_offsets_off + (reading_count + 1) * 4;
        let yomi_blob_off = tokens_off + total_tokens * TOKEN_STRIDE;
        let surface_blob_off = yomi_blob_off + yomi_blob_len;
        let expected_dict_len = surface_blob_off + surface_blob_len;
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
        let expected_conn_len = 8 + conn_pos_count * conn_pos_count * 2;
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
            pos_count,
            pos_roles_off,
            yomi_offsets_off,
            tok_offsets_off,
            tokens_off,
            yomi_blob_off,
            surface_blob_off,
            surface_blob_len,
        })
    }

    fn yomi_slice(&self, idx: usize) -> &[u8] {
        let d = self.dict.as_slice();
        let start = read_u32_le(d, self.yomi_offsets_off + idx * 4) as usize;
        let end = read_u32_le(d, self.yomi_offsets_off + (idx + 1) * 4) as usize;
        &d[self.yomi_blob_off + start..self.yomi_blob_off + end]
    }

    fn find_reading_index(&self, target: &[u8]) -> Option<usize> {
        if self.reading_count == 0 {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = self.reading_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.yomi_slice(mid).cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    fn read_tokens_at(&self, reading_idx: usize, yomi: &str, limit: usize, out: &mut Vec<DictToken>) {
        let d = self.dict.as_slice();
        let tok_start = read_u32_le(d, self.tok_offsets_off + reading_idx * 4) as usize;
        let tok_end = read_u32_le(d, self.tok_offsets_off + (reading_idx + 1) * 4) as usize;
        let count = tok_end.saturating_sub(tok_start).min(limit);

        for k in 0..count {
            let base = self.tokens_off + (tok_start + k) * TOKEN_STRIDE;
            let surface_ref = read_i32_le(d, base);
            let lid = read_u16_le(d, base + 4) as usize;
            let rid = read_u16_le(d, base + 6) as usize;
            let cost = read_i16_le(d, base + 8) as i32;

            let surface = if surface_ref < 0 {
                yomi.to_string()
            } else {
                let s_off = surface_ref as usize;
                if s_off + 2 <= self.surface_blob_len {
                    let s_len = read_u16_le(d, self.surface_blob_off + s_off) as usize;
                    let start = self.surface_blob_off + s_off + 2;
                    let end = start + s_len;
                    if end <= self.surface_blob_off + self.surface_blob_len {
                        String::from_utf8_lossy(&d[start..end]).into_owned()
                    } else {
                        yomi.to_string()
                    }
                } else {
                    yomi.to_string()
                }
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
