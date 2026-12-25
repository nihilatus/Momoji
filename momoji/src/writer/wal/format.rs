use super::{
    OP_TAG_BYTE_REPLACE, OP_TAG_SWAP_BLOCKS, WAL_DATA_OFFSET, WAL_FRAME_COMMIT_SENTINEL,
    WAL_FRAME_HEADER_LEN, WAL_FRAME_MAGIC, WAL_MAX_OPS_PER_FRAME, WAL_SLOT_SIZE,
    WAL_V2_FORMAT_VERSION, WAL_V2_MAGIC,
};
#[cfg(test)]
use super::{WAL_FORMAT_VERSION, WAL_HEADER_LEN, WAL_MAGIC};
use crate::writer::paragraph_tree::{ByteReplaceOp, DocHash};
use std::io;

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

pub(super) fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(super) fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(super) fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

pub(super) fn get_u64(bytes: &[u8], offset: usize) -> u64 {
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

pub(super) fn encode_superblock(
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

#[cfg(test)]
pub(super) fn encode_wal_header(
    wal_epoch: u64,
    base_byte_len: u64,
    base_doc_hash: DocHash,
) -> Vec<u8> {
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

pub(super) fn parse_payload_ops(payload: &[u8]) -> Option<Vec<WalOp>> {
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

pub(super) fn uninitialized_parsed() -> ParsedWal {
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

pub(super) fn parse_superblock_slot(slot: &[u8]) -> Option<WalHeader> {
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
