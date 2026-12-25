use super::format::{
    crc32_ieee, get_u32, get_u64, parse_payload_ops, parse_superblock_slot, uninitialized_parsed,
    ParsedWal, SwapBlocksOp, WalFrame, WalHeader, WalOp,
};
use super::{
    invalid_data, WAL_DATA_OFFSET, WAL_FORMAT_VERSION, WAL_FRAME_COMMIT_SENTINEL,
    WAL_FRAME_HEADER_LEN, WAL_FRAME_MAGIC, WAL_HEADER_LEN, WAL_MAGIC, WAL_MAX_PAYLOAD_LEN,
};
use crate::writer::paragraph_tree::{DocHash, ParagraphTree};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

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
