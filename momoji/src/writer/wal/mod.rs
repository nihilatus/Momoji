//! Append-only write-ahead log for large drafts (Phase 2/3).
//!
//! A WAL file lives at `<drafts_dir>/.wal/<draft_id>.wal` and records,
//! per 30-second background save, a framed list of sequential byte
//! replacements plus the resulting `(byte_len, DocHash)` fingerprint.
//! The main `.txt`/`.md` file is never modified in place: it is only
//! rewritten by the existing atomic compaction protocol. Compaction
//! invalidates all prior WAL frames, after which the slab is either
//! reset in place for the next epoch or deleted. On startup
//! [`crate::writer::drafts`] reconciles any surviving WAL against the
//! main file / `.bak` fingerprints.
//!
//! Binary layout (all little-endian):
//! - v1 Header (52 bytes): magic `MMJWAL01`, version, flags, epoch,
//!   base byte length + base doc hash, header CRC32 over the first
//!   48 bytes.
//! - v2 Superblock (two 512-byte slots): magic `MMJWAL02`, version,
//!   flags, epoch, slab capacity, base byte length + base doc hash,
//!   CRC32 over the first 56 bytes.
//! - Frame: header, payload (`op_count` + ops), trailer
//!   (CRC32 over header+payload, commit sentinel). A torn or corrupt
//!   tail frame (power loss mid-append) stops parsing there; all
//!   previously validated frames are kept.

mod format;
mod probe;
mod replay;
mod storage;

#[cfg(test)]
pub(crate) use format::crc32_ieee;
pub(crate) use format::{encode_wal_frame, SwapBlocksOp, WalFrame, WalOp};
pub use probe::run_wal_io_probe;
pub(crate) use replay::{apply_wal_frames, read_wal_file};
#[cfg(test)]
pub(crate) use storage::{append_wal_frame, sync_file_data, AppendWalFrameArgs};
pub(crate) use storage::{
    quarantine_wal_file, remove_wal_file, reset_slab_in_place, write_slab_frame, WriteSlabFrameArgs,
};

use std::io;
use std::path::{Path, PathBuf};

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

fn slot_offset_for_epoch(wal_epoch: u64) -> u64 {
    (wal_epoch % 2) * WAL_SLOT_SIZE as u64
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

fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(test)]
mod tests;
