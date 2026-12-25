use super::format::encode_superblock;
#[cfg(test)]
use super::format::{encode_wal_frame, encode_wal_header, WalOp};
use super::{
    invalid_data, slot_offset_for_epoch, validate_slab_capacity, wal_dir_path, wal_file_path,
    WAL_DATA_OFFSET,
};
use crate::sys_util::sync_dir;
use crate::writer::paragraph_tree::DocHash;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;

/// Arguments for writing one already-encoded frame into a v2 slab via [`write_slab_frame`].
pub(crate) struct WriteSlabFrameArgs<'a> {
    pub drafts_dir: &'a Path,
    pub draft_id: &'a str,
    pub wal_epoch: u64,
    pub slab_capacity: u64,
    pub base_byte_len: u64,
    pub base_doc_hash: DocHash,
    pub encoded_frame: &'a [u8],
    pub write_offset: u64,
    pub initialize_slab: bool,
}

/// Arguments for appending one frame to a legacy v1 (`MMJWAL01`) WAL fixture.
#[cfg(test)]
pub(crate) struct AppendWalFrameArgs<'a> {
    pub drafts_dir: &'a Path,
    pub draft_id: &'a str,
    pub wal_epoch: u64,
    pub base_byte_len: u64,
    pub base_doc_hash: DocHash,
    pub lsn: u64,
    pub ops: &'a [WalOp],
    pub after_byte_len: u64,
    pub after_doc_hash: DocHash,
    pub after_visible_chars: u32,
    pub after_genko_cells: u32,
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

/// Appends one frame to a legacy v1 WAL file and returns the new
/// total file length. `lsn == 1` (over)writes a fresh file
/// (header + frame); `lsn > 1` appends and fails if it is missing.
/// Retained to build Phase 2 (`MMJWAL01`) test fixtures; production
/// saves go through [`write_slab_frame`].
#[cfg(test)]
pub(crate) fn append_wal_frame(args: &AppendWalFrameArgs<'_>) -> io::Result<u64> {
    if args.lsn == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL LSN starts at 1",
        ));
    }
    let frame = encode_wal_frame(
        args.wal_epoch,
        args.lsn,
        args.ops,
        args.after_byte_len,
        args.after_doc_hash,
        args.after_visible_chars,
        args.after_genko_cells,
    )?;
    let wal_dir = wal_dir_path(args.drafts_dir);
    let wal_path = wal_file_path(args.drafts_dir, args.draft_id);
    if args.lsn == 1 {
        fs::create_dir_all(&wal_dir)?;
        let header = encode_wal_header(args.wal_epoch, args.base_byte_len, args.base_doc_hash);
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
pub(crate) fn write_slab_frame(args: &WriteSlabFrameArgs<'_>) -> io::Result<u64> {
    validate_slab_capacity(args.slab_capacity)?;
    if args.wal_epoch == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL epoch starts at 1",
        ));
    }
    let frame_len = args.encoded_frame.len() as u64;
    let wal_dir = wal_dir_path(args.drafts_dir);
    let wal_path = wal_file_path(args.drafts_dir, args.draft_id);
    if args.initialize_slab {
        let end = WAL_DATA_OFFSET
            .checked_add(frame_len)
            .ok_or_else(|| invalid_data("WAL slab write overflow"))?;
        if end > args.slab_capacity {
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
        let mut remaining = args.slab_capacity;
        while remaining > 0 {
            let n = remaining.min(zero_chunk.len() as u64) as usize;
            file.write_all(&zero_chunk[..n])?;
            remaining -= n as u64;
        }
        let superblock = encode_superblock(
            args.wal_epoch,
            args.slab_capacity,
            args.base_byte_len,
            args.base_doc_hash,
        );
        file.seek(SeekFrom::Start(slot_offset_for_epoch(args.wal_epoch)))?;
        file.write_all(&superblock)?;
        file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
        file.write_all(args.encoded_frame)?;
        // Zero sentinel right after the frame (see normal path below).
        if end + 4 <= args.slab_capacity {
            file.write_all(&[0u8; 4])?;
        }
        file.sync_all()?;
        drop(file);
        sync_dir(&wal_dir)?;
        return Ok(end);
    }
    if args.write_offset < WAL_DATA_OFFSET {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL write offset inside superblock slots",
        ));
    }
    let new_offset = args
        .write_offset
        .checked_add(frame_len)
        .ok_or_else(|| invalid_data("WAL slab write overflow"))?;
    if new_offset > args.slab_capacity {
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
    if existing_len < args.slab_capacity {
        return Err(invalid_data("WAL slab shorter than its capacity"));
    }
    let mut file = OpenOptions::new().read(true).write(true).open(&wal_path)?;
    file.seek(SeekFrom::Start(args.write_offset))?;
    file.write_all(args.encoded_frame)?;
    // Zero sentinel immediately after the frame: when a shorter frame
    // of a new epoch overwrites a longer stale frame, the following
    // 4 bytes are guaranteed `magic == 0` (clean epoch end) instead of
    // leftover payload bytes. The next frame overwrites it and the
    // returned offset is unchanged.
    if new_offset + 4 <= args.slab_capacity {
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
