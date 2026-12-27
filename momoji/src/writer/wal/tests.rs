use super::*;
use crate::writer::paragraph_tree::{ByteReplaceOp, DocHash};
use crate::writer::ParagraphTree;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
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
    let total1 = append_wal_frame(&AppendWalFrameArgs {
        drafts_dir: &drafts_dir,
        draft_id,
        wal_epoch: WAL_EPOCH,
        base_byte_len: base_len,
        base_doc_hash: base_hash,
        lsn: 1,
        ops: &wal_ops1,
        after_byte_len: after1_len,
        after_doc_hash: after1_hash,
        after_visible_chars: after1_visible,
        after_genko_cells: after1_genko,
    })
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
    append_wal_frame(&AppendWalFrameArgs {
        drafts_dir: &drafts_dir,
        draft_id,
        wal_epoch: WAL_EPOCH,
        base_byte_len: base_len,
        base_doc_hash: base_hash,
        lsn: 2,
        ops: &wal_ops2,
        after_byte_len: after2_len,
        after_doc_hash: after2_hash,
        after_visible_chars: after2_visible,
        after_genko_cells: after2_genko,
    })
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
    append_wal_frame(&AppendWalFrameArgs {
        drafts_dir: &drafts_dir,
        draft_id: "note.txt",
        wal_epoch: WAL_EPOCH,
        base_byte_len: base_len,
        base_doc_hash: base_hash,
        lsn: 1,
        ops: &wal_ops,
        after_byte_len: after_len,
        after_doc_hash: wrong_hash,
        after_visible_chars: visible,
        after_genko_cells: genko,
    })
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
    let result = append_wal_frame(&AppendWalFrameArgs {
        drafts_dir: &drafts_dir,
        draft_id: "note.txt",
        wal_epoch: WAL_EPOCH,
        base_byte_len: 0,
        base_doc_hash: DocHash::default(),
        lsn: 2,
        ops: &[],
        after_byte_len: 0,
        after_doc_hash: DocHash::default(),
        after_visible_chars: 0,
        after_genko_cells: 0,
    });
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
    write_slab_frame(&WriteSlabFrameArgs {
        drafts_dir,
        draft_id: "note.txt",
        wal_epoch: epoch,
        slab_capacity: cap,
        base_byte_len: base_len,
        base_doc_hash: base_hash,
        encoded_frame: &encoded,
        write_offset,
        initialize_slab: initialize,
    })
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
    write_slab_frame(&WriteSlabFrameArgs {
        drafts_dir: &drafts_dir,
        draft_id: "note.txt",
        wal_epoch: 1,
        slab_capacity: 128 * 1024,
        base_byte_len: base_tree.byte_len() as u64,
        base_doc_hash: base_tree.doc_hash(),
        encoded_frame: &encoded,
        write_offset: WAL_DATA_OFFSET,
        initialize_slab: true,
    })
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

#[test]
fn wal_io_probe_succeeds_and_cleans_probe_tmp() {
    let drafts_dir = temp_drafts_dir("probe_ok");
    let probe_dir = wal_dir_path(&drafts_dir).join(".probe_tmp");
    run_wal_io_probe(&drafts_dir).unwrap();
    assert!(!probe_dir.exists());
    let _ = fs::remove_dir_all(&drafts_dir);
}

#[test]
fn wal_io_probe_reports_failure_when_wal_root_is_not_a_directory() {
    let drafts_dir = temp_drafts_dir("probe_fail");
    fs::create_dir_all(&drafts_dir).unwrap();
    fs::write(wal_dir_path(&drafts_dir), b"blocking file").unwrap();
    assert!(run_wal_io_probe(&drafts_dir).is_err());
    assert!(!wal_dir_path(&drafts_dir).join(".probe_tmp").exists());
    let _ = fs::remove_dir_all(&drafts_dir);
}
