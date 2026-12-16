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
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const WAL_DIR_NAME: &str = ".wal";
/// Files at or below this size are written whole-file atomically and
/// never get a WAL.
pub(crate) const WAL_MIN_FILE_BYTES: usize = 64 * 1024;
pub(crate) const WAL_COMPACT_MIN_BYTES: u64 = 128 * 1024;
pub(crate) const WAL_COMPACT_MAX_BYTES: u64 = 1024 * 1024;
pub(crate) const WAL_COMPACT_MAX_FRAMES: u64 = 64;
pub(crate) const WAL_EPOCH: u64 = 1;

const WAL_MAGIC: &[u8; 8] = b"MMJWAL01";
const WAL_FORMAT_VERSION: u32 = 1;
const WAL_HEADER_LEN: usize = 52;
const WAL_FRAME_MAGIC: u32 = 0x5741_4C46;
const WAL_FRAME_COMMIT_SENTINEL: u32 = 0xC033_17ED;
/// Sum of the frame-header field widths (4+8+8+4+8+8+8+4+4).
const WAL_FRAME_HEADER_LEN: usize = 56;
const WAL_MAX_PAYLOAD_LEN: u32 = 16 * 1024 * 1024;
const WAL_MAX_OPS_PER_FRAME: u32 = 65_536;
const OP_TAG_BYTE_REPLACE: u8 = 1;

pub(crate) fn wal_compact_budget(base_byte_len: u64) -> u64 {
    (base_byte_len / 8).clamp(WAL_COMPACT_MIN_BYTES, WAL_COMPACT_MAX_BYTES)
}

pub(crate) fn wal_dir_path(drafts_dir: &Path) -> PathBuf {
    drafts_dir.join(WAL_DIR_NAME)
}

pub(crate) fn wal_file_path(drafts_dir: &Path, draft_id: &str) -> PathBuf {
    wal_dir_path(drafts_dir).join(format!("{draft_id}.wal"))
}

/// Standard IEEE 802.3 CRC32 (reflected polynomial `0xEDB88320`).
pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut crc = i as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
        *entry = crc;
    }
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        let idx = ((crc ^ u32::from(byte)) & 0xFF) as usize;
        crc = table[idx] ^ (crc >> 8);
    }
    !crc
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WalHeader {
    pub wal_epoch: u64,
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
    pub ops: Vec<ByteReplaceOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedWal {
    pub header: WalHeader,
    pub frames: Vec<WalFrame>,
    pub had_torn_tail: bool,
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
    ops: &[ByteReplaceOp],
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
        let inserted_len = u32::try_from(op.inserted.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "WAL op payload too large"))?;
        payload.push(OP_TAG_BYTE_REPLACE);
        put_u64(&mut payload, op.start_byte);
        put_u64(&mut payload, op.old_len);
        put_u32(&mut payload, inserted_len);
        payload.extend_from_slice(&op.inserted);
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

/// Appends one frame and returns the new total WAL file length.
/// `lsn == 1` (over)writes a fresh WAL file (header + frame);
/// `lsn > 1` appends to the existing file and fails if it is missing
/// (the caller then falls back to a full compaction).
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_wal_frame(
    drafts_dir: &Path,
    draft_id: &str,
    wal_epoch: u64,
    base_byte_len: u64,
    base_doc_hash: DocHash,
    lsn: u64,
    ops: &[ByteReplaceOp],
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

fn parse_payload_ops(payload: &[u8]) -> Option<Vec<ByteReplaceOp>> {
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
        // tag(1) + start(8) + old_len(8) + inserted_len(4) = 21 bytes
        let fixed_end = cursor.checked_add(21)?;
        if fixed_end > payload.len() {
            return None;
        }
        if payload[cursor] != OP_TAG_BYTE_REPLACE {
            return None;
        }
        let start_byte = get_u64(payload, cursor + 1);
        let old_len = get_u64(payload, cursor + 9);
        let inserted_len = get_u32(payload, cursor + 17) as usize;
        let data_start = fixed_end;
        let data_end = data_start.checked_add(inserted_len)?;
        if data_end > payload.len() {
            return None;
        }
        let inserted = &payload[data_start..data_end];
        if std::str::from_utf8(inserted).is_err() {
            return None;
        }
        ops.push(ByteReplaceOp {
            start_byte,
            old_len,
            inserted: inserted.to_vec(),
        });
        cursor = data_end;
    }
    if cursor != payload.len() {
        return None;
    }
    Some(ops)
}

/// Parses and validates a WAL file. A corrupt header is an
/// `InvalidData` error; a torn/corrupt tail frame stops the parse
/// with `had_torn_tail = true` and all prior valid frames kept.
pub(crate) fn read_wal_file(path: &Path) -> io::Result<ParsedWal> {
    let mut file = File::open(path)?;
    let mut header_bytes = [0u8; WAL_HEADER_LEN];
    let header_read = read_up_to(&mut file, &mut header_bytes)?;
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
        wal_epoch: get_u64(&header_bytes, 16),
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
        let header_n = read_up_to(&mut file, &mut frame_header)?;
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
        if read_up_to(&mut file, &mut payload)? < payload_len_usize {
            had_torn_tail = true;
            break;
        }
        let mut trailer = [0u8; 8];
        if read_up_to(&mut file, &mut trailer)? < trailer.len() {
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
    })
}

/// Replays validated frames onto `tree` in order, strictly checking
/// every op's range and UTF-8 boundaries first, and asserting the
/// `(byte_len, doc_hash)` fingerprint after each frame. Any mismatch
/// is `InvalidData` (the partial replay in memory is discarded by
/// the caller; the main file on disk is never touched here).
pub(crate) fn apply_wal_frames(tree: &mut ParagraphTree, frames: &[WalFrame]) -> io::Result<()> {
    for frame in frames {
        for op in &frame.ops {
            let start = usize::try_from(op.start_byte)
                .map_err(|_| invalid_data("WAL op offset overflow"))?;
            let old_len =
                usize::try_from(op.old_len).map_err(|_| invalid_data("WAL op length overflow"))?;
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
        if tree.byte_len() as u64 != frame.after_byte_len || tree.doc_hash() != frame.after_doc_hash
        {
            return Err(invalid_data("WAL frame fingerprint mismatch"));
        }
    }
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
        let total1 = append_wal_frame(
            &drafts_dir,
            draft_id,
            WAL_EPOCH,
            base_len,
            base_hash,
            1,
            &ops1,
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
        append_wal_frame(
            &drafts_dir,
            draft_id,
            WAL_EPOCH,
            base_len,
            base_hash,
            2,
            &ops2,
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
        let ops = vec![ByteReplaceOp {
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
        append_wal_frame(
            &drafts_dir,
            "note.txt",
            WAL_EPOCH,
            base_len,
            base_hash,
            1,
            &ops,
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
            ops: bad_ops,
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
            ops: mid_ops,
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

    #[test]
    fn compact_budget_clamps_to_limits() {
        assert_eq!(wal_compact_budget(0), WAL_COMPACT_MIN_BYTES);
        assert_eq!(wal_compact_budget(64 * 1024), WAL_COMPACT_MIN_BYTES);
        assert_eq!(wal_compact_budget(8 * 1024 * 1024), WAL_COMPACT_MAX_BYTES);
        assert_eq!(wal_compact_budget(1024 * 1024), 128 * 1024);
    }
}
