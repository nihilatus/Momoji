#[cfg(test)]
use crate::sys_util::validate_mmap_len;
use crate::sys_util::ByteBacking;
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
        use crate::assets::{MOZC_CONN_MAGIC, MOZC_DICT_MAGIC, MOZC_DICT_VERSION};

        let d = dict.as_slice();
        if d.len() < HEADER_BYTES || &d[0..4] != MOZC_DICT_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid KDMD dictionary header",
            ));
        }
        let version = read_u32_le(d, 4);
        if version != MOZC_DICT_VERSION {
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
        if c.len() < 8 || &c[0..4] != MOZC_CONN_MAGIC {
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
        if self.reading_count == 0
            || max_chars == 0
            || per_reading_limit == 0
            || start_byte >= text.len()
            || !text.is_char_boundary(start_byte)
        {
            return Vec::new();
        }
        let tail = &text[start_byte..];
        let mut out = Vec::new();
        let mut lo = 0usize;
        let mut hi = self.reading_count;
        let mut char_count = 0usize;
        for (rel_idx, ch) in tail.char_indices() {
            char_count += 1;
            if char_count > max_chars || lo >= hi {
                break;
            }
            let sub = &tail[..rel_idx + ch.len_utf8()];
            let sub_bytes = sub.as_bytes();

            // Lower-bound binary search within [lo, hi) for the first key >= sub_bytes.
            let mut b_lo = lo;
            let mut b_hi = hi;
            while b_lo < b_hi {
                let mid = b_lo + (b_hi - b_lo) / 2;
                let Some(yomi) = self.yomi_slice(mid) else {
                    return out;
                };
                if yomi < sub_bytes {
                    b_lo = mid + 1;
                } else {
                    b_hi = mid;
                }
            }
            lo = b_lo;
            if lo >= hi {
                break;
            }

            let Some(first_yomi) = self.yomi_slice(lo) else {
                break;
            };
            if first_yomi == sub_bytes {
                self.read_tokens_at(lo, sub, per_reading_limit, &mut out);
                lo += 1;
                if lo >= hi {
                    break;
                }
            } else if !first_yomi.starts_with(sub_bytes) {
                break;
            }

            // Narrow [lo, hi) to the monotonic run of keys sharing prefix sub_bytes.
            let mut b_lo = lo;
            let mut b_hi = hi;
            while b_lo < b_hi {
                let mid = b_lo + (b_hi - b_lo) / 2;
                let Some(yomi) = self.yomi_slice(mid) else {
                    return out;
                };
                if yomi.starts_with(sub_bytes) {
                    b_lo = mid + 1;
                } else {
                    b_hi = mid;
                }
            }
            hi = b_lo;
            if lo >= hi {
                break;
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

/// Opens and validates the required Mozc binary dictionary assets
/// (`AssetId::MozcDict` and `AssetId::MozcConn`) under `base_dir`.
pub fn load_dictionary(base_dir: &Path) -> io::Result<Box<dyn KkcDictionary + Send + Sync>> {
    let dict_path = crate::assets::AssetId::MozcDict.path_under_base(base_dir);
    let conn_path = crate::assets::AssetId::MozcConn.path_under_base(base_dir);
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "required Mozc assets {} and {}: {e}",
                dict_path.display(),
                conn_path.display()
            ),
        )
    })?;
    eprintln!(
        "[ime] mmap-loaded Mozc dictionary ({} POS entries)",
        dict.pos_count()
    );
    Ok(Box::new(dict))
}

/// Validates the Japanese IME engine's required binary assets under `base_dir`
/// without touching user dictionaries or persistent data.
pub fn validate_required_assets(base_dir: &Path) -> io::Result<()> {
    load_dictionary(base_dir).map(|_| ())
}

#[cfg(test)]
mod tests;
