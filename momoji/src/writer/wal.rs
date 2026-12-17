//! Append-only write-ahead log for large drafts (Phase 2).
//!
//! A WAL file lives at `<drafts_dir>/.wal/<draft_id>.wal` and records,
//! per 30-second background save, a framed list of sequential byte
//! replacements plus the resulting `(byte_len, DocHash)` fingerprint.
//! The main `.txt`/`.md` file is never modified in place: it is only
//! rewritten by the existing atomic compaction protocol, after which
//! the WAL is deleted. On startup [`crate::writer::drafts`] reconciles
//! any surviving WAL against the main file / `.bak` fingerprints.
//!
//! Binary layout (all little-endian):
//! - Header (52 bytes): magic `MMJWAL01`, version, flags, epoch,
//!   base byte length + base doc hash, header CRC32 over the first
//!   48 bytes.
//! - Frame: header, payload (`op_count` + ops), trailer
//!   (CRC32 over header+payload, commit sentinel). A torn or corrupt
//!   tail frame (power loss mid-append) stops parsing there; all
//!   previously validated frames are kept.

use crate::sys_util::sync_dir;
use crate::writer::paragraph_tree::{ByteReplaceOp, DocHash, ParagraphTree};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(crate) const WAL_DIR_NAME: &str = ".wal";
/// Files at or below this size are written whole-file atomically and
/// never get a WAL.
pub(crate) const WAL_MIN_FILE_BYTES: usize = 64 * 1024;
pub const WAL_COMPACT_MIN_BYTES: u64 = 128 * 1024;
pub const WAL_COMPACT_MAX_BYTES: u64 = 1024 * 1024;
pub(crate) const WAL_COMPACT_MAX_FRAMES: u64 = 64;
pub const WAL_EPOCH: u64 = 1;

const WAL_MAGIC: &[u8; 8] = b"MMJWAL01";
const WAL_FORMAT_VERSION: u32 = 1;
const WAL_HEADER_LEN: usize = 52;
pub(crate) const WAL_V2_MAGIC: &[u8; 8] = b"MMJWAL02";
pub(crate) const WAL_V2_FORMAT_VERSION: u32 = 2;
pub(crate) const WAL_SLOT_SIZE: usize = 512;
pub(crate) const WAL_DATA_OFFSET: u64 = 1024;
pub(crate) const WAL_SLAB_MIN_CAPACITY: u64 = 128 * 1024;
pub(crate) const WAL_SLAB_MAX_CAPACITY: u64 = 256 * 1024;
const WAL_FRAME_MAGIC: u32 = 0x5741_4C46;
const WAL_FRAME_COMMIT_SENTINEL: u32 = 0xC033_17ED;
/// Sum of the frame-header field widths (4+8+8+4+8+8+8+4+4).
const WAL_FRAME_HEADER_LEN: usize = 56;
const WAL_MAX_PAYLOAD_LEN: u32 = 16 * 1024 * 1024;
const WAL_MAX_OPS_PER_FRAME: u32 = 65_536;
const OP_TAG_BYTE_REPLACE: u8 = 1;
const OP_TAG_SWAP_BLOCKS: u8 = 2;

/// O(1) whole-block exchange recorded by `move_section`: the segment
/// `[seg_start, seg_end)` holds cores X (`seg_start..x_core_end`) and
/// Y (`y_start..y_core_end`) separated by `smid` and followed by the
/// trailing terminator `send`; applying the op re-emits it as
/// `[Y][smid][X][send]` (total length unchanged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SwapBlocksOp {
    pub seg_start: u64,
    pub x_core_end: u64,
    pub y_start: u64,
    pub y_core_end: u64,
    pub seg_end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WalOp {
    Replace(ByteReplaceOp),
    SwapBlocks(SwapBlocksOp),
}

pub fn wal_compact_budget(base_byte_len: u64) -> u64 {
    (base_byte_len / 8).clamp(WAL_COMPACT_MIN_BYTES, WAL_COMPACT_MAX_BYTES)
}

/// Slab capacity for `base_byte_len`: budget formula clamped to
/// [128 KiB, 256 KiB], rounded up to a 4096-byte multiple.
pub(crate) fn wal_slab_capacity_for_base(base_byte_len: u64) -> u64 {
    let raw = (base_byte_len / 8).clamp(WAL_SLAB_MIN_CAPACITY, WAL_SLAB_MAX_CAPACITY);
    raw.checked_add(4095)
        .map(|v| (v / 4096) * 4096)
        .unwrap_or(raw)
}

/// `fdatasync` with graceful degradation to `fsync` on filesystems
/// that reject it (FAT32 `EINVAL`/`EOPNOTSUPP`), mirroring
/// `sys_util::sync_dir`'s guard.
pub(crate) fn sync_file_data(file: &File) -> io::Result<()> {
    match file.sync_data() {
        Ok(()) => Ok(()),
        Err(err)
            if err.kind() == io::ErrorKind::InvalidInput
                || err.kind() == io::ErrorKind::Unsupported =>
        {
            file.sync_all()
        }
        Err(err) => Err(err),
    }
}

fn slot_offset_for_epoch(wal_epoch: u64) -> u64 {
    (wal_epoch % 2) * WAL_SLOT_SIZE as u64
}

fn encode_superblock(
    wal_epoch: u64,
    slab_capacity: u64,
    base_byte_len: u64,
    base_doc_hash: DocHash,
) -> Vec<u8> {
    let mut out = vec![0u8; WAL_SLOT_SIZE];
    out[0..8].copy_from_slice(WAL_V2_MAGIC);
    out[8..12].copy_from_slice(&WAL_V2_FORMAT_VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&0u32.to_le_bytes());
    out[16..24].copy_from_slice(&wal_epoch.to_le_bytes());
    out[24..32].copy_from_slice(&slab_capacity.to_le_bytes());
    out[32..40].copy_from_slice(&base_byte_len.to_le_bytes());
    out[40..48].copy_from_slice(&base_doc_hash.lo.to_le_bytes());
    out[48..56].copy_from_slice(&base_doc_hash.hi.to_le_bytes());
    let crc = crc32_ieee(&out[..56]);
    out[56..60].copy_from_slice(&crc.to_le_bytes());
    out
}

fn validate_slab_capacity(slab_capacity: u64) -> io::Result<()> {
    if !(WAL_DATA_OFFSET + 64..=16 * 1024 * 1024).contains(&slab_capacity) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL slab capacity out of range",
        ));
    }
    Ok(())
}

pub(crate) fn wal_dir_path(drafts_dir: &Path) -> PathBuf {
    drafts_dir.join(WAL_DIR_NAME)
}

pub(crate) fn wal_file_path(drafts_dir: &Path, draft_id: &str) -> PathBuf {
    wal_dir_path(drafts_dir).join(format!("{draft_id}.wal"))
}

const CRC32_TABLE: [u32; 256] = make_crc32_table();

const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut n = 0;
        while n < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            n += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

/// Standard IEEE 802.3 CRC32 (reflected polynomial `0xEDB88320`).
pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        let idx = ((crc ^ u32::from(byte)) & 0xFF) as usize;
        crc = CRC32_TABLE[idx] ^ (crc >> 8);
    }
    !crc
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WalHeader {
    pub format_version: u32,
    pub wal_epoch: u64,
    pub slab_capacity: u64,
    pub base_byte_len: u64,
    pub base_doc_hash: DocHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WalFrame {
    pub wal_epoch: u64,
    pub lsn: u64,
    pub after_byte_len: u64,
    pub after_doc_hash: DocHash,
    pub after_visible_chars: u32,
    pub after_genko_cells: u32,
    pub ops: Vec<WalOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedWal {
    pub header: WalHeader,
    pub frames: Vec<WalFrame>,
    pub had_torn_tail: bool,
    /// v2 slab interrupted during zero-fill initialization (all-zero
    /// prefix): no valid superblock/frames exist yet and reconciliation
    /// must silently discard the file rather than quarantine it.
    pub uninitialized_slab: bool,
}

fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn encode_wal_header(wal_epoch: u64, base_byte_len: u64, base_doc_hash: DocHash) -> Vec<u8> {
    let mut out = Vec::with_capacity(WAL_HEADER_LEN);
    out.extend_from_slice(WAL_MAGIC);
    put_u32(&mut out, WAL_FORMAT_VERSION);
    put_u32(&mut out, 0); // flags
    put_u64(&mut out, wal_epoch);
    put_u64(&mut out, base_byte_len);
    put_u64(&mut out, base_doc_hash.lo);
    put_u64(&mut out, base_doc_hash.hi);
    debug_assert_eq!(out.len(), 48);
    let crc = crc32_ieee(&out);
    put_u32(&mut out, crc);
    debug_assert_eq!(out.len(), WAL_HEADER_LEN);
    out
}

/// Encodes one frame (header + payload + trailer). The caller uses
/// the returned length to decide WAL-vs-compaction before writing.
pub(crate) fn encode_wal_frame(
    wal_epoch: u64,
    lsn: u64,
    ops: &[WalOp],
    after_byte_len: u64,
    after_doc_hash: DocHash,
    after_visible_chars: u32,
    after_genko_cells: u32,
) -> io::Result<Vec<u8>> {
    let op_count = u32::try_from(ops.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many WAL ops"))?;
    let mut payload = Vec::new();
    put_u32(&mut payload, op_count);
    for op in ops {
        match op {
            WalOp::Replace(op) => {
                let inserted_len = u32::try_from(op.inserted.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "WAL op payload too large")
                })?;
                payload.push(OP_TAG_BYTE_REPLACE);
                put_u64(&mut payload, op.start_byte);
                put_u64(&mut payload, op.old_len);
                put_u32(&mut payload, inserted_len);
                payload.extend_from_slice(&op.inserted);
            }
            WalOp::SwapBlocks(op) => {
                payload.push(OP_TAG_SWAP_BLOCKS);
                put_u64(&mut payload, op.seg_start);
                put_u64(&mut payload, op.x_core_end);
                put_u64(&mut payload, op.y_start);
                put_u64(&mut payload, op.y_core_end);
                put_u64(&mut payload, op.seg_end);
            }
        }
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "WAL payload too large"))?;

    let mut out = Vec::with_capacity(WAL_FRAME_HEADER_LEN + payload.len() + 8);
    put_u32(&mut out, WAL_FRAME_MAGIC);
    put_u64(&mut out, wal_epoch);
    put_u64(&mut out, lsn);
    put_u32(&mut out, payload_len);
    put_u64(&mut out, after_byte_len);
    put_u64(&mut out, after_doc_hash.lo);
    put_u64(&mut out, after_doc_hash.hi);
    put_u32(&mut out, after_visible_chars);
    put_u32(&mut out, after_genko_cells);
    debug_assert_eq!(out.len(), WAL_FRAME_HEADER_LEN);
    out.extend_from_slice(&payload);
    let crc = crc32_ieee(&out);
    put_u32(&mut out, crc);
    put_u32(&mut out, WAL_FRAME_COMMIT_SENTINEL);
    Ok(out)
}

/// Appends one frame to a legacy v1 WAL file and returns the new
/// total file length. `lsn == 1` (over)writes a fresh file
/// (header + frame); `lsn > 1` appends and fails if it is missing.
/// Retained to build/read Phase 2 (`MMJWAL01`) fixtures; production
/// saves go through [`write_slab_frame`].
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn append_wal_frame(
    drafts_dir: &Path,
    draft_id: &str,
    wal_epoch: u64,
    base_byte_len: u64,
    base_doc_hash: DocHash,
    lsn: u64,
    ops: &[WalOp],
    after_byte_len: u64,
    after_doc_hash: DocHash,
    after_visible_chars: u32,
    after_genko_cells: u32,
) -> io::Result<u64> {
    if lsn == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL LSN starts at 1",
        ));
    }
    let frame = encode_wal_frame(
        wal_epoch,
        lsn,
        ops,
        after_byte_len,
        after_doc_hash,
        after_visible_chars,
        after_genko_cells,
    )?;
    let wal_dir = wal_dir_path(drafts_dir);
    let wal_path = wal_file_path(drafts_dir, draft_id);
    if lsn == 1 {
        fs::create_dir_all(&wal_dir)?;
        let header = encode_wal_header(wal_epoch, base_byte_len, base_doc_hash);
        let total = (header.len() + frame.len()) as u64;
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&wal_path)?;
            file.write_all(&header)?;
            file.write_all(&frame)?;
            file.sync_all()?;
        }
        sync_dir(&wal_dir)?;
        Ok(total)
    } else {
        if !wal_path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "WAL file missing for append",
            ));
        }
        let existing_len = fs::metadata(&wal_path)?.len();
        {
            let mut file = OpenOptions::new().append(true).open(&wal_path)?;
            file.write_all(&frame)?;
            file.sync_all()?;
        }
        existing_len
            .checked_add(frame.len() as u64)
            .ok_or_else(|| invalid_data("WAL file length overflow"))
    }
}

/// Writes one already-encoded frame into the pre-allocated v2 slab
/// and returns the new write offset. With `initialize_slab` the slab
/// is (re)created fully zero-filled at `slab_capacity` with the
/// superblock in the epoch's slot and a single `sync_all`; otherwise
/// the frame is written in place at `write_offset` (no truncate, no
/// append, file size unchanged) and persisted with `fdatasync`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_slab_frame(
    drafts_dir: &Path,
    draft_id: &str,
    wal_epoch: u64,
    slab_capacity: u64,
    base_byte_len: u64,
    base_doc_hash: DocHash,
    encoded_frame: &[u8],
    write_offset: u64,
    initialize_slab: bool,
) -> io::Result<u64> {
    validate_slab_capacity(slab_capacity)?;
    if wal_epoch == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL epoch starts at 1",
        ));
    }
    let frame_len = encoded_frame.len() as u64;
    let wal_dir = wal_dir_path(drafts_dir);
    let wal_path = wal_file_path(drafts_dir, draft_id);
    if initialize_slab {
        let end = WAL_DATA_OFFSET
            .checked_add(frame_len)
            .ok_or_else(|| invalid_data("WAL slab write overflow"))?;
        if end > slab_capacity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WAL frame does not fit in slab",
            ));
        }
        fs::create_dir_all(&wal_dir)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&wal_path)?;
        // Zero-fill the whole slab up front so FAT cluster chains are
        // allocated in one pass (never rely on sparse files).
        let zero_chunk = [0u8; 16 * 1024];
        let mut remaining = slab_capacity;
        while remaining > 0 {
            let n = remaining.min(zero_chunk.len() as u64) as usize;
            file.write_all(&zero_chunk[..n])?;
            remaining -= n as u64;
        }
        let superblock = encode_superblock(wal_epoch, slab_capacity, base_byte_len, base_doc_hash);
        file.seek(SeekFrom::Start(slot_offset_for_epoch(wal_epoch)))?;
        file.write_all(&superblock)?;
        file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
        file.write_all(encoded_frame)?;
        // Zero sentinel right after the frame (see normal path below).
        if end + 4 <= slab_capacity {
            file.write_all(&[0u8; 4])?;
        }
        file.sync_all()?;
        drop(file);
        sync_dir(&wal_dir)?;
        return Ok(end);
    }
    if write_offset < WAL_DATA_OFFSET {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL write offset inside superblock slots",
        ));
    }
    let new_offset = write_offset
        .checked_add(frame_len)
        .ok_or_else(|| invalid_data("WAL slab write overflow"))?;
    if new_offset > slab_capacity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL frame does not fit in slab",
        ));
    }
    if !wal_path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "WAL slab missing for in-place write",
        ));
    }
    let existing_len = fs::metadata(&wal_path)?.len();
    if existing_len < slab_capacity {
        return Err(invalid_data("WAL slab shorter than its capacity"));
    }
    let mut file = OpenOptions::new().read(true).write(true).open(&wal_path)?;
    file.seek(SeekFrom::Start(write_offset))?;
    file.write_all(encoded_frame)?;
    // Zero sentinel immediately after the frame: when a shorter frame
    // of a new epoch overwrites a longer stale frame, the following
    // 4 bytes are guaranteed `magic == 0` (clean epoch end) instead of
    // leftover payload bytes. The next frame overwrites it and the
    // returned offset is unchanged.
    if new_offset + 4 <= slab_capacity {
        file.write_all(&[0u8; 4])?;
    }
    sync_file_data(&file)?;
    Ok(new_offset)
}

/// Flips the active superblock to `next_epoch` in the other slot
/// without deleting, truncating, or rewriting the slab data area —
/// stale frames from the previous epoch are ignored by readers via
/// the epoch check. Used after a background compaction lands a new
/// base fingerprint in the main file.
pub(crate) fn reset_slab_in_place(
    drafts_dir: &Path,
    draft_id: &str,
    next_epoch: u64,
    slab_capacity: u64,
    new_base_len: u64,
    new_base_hash: DocHash,
) -> io::Result<()> {
    validate_slab_capacity(slab_capacity)?;
    if next_epoch == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL epoch starts at 1",
        ));
    }
    let wal_path = wal_file_path(drafts_dir, draft_id);
    if !wal_path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "WAL slab missing for in-place epoch flip",
        ));
    }
    let existing_len = fs::metadata(&wal_path)?.len();
    if existing_len < slab_capacity {
        return Err(invalid_data("WAL slab shorter than its capacity"));
    }
    let mut file = OpenOptions::new().read(true).write(true).open(&wal_path)?;
    let superblock = encode_superblock(next_epoch, slab_capacity, new_base_len, new_base_hash);
    file.seek(SeekFrom::Start(slot_offset_for_epoch(next_epoch)))?;
    file.write_all(&superblock)?;
    sync_file_data(&file)?;
    Ok(())
}

pub(crate) fn remove_wal_file(drafts_dir: &Path, draft_id: &str) -> io::Result<()> {
    let wal_dir = wal_dir_path(drafts_dir);
    let wal_path = wal_file_path(drafts_dir, draft_id);
    match fs::remove_file(&wal_path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    // Tolerate a missing .wal directory (sync_dir would fail to open it).
    if wal_dir.is_dir() {
        sync_dir(&wal_dir)?;
    }
    Ok(())
}

pub(crate) fn quarantine_wal_file(
    drafts_dir: &Path,
    draft_id: &str,
    suffix: &str,
) -> io::Result<()> {
    let wal_dir = wal_dir_path(drafts_dir);
    let wal_path = wal_file_path(drafts_dir, draft_id);
    if !wal_path.exists() {
        return Ok(());
    }
    let target = crate::sys_util::append_path_suffix(&wal_path, suffix);
    fs::rename(&wal_path, &target)?;
    sync_dir(&wal_dir)
}

/// Reads up to `buf.len()` bytes, returning how many were read (short
/// only at EOF). Used to distinguish a clean frame-boundary EOF from
/// a torn partial frame.
fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

fn parse_payload_ops(payload: &[u8]) -> Option<Vec<WalOp>> {
    if payload.len() < 4 {
        return None;
    }
    let op_count = get_u32(payload, 0);
    if op_count > WAL_MAX_OPS_PER_FRAME {
        return None;
    }
    let mut cursor = 4usize;
    let mut ops = Vec::with_capacity(op_count as usize);
    for _ in 0..op_count {
        let tag = *payload.get(cursor)?;
        match tag {
            OP_TAG_BYTE_REPLACE => {
                // tag(1) + start(8) + old_len(8) + inserted_len(4) = 21 bytes
                let fixed_end = cursor.checked_add(21)?;
                if fixed_end > payload.len() {
                    return None;
                }
                let start_byte = get_u64(payload, cursor + 1);
                let old_len = get_u64(payload, cursor + 9);
                let inserted_len = get_u32(payload, cursor + 17) as usize;
                let data_end = fixed_end.checked_add(inserted_len)?;
                if data_end > payload.len() {
                    return None;
                }
                let inserted = &payload[fixed_end..data_end];
                if std::str::from_utf8(inserted).is_err() {
                    return None;
                }
                ops.push(WalOp::Replace(ByteReplaceOp {
                    start_byte,
                    old_len,
                    inserted: inserted.to_vec(),
                }));
                cursor = data_end;
            }
            OP_TAG_SWAP_BLOCKS => {
                // tag(1) + 5 * u64 = 41 bytes
                let fixed_end = cursor.checked_add(41)?;
                if fixed_end > payload.len() {
                    return None;
                }
                ops.push(WalOp::SwapBlocks(SwapBlocksOp {
                    seg_start: get_u64(payload, cursor + 1),
                    x_core_end: get_u64(payload, cursor + 9),
                    y_start: get_u64(payload, cursor + 17),
                    y_core_end: get_u64(payload, cursor + 25),
                    seg_end: get_u64(payload, cursor + 33),
                }));
                cursor = fixed_end;
            }
            _ => return None,
        }
    }
    if cursor != payload.len() {
        return None;
    }
    Some(ops)
}

fn uninitialized_parsed() -> ParsedWal {
    ParsedWal {
        header: WalHeader {
            format_version: 0,
            wal_epoch: 0,
            slab_capacity: 0,
            base_byte_len: 0,
            base_doc_hash: DocHash::default(),
        },
        frames: Vec::new(),
        had_torn_tail: false,
        uninitialized_slab: true,
    }
}

fn parse_superblock_slot(slot: &[u8]) -> Option<WalHeader> {
    if slot.len() < 60 {
        return None;
    }
    if &slot[0..8] != WAL_V2_MAGIC {
        return None;
    }
    if get_u32(slot, 8) != WAL_V2_FORMAT_VERSION {
        return None;
    }
    let wal_epoch = get_u64(slot, 16);
    if wal_epoch == 0 {
        return None;
    }
    let slab_capacity = get_u64(slot, 24);
    if !(WAL_DATA_OFFSET + 64..=16 * 1024 * 1024).contains(&slab_capacity) {
        return None;
    }
    if crc32_ieee(&slot[..56]) != get_u32(slot, 56) {
        return None;
    }
    Some(WalHeader {
        format_version: WAL_V2_FORMAT_VERSION,
        wal_epoch,
        slab_capacity,
        base_byte_len: get_u64(slot, 32),
        base_doc_hash: DocHash {
            lo: get_u64(slot, 40),
            hi: get_u64(slot, 48),
        },
    })
}

/// Parses and validates a WAL file in either format. Phase 2
/// (`MMJWAL01`) files keep the legacy sequential parsing; Phase 3
/// (`MMJWAL02`) slabs select the valid superblock slot with the
/// largest epoch and read only that epoch's frames within the slab
/// capacity (stale previous-epoch bytes past the active frames are a
/// clean end, not corruption). An all-zero prefix is an interrupted
/// slab initialization and parses as `uninitialized_slab` with no
/// frames. A corrupt v1 header is an `InvalidData` error; a torn
/// tail frame stops parsing with `had_torn_tail = true` and all
/// prior valid frames kept.
pub(crate) fn read_wal_file(path: &Path) -> io::Result<ParsedWal> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut prefix = [0u8; 1024];
    let prefix_n = read_up_to(&mut file, &mut prefix)?;
    if prefix_n >= 8 && &prefix[..8] == WAL_MAGIC {
        file.seek(SeekFrom::Start(0))?;
        return read_wal_v1(&mut file);
    }
    let prefix_all_zero = prefix_n > 0 && prefix[..prefix_n].iter().all(|&b| b == 0);
    if file_len == 0 || prefix_all_zero {
        return Ok(uninitialized_parsed());
    }
    read_wal_v2(&mut file, &prefix, prefix_n, file_len)
}

fn read_wal_v1(file: &mut File) -> io::Result<ParsedWal> {
    let mut header_bytes = [0u8; WAL_HEADER_LEN];
    let header_read = read_up_to(file, &mut header_bytes)?;
    if header_read < WAL_HEADER_LEN {
        return Err(invalid_data("WAL header truncated"));
    }
    if &header_bytes[0..8] != WAL_MAGIC {
        return Err(invalid_data("WAL header magic mismatch"));
    }
    if get_u32(&header_bytes, 8) != WAL_FORMAT_VERSION {
        return Err(invalid_data("unsupported WAL format version"));
    }
    if crc32_ieee(&header_bytes[..48]) != get_u32(&header_bytes, 48) {
        return Err(invalid_data("WAL header CRC mismatch"));
    }
    let header = WalHeader {
        format_version: WAL_FORMAT_VERSION,
        wal_epoch: get_u64(&header_bytes, 16),
        slab_capacity: 0,
        base_byte_len: get_u64(&header_bytes, 24),
        base_doc_hash: DocHash {
            lo: get_u64(&header_bytes, 32),
            hi: get_u64(&header_bytes, 40),
        },
    };

    let mut frames: Vec<WalFrame> = Vec::new();
    let mut had_torn_tail = false;
    let mut expected_lsn: u64 = 1;
    loop {
        let mut frame_header = [0u8; WAL_FRAME_HEADER_LEN];
        let header_n = read_up_to(file, &mut frame_header)?;
        if header_n == 0 {
            break;
        }
        if header_n < WAL_FRAME_HEADER_LEN {
            had_torn_tail = true;
            break;
        }
        if get_u32(&frame_header, 0) != WAL_FRAME_MAGIC {
            had_torn_tail = true;
            break;
        }
        let wal_epoch = get_u64(&frame_header, 4);
        let lsn = get_u64(&frame_header, 12);
        let payload_len = get_u32(&frame_header, 20);
        if wal_epoch != header.wal_epoch || lsn != expected_lsn || payload_len > WAL_MAX_PAYLOAD_LEN
        {
            had_torn_tail = true;
            break;
        }
        let payload_len_usize = match usize::try_from(payload_len) {
            Ok(len) => len,
            Err(_) => {
                had_torn_tail = true;
                break;
            }
        };
        let mut payload = vec![0u8; payload_len_usize];
        if read_up_to(file, &mut payload)? < payload_len_usize {
            had_torn_tail = true;
            break;
        }
        let mut trailer = [0u8; 8];
        if read_up_to(file, &mut trailer)? < trailer.len() {
            had_torn_tail = true;
            break;
        }
        let mut crc_input = Vec::with_capacity(WAL_FRAME_HEADER_LEN + payload_len_usize);
        crc_input.extend_from_slice(&frame_header);
        crc_input.extend_from_slice(&payload);
        if crc32_ieee(&crc_input) != get_u32(&trailer, 0)
            || get_u32(&trailer, 4) != WAL_FRAME_COMMIT_SENTINEL
        {
            had_torn_tail = true;
            break;
        }
        let Some(ops) = parse_payload_ops(&payload) else {
            had_torn_tail = true;
            break;
        };
        frames.push(WalFrame {
            wal_epoch,
            lsn,
            after_byte_len: get_u64(&frame_header, 24),
            after_doc_hash: DocHash {
                lo: get_u64(&frame_header, 32),
                hi: get_u64(&frame_header, 40),
            },
            after_visible_chars: get_u32(&frame_header, 48),
            after_genko_cells: get_u32(&frame_header, 52),
            ops,
        });
        expected_lsn = match expected_lsn.checked_add(1) {
            Some(next) => next,
            None => {
                had_torn_tail = true;
                break;
            }
        };
    }
    Ok(ParsedWal {
        header,
        frames,
        had_torn_tail,
        uninitialized_slab: false,
    })
}

fn read_wal_v2(
    file: &mut File,
    prefix: &[u8; 1024],
    prefix_n: usize,
    file_len: u64,
) -> io::Result<ParsedWal> {
    let slot_a = if prefix_n >= 60 {
        parse_superblock_slot(&prefix[0..60])
    } else {
        None
    };
    let slot_b = if prefix_n >= 512 + 60 {
        parse_superblock_slot(&prefix[512..572])
    } else {
        None
    };
    let header = match (slot_a, slot_b) {
        (Some(a), Some(b)) => {
            if b.wal_epoch >= a.wal_epoch {
                b
            } else {
                a
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return Err(invalid_data("no valid WAL v2 superblock")),
    };

    let limit = file_len.min(header.slab_capacity);
    file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
    let mut frames: Vec<WalFrame> = Vec::new();
    let mut had_torn_tail = false;
    let mut expected_lsn: u64 = 1;
    let mut pos: u64 = WAL_DATA_OFFSET;
    loop {
        if pos >= limit {
            break;
        }
        if limit - pos < WAL_FRAME_HEADER_LEN as u64 {
            break;
        }
        let mut frame_header = [0u8; WAL_FRAME_HEADER_LEN];
        let header_n = read_up_to(file, &mut frame_header)?;
        if header_n == 0 {
            break;
        }
        if header_n < WAL_FRAME_HEADER_LEN {
            if frame_header[..header_n].iter().all(|&b| b == 0) {
                break;
            }
            had_torn_tail = true;
            break;
        }
        let magic = get_u32(&frame_header, 0);
        if magic == 0 {
            // Zero-filled slab remainder: clean end of this epoch.
            break;
        }
        if magic != WAL_FRAME_MAGIC {
            had_torn_tail = true;
            break;
        }
        let wal_epoch = get_u64(&frame_header, 4);
        if wal_epoch != header.wal_epoch {
            // Stale frame from a previous epoch past the active ones.
            break;
        }
        let lsn = get_u64(&frame_header, 12);
        let payload_len = get_u32(&frame_header, 20);
        if lsn != expected_lsn || payload_len > WAL_MAX_PAYLOAD_LEN {
            had_torn_tail = true;
            break;
        }
        let payload_len_usize = match usize::try_from(payload_len) {
            Ok(len) => len,
            Err(_) => {
                had_torn_tail = true;
                break;
            }
        };
        let frame_total = match (WAL_FRAME_HEADER_LEN as u64)
            .checked_add(u64::from(payload_len))
            .and_then(|v| v.checked_add(8))
        {
            Some(total) => total,
            None => {
                had_torn_tail = true;
                break;
            }
        };
        let frame_end = match pos.checked_add(frame_total) {
            Some(end) => end,
            None => {
                had_torn_tail = true;
                break;
            }
        };
        if frame_end > limit {
            had_torn_tail = true;
            break;
        }
        let mut payload = vec![0u8; payload_len_usize];
        if read_up_to(file, &mut payload)? < payload_len_usize {
            had_torn_tail = true;
            break;
        }
        let mut trailer = [0u8; 8];
        if read_up_to(file, &mut trailer)? < trailer.len() {
            had_torn_tail = true;
            break;
        }
        let mut crc_input = Vec::with_capacity(WAL_FRAME_HEADER_LEN + payload_len_usize);
        crc_input.extend_from_slice(&frame_header);
        crc_input.extend_from_slice(&payload);
        if crc32_ieee(&crc_input) != get_u32(&trailer, 0)
            || get_u32(&trailer, 4) != WAL_FRAME_COMMIT_SENTINEL
        {
            had_torn_tail = true;
            break;
        }
        let Some(ops) = parse_payload_ops(&payload) else {
            had_torn_tail = true;
            break;
        };
        frames.push(WalFrame {
            wal_epoch,
            lsn,
            after_byte_len: get_u64(&frame_header, 24),
            after_doc_hash: DocHash {
                lo: get_u64(&frame_header, 32),
                hi: get_u64(&frame_header, 40),
            },
            after_visible_chars: get_u32(&frame_header, 48),
            after_genko_cells: get_u32(&frame_header, 52),
            ops,
        });
        pos = frame_end;
        expected_lsn = match expected_lsn.checked_add(1) {
            Some(next) => next,
            None => {
                had_torn_tail = true;
                break;
            }
        };
    }
    Ok(ParsedWal {
        header,
        frames,
        had_torn_tail,
        uninitialized_slab: false,
    })
}

/// Replays validated frames onto `tree` in order, strictly checking
/// every op's range and UTF-8 boundaries first, and asserting the
/// `(byte_len, doc_hash)` fingerprint after each frame. Any mismatch
/// is `InvalidData` (the partial replay in memory is discarded by
/// the caller; the main file on disk is never touched here).
fn apply_swap_blocks_op(tree: &mut ParagraphTree, op: &SwapBlocksOp) -> io::Result<()> {
    if !(op.seg_start <= op.x_core_end
        && op.x_core_end <= op.y_start
        && op.y_start <= op.y_core_end
        && op.y_core_end <= op.seg_end)
    {
        return Err(invalid_data("SwapBlocks offsets out of order"));
    }
    let seg_start =
        usize::try_from(op.seg_start).map_err(|_| invalid_data("SwapBlocks offset overflow"))?;
    let x_core_end =
        usize::try_from(op.x_core_end).map_err(|_| invalid_data("SwapBlocks offset overflow"))?;
    let y_start =
        usize::try_from(op.y_start).map_err(|_| invalid_data("SwapBlocks offset overflow"))?;
    let y_core_end =
        usize::try_from(op.y_core_end).map_err(|_| invalid_data("SwapBlocks offset overflow"))?;
    let seg_end =
        usize::try_from(op.seg_end).map_err(|_| invalid_data("SwapBlocks offset overflow"))?;
    if seg_end > tree.byte_len() {
        return Err(invalid_data("SwapBlocks range out of bounds"));
    }
    for offset in [seg_start, x_core_end, y_start, y_core_end, seg_end] {
        if !tree.is_char_boundary(offset) {
            return Err(invalid_data("SwapBlocks offset splits a UTF-8 character"));
        }
    }
    let core_x = tree.slice_cow(seg_start..x_core_end).into_owned();
    let smid = tree.slice_cow(x_core_end..y_start).into_owned();
    let core_y = tree.slice_cow(y_start..y_core_end).into_owned();
    let send = tree.slice_cow(y_core_end..seg_end).into_owned();
    let mut reordered = String::with_capacity(seg_end - seg_start);
    reordered.push_str(&core_y);
    reordered.push_str(&smid);
    reordered.push_str(&core_x);
    reordered.push_str(&send);
    tree.replace_byte_range(seg_start, seg_end, &reordered);
    Ok(())
}

pub(crate) fn apply_wal_frames(tree: &mut ParagraphTree, frames: &[WalFrame]) -> io::Result<()> {
    for frame in frames {
        for op in &frame.ops {
            match op {
                WalOp::Replace(op) => {
                    let start = usize::try_from(op.start_byte)
                        .map_err(|_| invalid_data("WAL op offset overflow"))?;
                    let old_len = usize::try_from(op.old_len)
                        .map_err(|_| invalid_data("WAL op length overflow"))?;
                    let end = start
                        .checked_add(old_len)
                        .ok_or_else(|| invalid_data("WAL op range overflow"))?;
                    if end > tree.byte_len() {
                        return Err(invalid_data("WAL op range out of bounds"));
                    }
                    if !tree.is_char_boundary(start) || !tree.is_char_boundary(end) {
                        return Err(invalid_data("WAL op splits a UTF-8 character"));
                    }
                    let inserted = std::str::from_utf8(&op.inserted)
                        .map_err(|_| invalid_data("WAL op inserted bytes are not UTF-8"))?;
                    tree.replace_byte_range(start, end, inserted);
                }
                WalOp::SwapBlocks(op) => apply_swap_blocks_op(tree, op)?,
            }
        }
        if tree.byte_len() as u64 != frame.after_byte_len || tree.doc_hash() != frame.after_doc_hash
        {
            return Err(invalid_data("WAL frame fingerprint mismatch"));
        }
    }
    Ok(())
}

/// On-device WAL storage benchmark for `--probe-wal` (Kobo SSH safe:
/// writes only under `<drafts_dir>/.wal/.probe_tmp`, always removes
/// that directory afterwards, never touches real drafts). All output
/// goes through `eprintln!("[wal-probe] ...")`.
pub fn run_wal_io_probe(drafts_dir: &Path) {
    let wal_root = wal_dir_path(drafts_dir);
    let probe_dir = wal_root.join(".probe_tmp");
    let result = run_wal_io_probe_inner(&wal_root, &probe_dir);
    let _ = fs::remove_dir_all(&probe_dir);
    if wal_root.is_dir() {
        let _ = sync_dir(&wal_root);
    }
    match result {
        Ok(()) => eprintln!("[wal-probe] probe finished"),
        Err(err) => eprintln!("[wal-probe] probe FAILED: {}", err),
    }
}

fn probe_stats_ms(durations: &[std::time::Duration]) -> (f64, f64, f64) {
    if durations.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut min = f64::MAX;
    let mut max = 0.0f64;
    let mut total = 0.0f64;
    for duration in durations {
        let ms = duration.as_secs_f64() * 1000.0;
        min = min.min(ms);
        max = max.max(ms);
        total += ms;
    }
    (min, total / durations.len() as f64, max)
}

fn run_wal_io_probe_inner(wal_root: &Path, probe_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(wal_root)?;
    fs::create_dir_all(probe_dir)?;
    let _ = sync_dir(wal_root);
    let slab_path = probe_dir.join("probe.wal");

    // 1. Create a fully-allocated 128 KiB slab + sync_all + sync_dir.
    let slab_capacity: usize = 128 * 1024;
    let started = Instant::now();
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&slab_path)?;
        let zero_chunk = [0u8; 16 * 1024];
        let mut remaining = slab_capacity;
        while remaining > 0 {
            let n = remaining.min(zero_chunk.len());
            file.write_all(&zero_chunk[..n])?;
            remaining -= n;
        }
        file.sync_all()?;
    }
    sync_dir(probe_dir)?;
    eprintln!(
        "[wal-probe] slab create 128KiB + sync_all + sync_dir: {:.3} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );

    let mut file = OpenOptions::new().read(true).write(true).open(&slab_path)?;

    // 2. Ten 1 KiB in-place overwrites + fdatasync (with degradation
    // detection on the first call), then read back and verify.
    let mut sync_data_durations: Vec<std::time::Duration> = Vec::new();
    let mut sync_data_native: Option<bool> = None;
    let mut last_pattern = [0u8; 1024];
    for i in 0..10u8 {
        last_pattern = [i; 1024];
        let started = Instant::now();
        file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
        file.write_all(&last_pattern)?;
        if sync_data_native.is_none() {
            match file.sync_data() {
                Ok(()) => sync_data_native = Some(true),
                Err(err)
                    if err.kind() == io::ErrorKind::InvalidInput
                        || err.kind() == io::ErrorKind::Unsupported =>
                {
                    sync_data_native = Some(false);
                    file.sync_all()?;
                }
                Err(err) => return Err(err),
            }
        } else {
            sync_file_data(&file)?;
        }
        sync_data_durations.push(started.elapsed());
    }
    let (d_min, d_avg, d_max) = probe_stats_ms(&sync_data_durations);
    eprintln!(
        "[wal-probe] 10x 1KiB slab overwrite + sync_data: min {:.3} ms / avg {:.3} ms / max {:.3} ms (sync_data native: {})",
        d_min,
        d_avg,
        d_max,
        if sync_data_native.unwrap_or(false) {
            "yes"
        } else {
            "no (degraded to sync_all)"
        }
    );
    file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
    let mut read_back = [0u8; 1024];
    file.read_exact(&mut read_back)?;
    let content_ok = read_back == last_pattern;
    let crc_ok = crc32_ieee(&read_back) == crc32_ieee(&last_pattern);
    eprintln!(
        "[wal-probe] readback verify: content {} / crc32 {}",
        if content_ok { "OK" } else { "MISMATCH" },
        if crc_ok { "OK" } else { "MISMATCH" }
    );

    // 3. Ten 1 KiB in-place overwrites + sync_all for contrast.
    let mut sync_all_durations: Vec<std::time::Duration> = Vec::new();
    for i in 0..10u8 {
        let pattern = [100u8.wrapping_add(i); 1024];
        let started = Instant::now();
        file.seek(SeekFrom::Start(2048))?;
        file.write_all(&pattern)?;
        file.sync_all()?;
        sync_all_durations.push(started.elapsed());
    }
    let (a_min, a_avg, a_max) = probe_stats_ms(&sync_all_durations);
    eprintln!(
        "[wal-probe] 10x 1KiB slab overwrite + sync_all:  min {:.3} ms / avg {:.3} ms / max {:.3} ms",
        a_min, a_avg, a_max
    );
    drop(file);

    // 4. Three 1 MiB whole-file atomic rewrites (staging + sync_all +
    // rename + sync_dir) as the compaction baseline.
    let atomic_data: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
    let atomic_target = probe_dir.join("atomic.bin");
    let atomic_staging = crate::sys_util::append_path_suffix(&atomic_target, ".tmp.save");
    let mut atomic_durations: Vec<std::time::Duration> = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        {
            let mut staging = File::create(&atomic_staging)?;
            staging.write_all(&atomic_data)?;
            staging.sync_all()?;
        }
        fs::rename(&atomic_staging, &atomic_target)?;
        sync_dir(probe_dir)?;
        atomic_durations.push(started.elapsed());
    }
    let (_t_min, t_avg, _t_max) = probe_stats_ms(&atomic_durations);
    let speedup = if d_avg > 0.0 { t_avg / d_avg } else { 0.0 };
    eprintln!(
        "[wal-probe] 3x 1MiB atomic rewrite avg {:.3} ms; estimated write amplification atomic-vs-slab-sync_data = {:.0}x bytes, latency speedup ~{:.1}x",
        t_avg,
        (atomic_data.len() as f64) / 1024.0,
        speedup
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::ParagraphTree;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_drafts_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "momoji_wal_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ))
    }

    fn apply_ops_to_text(text: &str, ops: &[ByteReplaceOp]) -> (String, ParagraphTree) {
        let mut tree = ParagraphTree::from_str(text);
        for op in ops {
            let inserted = std::str::from_utf8(&op.inserted).unwrap();
            let start = op.start_byte as usize;
            tree.replace_byte_range(start, start + op.old_len as usize, inserted);
        }
        (tree.to_string_full(), tree)
    }

    fn frame_after(tree: &ParagraphTree) -> (u64, DocHash, u32, u32) {
        let metrics = tree.text_metrics();
        (
            tree.byte_len() as u64,
            tree.doc_hash(),
            u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX),
            u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX),
        )
    }

    fn build_two_frame_wal(tag: &str) -> (PathBuf, PathBuf, String, String) {
        let drafts_dir = temp_drafts_dir(tag);
        let draft_id = "note.txt";
        let base_text = "基準テキストです\n第二行です\n".to_string();
        let base_tree = ParagraphTree::from_str(&base_text);
        let base_len = base_tree.byte_len() as u64;
        let base_hash = base_tree.doc_hash();

        let ops1 = vec![ByteReplaceOp {
            start_byte: base_len,
            old_len: 0,
            inserted: "追加の一文。".as_bytes().to_vec(),
        }];
        let (after1_text, after1_tree) = apply_ops_to_text(&base_text, &ops1);
        let (after1_len, after1_hash, after1_visible, after1_genko) = frame_after(&after1_tree);
        let wal_ops1: Vec<WalOp> = ops1.iter().cloned().map(WalOp::Replace).collect();
        let total1 = append_wal_frame(
            &drafts_dir,
            draft_id,
            WAL_EPOCH,
            base_len,
            base_hash,
            1,
            &wal_ops1,
            after1_len,
            after1_hash,
            after1_visible,
            after1_genko,
        )
        .unwrap();
        assert!(total1 > WAL_HEADER_LEN as u64);

        // Replace the first character of the appended sentence.
        let ops2 = vec![ByteReplaceOp {
            start_byte: base_len,
            old_len: "追".len() as u64,
            inserted: "新規".as_bytes().to_vec(),
        }];
        let (after2_text, after2_tree) = apply_ops_to_text(&after1_text, &ops2);
        let (after2_len, after2_hash, after2_visible, after2_genko) = frame_after(&after2_tree);
        let wal_ops2: Vec<WalOp> = ops2.iter().cloned().map(WalOp::Replace).collect();
        append_wal_frame(
            &drafts_dir,
            draft_id,
            WAL_EPOCH,
            base_len,
            base_hash,
            2,
            &wal_ops2,
            after2_len,
            after2_hash,
            after2_visible,
            after2_genko,
        )
        .unwrap();
        let wal_path = wal_file_path(&drafts_dir, draft_id);
        (drafts_dir, wal_path, base_text, after2_text)
    }

    #[test]
    fn crc32_ieee_matches_standard_check_value() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32_ieee(b""), 0);
    }

    #[test]
    fn wal_header_frame_roundtrip_and_replay() {
        let (drafts_dir, wal_path, base_text, after2_text) = build_two_frame_wal("roundtrip");
        let parsed = read_wal_file(&wal_path).unwrap();
        assert!(!parsed.had_torn_tail);
        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(parsed.frames[0].lsn, 1);
        assert_eq!(parsed.frames[1].lsn, 2);
        assert_eq!(parsed.header.wal_epoch, WAL_EPOCH);
        let base_tree = ParagraphTree::from_str(&base_text);
        assert_eq!(parsed.header.base_byte_len, base_tree.byte_len() as u64);
        assert_eq!(parsed.header.base_doc_hash, base_tree.doc_hash());

        let mut tree = ParagraphTree::from_str(&base_text);
        apply_wal_frames(&mut tree, &parsed.frames).unwrap();
        assert_eq!(tree.to_string_full(), after2_text);
        assert_eq!(
            tree.doc_hash(),
            ParagraphTree::from_str(&after2_text).doc_hash()
        );
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn torn_tail_truncation_and_bit_flip_keep_prior_frames() {
        let (drafts_dir, wal_path, _base_text, _after2_text) = build_two_frame_wal("torn");
        let bytes = fs::read(&wal_path).unwrap();

        // Truncation inside the final frame's trailer.
        let truncated_path = wal_path.with_extension("truncated");
        fs::write(&truncated_path, &bytes[..bytes.len() - 3]).unwrap();
        let parsed = read_wal_file(&truncated_path).unwrap();
        assert!(parsed.had_torn_tail);
        assert_eq!(parsed.frames.len(), 1);
        assert_eq!(parsed.frames[0].lsn, 1);

        // Single-bit flip inside the final frame payload (CRC must catch it).
        let mut flipped = bytes.clone();
        let flip_at = flipped.len() - 9;
        flipped[flip_at] ^= 0x01;
        let flipped_path = wal_path.with_extension("flipped");
        fs::write(&flipped_path, &flipped).unwrap();
        let parsed = read_wal_file(&flipped_path).unwrap();
        assert!(parsed.had_torn_tail);
        assert_eq!(parsed.frames.len(), 1);

        // Header damage is a hard error, not a torn tail.
        let mut bad_header = bytes.clone();
        bad_header[0] ^= 0xFF;
        let bad_header_path = wal_path.with_extension("badheader");
        fs::write(&bad_header_path, &bad_header).unwrap();
        assert_eq!(
            read_wal_file(&bad_header_path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn apply_rejects_tampered_after_hash_and_bad_ops() {
        let drafts_dir = temp_drafts_dir("reject");
        let base_text = "あいうえお\nかきくけこ\n";
        let base_tree = ParagraphTree::from_str(base_text);
        let base_len = base_tree.byte_len() as u64;
        let base_hash = base_tree.doc_hash();

        // Frame whose after_doc_hash was tampered with (CRC recomputed
        // by the encoder, so parsing succeeds but replay must refuse).
        let ops = [ByteReplaceOp {
            start_byte: base_len,
            old_len: 0,
            inserted: "末尾".as_bytes().to_vec(),
        }];
        let mut tampered_tree = base_tree.clone();
        tampered_tree.replace_byte_range(base_len as usize, base_len as usize, "末尾");
        let (after_len, after_hash, visible, genko) = frame_after(&tampered_tree);
        let wrong_hash = DocHash {
            lo: after_hash.lo ^ 1,
            hi: after_hash.hi,
        };
        let wal_ops: Vec<WalOp> = ops.iter().cloned().map(WalOp::Replace).collect();
        append_wal_frame(
            &drafts_dir,
            "note.txt",
            WAL_EPOCH,
            base_len,
            base_hash,
            1,
            &wal_ops,
            after_len,
            wrong_hash,
            visible,
            genko,
        )
        .unwrap();
        let parsed = read_wal_file(&wal_file_path(&drafts_dir, "note.txt")).unwrap();
        let mut tree = ParagraphTree::from_str(base_text);
        assert_eq!(
            apply_wal_frames(&mut tree, &parsed.frames)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        // Out-of-bounds offset.
        let bad_ops = vec![ByteReplaceOp {
            start_byte: base_len + 100,
            old_len: 0,
            inserted: b"x".to_vec(),
        }];
        let frame = WalFrame {
            wal_epoch: WAL_EPOCH,
            lsn: 1,
            after_byte_len: base_len + 1,
            after_doc_hash: base_hash,
            after_visible_chars: 0,
            after_genko_cells: 0,
            ops: bad_ops.into_iter().map(WalOp::Replace).collect(),
        };
        let mut tree = ParagraphTree::from_str(base_text);
        assert_eq!(
            apply_wal_frames(&mut tree, &[frame]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        // Offset landing inside the 3-byte character 'あ'.
        let mid_ops = vec![ByteReplaceOp {
            start_byte: 1,
            old_len: 0,
            inserted: b"x".to_vec(),
        }];
        let frame = WalFrame {
            wal_epoch: WAL_EPOCH,
            lsn: 1,
            after_byte_len: base_len + 1,
            after_doc_hash: base_hash,
            after_visible_chars: 0,
            after_genko_cells: 0,
            ops: mid_ops.into_iter().map(WalOp::Replace).collect(),
        };
        let mut tree = ParagraphTree::from_str(base_text);
        assert_eq!(
            apply_wal_frames(&mut tree, &[frame]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn append_beyond_first_frame_requires_existing_wal() {
        let drafts_dir = temp_drafts_dir("missing");
        let result = append_wal_frame(
            &drafts_dir,
            "note.txt",
            WAL_EPOCH,
            0,
            DocHash::default(),
            2,
            &[],
            0,
            DocHash::default(),
            0,
            0,
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[allow(clippy::too_many_arguments)] // test helper mirrors the WAL frame field order
    fn slab_frame(
        drafts_dir: &Path,
        epoch: u64,
        cap: u64,
        base_len: u64,
        base_hash: DocHash,
        lsn: u64,
        wal_ops: &[WalOp],
        after_tree: &ParagraphTree,
        write_offset: u64,
        initialize: bool,
    ) -> u64 {
        let (after_len, after_hash, visible, genko) = frame_after(after_tree);
        let encoded =
            encode_wal_frame(epoch, lsn, wal_ops, after_len, after_hash, visible, genko).unwrap();
        write_slab_frame(
            drafts_dir,
            "note.txt",
            epoch,
            cap,
            base_len,
            base_hash,
            &encoded,
            write_offset,
            initialize,
        )
        .unwrap()
    }

    fn replace_ops(ops: &[ByteReplaceOp]) -> Vec<WalOp> {
        ops.iter().cloned().map(WalOp::Replace).collect()
    }

    #[test]
    fn slab_v2_roundtrip_and_in_place_epoch_flip_ignores_stale_frames() {
        let drafts_dir = temp_drafts_dir("slab_flip");
        let cap: u64 = 128 * 1024;
        let base_text = "基準テキストです\n第二行です\n".to_string();
        let base_tree = ParagraphTree::from_str(&base_text);
        let base_len = base_tree.byte_len() as u64;
        let base_hash = base_tree.doc_hash();

        // Epoch 1: three frames appended in place. Frame 1's payload
        // is deliberately long (120 bytes inserted) so the epoch-2
        // frame below is clearly shorter than it.
        let ops1 = vec![ByteReplaceOp {
            start_byte: base_len,
            old_len: 0,
            inserted: "追加".repeat(20).into_bytes(),
        }];
        let (text1, tree1) = apply_ops_to_text(&base_text, &ops1);
        let epoch1_frame1_end = slab_frame(
            &drafts_dir,
            1,
            cap,
            base_len,
            base_hash,
            1,
            &replace_ops(&ops1),
            &tree1,
            WAL_DATA_OFFSET,
            true,
        );
        let ops2 = vec![ByteReplaceOp {
            start_byte: base_len,
            old_len: "追".len() as u64,
            inserted: "新規".as_bytes().to_vec(),
        }];
        let (text2, tree2) = apply_ops_to_text(&text1, &ops2);
        let off = slab_frame(
            &drafts_dir,
            1,
            cap,
            base_len,
            base_hash,
            2,
            &replace_ops(&ops2),
            &tree2,
            epoch1_frame1_end,
            false,
        );
        let ops3 = vec![ByteReplaceOp {
            start_byte: text2.len() as u64,
            old_len: 0,
            inserted: "第三の追記\n".as_bytes().to_vec(),
        }];
        let (text3, tree3) = apply_ops_to_text(&text2, &ops3);
        let _off = slab_frame(
            &drafts_dir,
            1,
            cap,
            base_len,
            base_hash,
            3,
            &replace_ops(&ops3),
            &tree3,
            off,
            false,
        );

        // Background compaction landed text3 as the new main-file base;
        // flip the superblock to epoch 2 in place (data area untouched).
        reset_slab_in_place(
            &drafts_dir,
            "note.txt",
            2,
            cap,
            tree3.byte_len() as u64,
            tree3.doc_hash(),
        )
        .unwrap();

        // One short epoch-2 frame (inserts a single "x", clearly
        // shorter than epoch-1 frame 1); the longer stale epoch-1
        // payload bytes remain behind it in the slab. The 4-byte zero
        // sentinel written after this frame must make the reader see
        // a clean `magic == 0` end (`had_torn_tail == false`) instead
        // of mistaking leftover payload bytes for a torn frame.
        let ops4 = vec![ByteReplaceOp {
            start_byte: text3.len() as u64,
            old_len: 0,
            inserted: b"x".to_vec(),
        }];
        let (text4, tree4) = apply_ops_to_text(&text3, &ops4);
        let epoch2_frame1_end = slab_frame(
            &drafts_dir,
            2,
            cap,
            tree3.byte_len() as u64,
            tree3.doc_hash(),
            1,
            &replace_ops(&ops4),
            &tree4,
            WAL_DATA_OFFSET,
            false,
        );
        assert!(
            epoch2_frame1_end < epoch1_frame1_end,
            "epoch2 frame ({} bytes) must be shorter than epoch1 frame 1 ({} bytes)",
            epoch2_frame1_end - WAL_DATA_OFFSET,
            epoch1_frame1_end - WAL_DATA_OFFSET
        );

        let wal_path = wal_file_path(&drafts_dir, "note.txt");
        assert_eq!(fs::metadata(&wal_path).unwrap().len(), cap);
        let parsed = read_wal_file(&wal_path).unwrap();
        assert_eq!(parsed.header.format_version, 2);
        assert_eq!(parsed.header.wal_epoch, 2);
        assert_eq!(parsed.header.slab_capacity, cap);
        assert!(!parsed.had_torn_tail);
        assert_eq!(parsed.frames.len(), 1);
        assert_eq!(parsed.frames[0].wal_epoch, 2);
        assert_eq!(parsed.frames[0].lsn, 1);
        let mut tree = ParagraphTree::from_str(&text3);
        apply_wal_frames(&mut tree, &parsed.frames).unwrap();
        assert_eq!(tree.to_string_full(), text4);
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn slab_v2_torn_superblock_falls_back_to_other_slot() {
        let drafts_dir = temp_drafts_dir("slab_torn_slot");
        let cap: u64 = 128 * 1024;
        let base_text = "基準テキストです\n".to_string();
        let base_tree = ParagraphTree::from_str(&base_text);
        let base_len = base_tree.byte_len() as u64;
        let base_hash = base_tree.doc_hash();
        let ops1 = vec![ByteReplaceOp {
            start_byte: base_len,
            old_len: 0,
            inserted: "一文目\n".as_bytes().to_vec(),
        }];
        let (text1, tree1) = apply_ops_to_text(&base_text, &ops1);
        let off = slab_frame(
            &drafts_dir,
            1,
            cap,
            base_len,
            base_hash,
            1,
            &replace_ops(&ops1),
            &tree1,
            WAL_DATA_OFFSET,
            true,
        );
        let ops2 = vec![ByteReplaceOp {
            start_byte: text1.len() as u64,
            old_len: 0,
            inserted: "二文目\n".as_bytes().to_vec(),
        }];
        let (text2, tree2) = apply_ops_to_text(&text1, &ops2);
        slab_frame(
            &drafts_dir,
            1,
            cap,
            base_len,
            base_hash,
            2,
            &replace_ops(&ops2),
            &tree2,
            off,
            false,
        );
        // Epoch 2 superblock lands in Slot A; epoch 1 lives in Slot B.
        reset_slab_in_place(
            &drafts_dir,
            "note.txt",
            2,
            cap,
            tree2.byte_len() as u64,
            tree2.doc_hash(),
        )
        .unwrap();

        // Tear Slot A (flip one bit of its CRC) before any epoch-2
        // frame overwrote the data area: Slot B must take over.
        let wal_path = wal_file_path(&drafts_dir, "note.txt");
        {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&wal_path)
                .unwrap();
            file.seek(SeekFrom::Start(56)).unwrap();
            let mut crc_byte = [0u8; 1];
            file.read_exact(&mut crc_byte).unwrap();
            crc_byte[0] ^= 0xFF;
            file.seek(SeekFrom::Start(56)).unwrap();
            file.write_all(&crc_byte).unwrap();
            sync_file_data(&file).unwrap();
        }
        let parsed = read_wal_file(&wal_path).unwrap();
        assert_eq!(parsed.header.wal_epoch, 1);
        assert_eq!(parsed.frames.len(), 2);
        assert!(!parsed.had_torn_tail);
        let mut tree = ParagraphTree::from_str(&base_text);
        apply_wal_frames(&mut tree, &parsed.frames).unwrap();
        assert_eq!(tree.to_string_full(), text2);
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn slab_v2_all_zero_interrupted_init_is_cleanly_distinguished() {
        use crate::writer::DraftRepository;
        let drafts_dir = temp_drafts_dir("slab_allzero");
        fs::create_dir_all(wal_dir_path(&drafts_dir)).unwrap();
        fs::write(drafts_dir.join("note.txt"), "本文です\n").unwrap();
        let wal_path = wal_file_path(&drafts_dir, "note.txt");
        fs::write(&wal_path, vec![0u8; 128 * 1024]).unwrap();

        let parsed = read_wal_file(&wal_path).unwrap();
        assert!(parsed.uninitialized_slab);
        assert!(parsed.frames.is_empty());

        let mut repo = DraftRepository::open(&drafts_dir);
        assert!(
            repo.take_wal_reconcile_events().is_empty(),
            "all-zero slab must be discarded silently, never quarantined"
        );
        assert!(!wal_path.exists());
        assert_eq!(
            fs::read_to_string(drafts_dir.join("note.txt")).unwrap(),
            "本文です\n"
        );
        drop(repo);
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn legacy_v1_wal_file_still_parses_and_replays() {
        let (drafts_dir, wal_path, base_text, after2_text) = build_two_frame_wal("legacy_v1");
        let bytes = fs::read(&wal_path).unwrap();
        assert_eq!(&bytes[0..8], b"MMJWAL01");
        let parsed = read_wal_file(&wal_path).unwrap();
        assert_eq!(parsed.header.format_version, 1);
        assert_eq!(parsed.header.slab_capacity, 0);
        assert_eq!(parsed.frames.len(), 2);
        let mut tree = ParagraphTree::from_str(&base_text);
        apply_wal_frames(&mut tree, &parsed.frames).unwrap();
        assert_eq!(tree.to_string_full(), after2_text);
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn swap_blocks_op_roundtrip_and_validation() {
        let drafts_dir = temp_drafts_dir("swap_blocks");
        let x_body = "甲章の本文です";
        let y_body = "乙章の本文です";
        let base_text = format!("{x_body}\n{y_body}\n");
        let base_tree = ParagraphTree::from_str(&base_text);
        let x_core_end = x_body.len() as u64;
        let y_start = x_core_end + 1;
        let y_core_end = y_start + y_body.len() as u64;
        let seg_end = y_core_end + 1;
        let op = SwapBlocksOp {
            seg_start: 0,
            x_core_end,
            y_start,
            y_core_end,
            seg_end,
        };
        let (after_len, after_hash, visible, genko) = {
            let mut tree = base_tree.clone();
            tree.replace_byte_range(0, seg_end as usize, &format!("{y_body}\n{x_body}\n"));
            let (len, hash, vis, gen) = frame_after(&tree);
            (len, hash, vis, gen)
        };
        let encoded = encode_wal_frame(
            1,
            1,
            &[WalOp::SwapBlocks(op)],
            after_len,
            after_hash,
            visible,
            genko,
        )
        .unwrap();
        // 56 frame header + 4 op_count + 41 swap op + 8 trailer.
        assert_eq!(encoded.len(), 56 + 4 + 41 + 8);
        write_slab_frame(
            &drafts_dir,
            "note.txt",
            1,
            128 * 1024,
            base_tree.byte_len() as u64,
            base_tree.doc_hash(),
            &encoded,
            WAL_DATA_OFFSET,
            true,
        )
        .unwrap();
        let parsed = read_wal_file(&wal_file_path(&drafts_dir, "note.txt")).unwrap();
        assert_eq!(parsed.frames.len(), 1);
        assert_eq!(parsed.frames[0].ops, vec![WalOp::SwapBlocks(op)]);
        let mut tree = ParagraphTree::from_str(&base_text);
        apply_wal_frames(&mut tree, &parsed.frames).unwrap();
        assert_eq!(tree.to_string_full(), format!("{y_body}\n{x_body}\n"));
        assert_eq!(tree.doc_hash(), after_hash);

        // Out-of-order offsets are rejected.
        let bad = WalFrame {
            wal_epoch: 1,
            lsn: 1,
            after_byte_len: after_len,
            after_doc_hash: after_hash,
            after_visible_chars: visible,
            after_genko_cells: genko,
            ops: vec![WalOp::SwapBlocks(SwapBlocksOp {
                x_core_end: y_start + 5,
                ..op
            })],
        };
        let mut tree = ParagraphTree::from_str(&base_text);
        assert_eq!(
            apply_wal_frames(&mut tree, &[bad]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // An offset inside a multi-byte character is rejected.
        let mid = WalFrame {
            wal_epoch: 1,
            lsn: 1,
            after_byte_len: after_len,
            after_doc_hash: after_hash,
            after_visible_chars: visible,
            after_genko_cells: genko,
            ops: vec![WalOp::SwapBlocks(SwapBlocksOp { seg_start: 1, ..op })],
        };
        let mut tree = ParagraphTree::from_str(&base_text);
        assert_eq!(
            apply_wal_frames(&mut tree, &[mid]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let _ = fs::remove_dir_all(&drafts_dir);
    }

    #[test]
    fn compact_budget_clamps_to_limits() {
        assert_eq!(wal_compact_budget(0), WAL_COMPACT_MIN_BYTES);
        assert_eq!(wal_compact_budget(64 * 1024), WAL_COMPACT_MIN_BYTES);
        assert_eq!(wal_compact_budget(8 * 1024 * 1024), WAL_COMPACT_MAX_BYTES);
        assert_eq!(wal_compact_budget(1024 * 1024), 128 * 1024);
    }
}
