use super::index::{file_index_metadata, load_index_entries};
use super::*;
use crate::writer::wal;
use momoji_test_support::TestSandbox;

#[test]
fn line_ending_normalization_borrows_or_reuses_input_when_possible() {
    let borrowed_input = String::from("甲\n乙");
    let borrowed = normalize_line_endings(&borrowed_input);
    assert!(matches!(borrowed, Cow::Borrowed(_)));
    assert_eq!(borrowed.as_ptr(), borrowed_input.as_ptr());

    assert_eq!(normalize_line_endings("甲\r\n乙\r丙"), "甲\n乙\n丙");
    assert_eq!(
        normalize_line_endings("甲\r\n乙\r丙").into_owned(),
        "甲\n乙\n丙"
    );
}

#[test]
fn index_sidecar_hits_cache_without_rereading_and_invalidates_on_change() {
    let sandbox = TestSandbox::new("drafts_index_cache");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "原本標題\n本文").unwrap();
    repo.flush_index_best_effort();

    let index_path = dir.join(INDEX_FILE_NAME);
    assert!(index_path.is_file());
    fs::write(dir.join(".index.tsv.tmp"), "ignored").unwrap();
    assert_eq!(repo.summaries().len(), 1);
    assert!(repo.scan_recovery_candidates().is_empty());

    let raw = fs::read_to_string(&index_path).unwrap();
    let cached_line = raw.lines().nth(1).unwrap();
    let fields: Vec<&str> = cached_line.splitn(7, '\t').collect();
    assert_eq!(fields.len(), 7);
    let sentinel = format!(
        "{}\t{}\t{}\t{}\t424242\t{}\t快取哨兵標題",
        fields[0], fields[1], fields[2], fields[3], fields[5]
    );
    fs::write(&index_path, format!("{}\n{}\n", INDEX_HEADER, sentinel)).unwrap();

    let mut reopened = DraftRepository::open(dir);
    assert_eq!(reopened.summaries().len(), 1);
    assert_eq!(reopened.summaries()[0].title_preview, "快取哨兵標題");
    assert_eq!(reopened.summaries()[0].char_count, 424242);
    assert!(reopened.scan_recovery_candidates().is_empty());

    let updated_content = "更新後真實標題\n新的本文內容";
    fs::write(dir.join("note.txt"), updated_content).unwrap();
    reopened.refresh_index();
    let expected = crate::writer::cjk_rules::measure_text(updated_content);
    assert_eq!(reopened.summaries()[0].title_preview, "更新後真實標題");
    assert_eq!(
        reopened.summaries()[0].char_count,
        expected.visible_grapheme_count
    );
    assert_eq!(reopened.summaries()[0].genko_cells, expected.genko_cells);
    assert!(
        load_index_entries(&index_path, INDEX_HEADER).unwrap()["note.txt"]
            .title_preview
            .contains("更新後")
    );
}

#[test]
fn corrupt_index_sidecar_falls_back_gracefully_and_rebuilds() {
    let sandbox = TestSandbox::new("drafts_index_corrupt");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "正確標題\n正確本文").unwrap();
    repo.flush_index_best_effort();

    fs::write(
        dir.join(INDEX_FILE_NAME),
        "# wrong-version\nnote.txt\tbroken\n",
    )
    .unwrap();
    let reopened = DraftRepository::open(dir);
    let expected = crate::writer::cjk_rules::measure_text("正確標題\n正確本文");
    assert_eq!(reopened.summaries()[0].title_preview, "正確標題");
    assert_eq!(
        reopened.summaries()[0].char_count,
        expected.visible_grapheme_count
    );
    let rebuilt = fs::read_to_string(dir.join(INDEX_FILE_NAME)).unwrap();
    assert!(rebuilt.starts_with(&format!("{}\n", INDEX_HEADER)));
    assert!(load_index_entries(&dir.join(INDEX_FILE_NAME), INDEX_HEADER)
        .unwrap()
        .contains_key("note.txt"));
}

#[test]
fn refresh_index_prefers_unflushed_memory_entries_over_stale_sidecar() {
    let sandbox = TestSandbox::new("drafts_index_unflushed_refresh");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "原本標題\n本文").unwrap();
    repo.flush_index_best_effort();

    // Simulate saving an equal-byte-length title update without flushing `.index.tsv`,
    // while the on-disk `.index.tsv` still has the same (size, mtime) with a stale sentinel
    // (matching FAT32's 2-second mtime resolution).
    let updated_content = "更新標題\n本文";
    repo.save_draft("note.txt", updated_content).unwrap();
    let (file_size, mtime_secs, mtime_nanos) =
        file_index_metadata(&fs::metadata(dir.join("note.txt")).unwrap());
    let index_path = dir.join(INDEX_FILE_NAME);
    let sentinel = format!(
        "note.txt\t{}\t{}\t{}\t424242\t999\t哨兵標題",
        file_size, mtime_secs, mtime_nanos
    );
    fs::write(&index_path, format!("{}\n{}\n", INDEX_HEADER, sentinel)).unwrap();

    repo.refresh_index();

    let expected = crate::writer::cjk_rules::measure_text(updated_content);
    assert_eq!(repo.summaries().len(), 1);
    assert_eq!(repo.summaries()[0].title_preview, "更新標題");
    assert_eq!(
        repo.summaries()[0].char_count,
        expected.visible_grapheme_count
    );
    assert_eq!(repo.summaries()[0].genko_cells, expected.genko_cells);
    assert!(repo.index_dirty);

    repo.flush_index_best_effort();
    assert!(!repo.index_dirty);
    assert_eq!(
        load_index_entries(&index_path, INDEX_HEADER).unwrap()["note.txt"].title_preview,
        "更新標題"
    );
}

#[test]
fn save_draft_persists_and_creates_one_backup_per_session() {
    let sandbox = TestSandbox::new("drafts_save");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);

    let s1 = repo.save_draft("note.txt", "第一版").unwrap();
    assert_eq!(s1.char_count, 3);
    assert!(!dir.join("note.txt.tmp").exists());
    assert!(!dir.join("note.txt.bak").exists());

    let s2 = repo.save_draft("note.txt", "第二版内容").unwrap();
    assert_eq!(s2.char_count, 5);
    assert_eq!(
        fs::read_to_string(dir.join("note.txt")).unwrap(),
        "第二版内容"
    );
    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "第一版"
    );
    repo.save_draft("note.txt", "第三版").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "第一版"
    );
    assert!(repo.scan_recovery_candidates().is_empty());
}

#[test]
fn resetting_backup_cycle_refreshes_backup_on_next_change() {
    let sandbox = TestSandbox::new("drafts_backup_cycle");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "第一版").unwrap();
    repo.save_draft("note.txt", "第二版").unwrap();
    repo.reset_backup_cycle();
    repo.save_draft("note.txt", "第三版").unwrap();

    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "第二版"
    );
}

#[test]
fn backup_refreshes_after_the_interval() {
    let sandbox = TestSandbox::new("drafts_backup_interval");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "第一版").unwrap();
    repo.save_draft("note.txt", "第二版").unwrap();
    repo.last_backup_at.insert(
        "note.txt".to_string(),
        Instant::now() - BACKUP_REFRESH_INTERVAL,
    );
    repo.save_draft("note.txt", "第三版").unwrap();

    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "第二版"
    );
}

#[test]
fn empty_main_does_not_replace_nonempty_backup() {
    let sandbox = TestSandbox::new("drafts_preserve_backup");
    let dir = sandbox.root();
    fs::write(dir.join("note.txt"), "").unwrap();
    fs::write(dir.join("note.txt.bak"), "有效備份").unwrap();
    let mut repo = DraftRepository::open(dir);

    repo.save_draft("note.txt", "新原稿").unwrap();

    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "有效備份"
    );
}

#[test]
fn loading_and_recovering_normalizes_crlf_and_lone_cr() {
    let sandbox = TestSandbox::new("drafts_line_endings");
    let dir = sandbox.root();
    fs::write(dir.join("note.txt"), "甲\r\n乙\r丙").unwrap();
    let mut repo = DraftRepository::open(dir);

    let loaded = repo.load_draft("note.txt").unwrap();
    assert_eq!(loaded.content, "甲\n乙\n丙");
    let expected = crate::writer::cjk_rules::measure_text(&loaded.content);
    assert_eq!(loaded.summary.char_count, expected.visible_grapheme_count);
    assert_eq!(loaded.summary.genko_cells, expected.genko_cells);

    fs::write(dir.join("note.txt.tmp"), "丁\r\n戊\r己").unwrap();
    let candidate = repo
        .scan_recovery_candidates()
        .into_iter()
        .find(|candidate| candidate.kind == RecoveryKind::TempFile)
        .unwrap();
    let recovered = repo.apply_recovery(&candidate).unwrap();
    assert_eq!(recovered.content, "丁\n戊\n己");
}

#[test]
fn summary_counts_match_text_metrics() {
    let sandbox = TestSandbox::new("drafts_summary_metrics");
    let dir = sandbox.root();
    let content = "か\u{3099}🇯🇵\n2026";
    let expected = crate::writer::cjk_rules::measure_text(content);
    let mut repo = DraftRepository::open(dir);

    let summary = repo.save_draft("note.txt", content).unwrap();

    assert_eq!(summary.char_count, expected.visible_grapheme_count);
    assert_eq!(summary.genko_cells, expected.genko_cells);
}

#[test]
fn saving_unchanged_content_does_not_rewrite_the_draft() {
    let sandbox = TestSandbox::new("drafts_unchanged");
    let dir = sandbox.root();
    let mut repo = DraftRepository::open(dir);
    repo.save_draft("note.txt", "同じ内容").unwrap();
    let target = dir.join("note.txt");
    let modified = fs::metadata(&target).unwrap().modified().unwrap();

    std::thread::sleep(std::time::Duration::from_millis(20));
    repo.save_draft("note.txt", "同じ内容").unwrap();

    assert_eq!(fs::metadata(&target).unwrap().modified().unwrap(), modified);
    assert!(!dir.join("note.txt.bak").exists());
}

#[test]
fn recovery_detects_missing_main_with_backup() {
    let sandbox = TestSandbox::new("drafts_bak");
    let dir = sandbox.root();
    fs::write(dir.join("lost.txt.bak"), "失われた原稿のバックアップ").unwrap();

    let mut repo = DraftRepository::open(dir);
    let candidates = repo.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
    assert!(candidates[0].main_summary.is_none());

    let rec = repo.apply_recovery(&candidates[0]).unwrap();
    assert_eq!(rec.content, "失われた原稿のバックアップ");
    assert_eq!(
        fs::read_to_string(dir.join("lost.txt")).unwrap(),
        "失われた原稿のバックアップ"
    );
    assert!(repo.scan_recovery_candidates().is_empty());
}

#[test]
fn intentional_empty_main_is_not_recovered_from_older_backup() {
    let sandbox = TestSandbox::new("drafts_intentional_empty");
    let dir = sandbox.root();
    fs::write(dir.join("empty.txt"), "").unwrap();
    fs::write(dir.join("empty.txt.bak"), "以前の長い原稿").unwrap();

    let repo = DraftRepository::open(dir);
    let candidates = repo.scan_recovery_candidates();
    assert!(candidates.is_empty());
}

#[test]
fn existing_nonempty_main_with_backup_is_not_corrupted() {
    let sandbox = TestSandbox::new("drafts_valid_main_backup");
    let dir = sandbox.root();
    fs::write(dir.join("doc.txt"), "現在の原稿").unwrap();
    fs::write(dir.join("doc.txt.bak"), "古い原稿").unwrap();

    let repo = DraftRepository::open(dir);
    assert!(repo.scan_recovery_candidates().is_empty());
}

#[test]
fn staging_write_failure_preserves_existing_tmp() {
    let sandbox = TestSandbox::new("drafts_staging_write_failure");
    let dir = sandbox.root();
    fs::write(dir.join("doc.txt"), "正式版").unwrap();
    fs::write(dir.join("doc.txt.tmp"), "復旧可能な暫定版").unwrap();
    fs::create_dir(dir.join("doc.txt.tmp.save")).unwrap();

    let mut repo = DraftRepository::open(dir);
    assert!(repo.save_draft("doc.txt", "新しい版").is_err());
    assert_eq!(
        fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
        "復旧可能な暫定版"
    );
}

#[test]
fn failed_rename_preserves_recoverable_tmp() {
    let sandbox = TestSandbox::new("drafts_rename_failure");
    let dir = sandbox.root();
    fs::create_dir(dir.join("doc.txt")).unwrap();

    let mut repo = DraftRepository::open(dir);
    assert!(repo.save_draft("doc.txt", "新しい版").is_err());
    assert_eq!(
        fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
        "新しい版"
    );
}

#[test]
fn recovery_detects_temp_conflict_and_ignores_identical_tmp() {
    let sandbox = TestSandbox::new("drafts_tmp");
    let dir = sandbox.root();
    fs::write(dir.join("doc.txt"), "正式版").unwrap();
    fs::write(dir.join("doc.txt.tmp"), "未完了の暫定版").unwrap();
    fs::write(dir.join("same.txt"), "同一内容").unwrap();
    fs::write(dir.join("same.txt.tmp"), "同一内容").unwrap();

    let mut repo = DraftRepository::open(dir);
    let candidates = repo.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].draft_id, "doc.txt");
    assert_eq!(candidates[0].kind, RecoveryKind::TempFile);
    assert!(candidates[0].main_summary.is_some());
    assert!(!dir.join("same.txt.tmp").exists());

    let rec = repo.apply_recovery(&candidates[0]).unwrap();
    assert_eq!(rec.content, "未完了の暫定版");
    assert!(!dir.join("doc.txt.tmp").exists());
    assert_eq!(
        fs::read_to_string(dir.join("doc.txt.bak")).unwrap(),
        "正式版"
    );
}

#[test]
fn deferred_temp_recovery_preserves_existing_tmp_across_saves() {
    let sandbox = TestSandbox::new("drafts_deferred_tmp_preserve");
    let dir = sandbox.root();
    fs::write(dir.join("doc.txt"), "正式版").unwrap();
    fs::write(dir.join("doc.txt.tmp"), "保留すべき暫定版").unwrap();

    let mut repo = DraftRepository::open(dir);
    repo.mark_temp_recovery_deferred("doc.txt");

    repo.save_draft("doc.txt", "編集版1").unwrap();
    repo.save_draft("doc.txt", "編集版2").unwrap();

    assert_eq!(fs::read_to_string(dir.join("doc.txt")).unwrap(), "編集版2");
    assert_eq!(
        fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
        "保留すべき暫定版"
    );
    assert!(!dir.join("doc.txt.tmp.save").exists());

    let reopened = DraftRepository::open(dir);
    let candidates = reopened.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].draft_id, "doc.txt");
    assert_eq!(candidates[0].kind, RecoveryKind::TempFile);
}

#[test]
fn load_draft_tree_and_streaming_refresh_match_legacy_load() {
    let sandbox = TestSandbox::new("drafts_tree_load");
    let dir = sandbox.root();
    fs::write(dir.join("note.txt"), "標題行\r\n本文か\u{3099}\r第三行").unwrap();

    let repo = DraftRepository::open(dir);
    let legacy = repo.load_draft("note.txt").unwrap();
    let streamed = repo.load_draft_tree("note.txt").unwrap();
    assert_eq!(streamed.summary, legacy.summary);
    assert_eq!(streamed.tree.to_string_full(), legacy.content);
    assert_eq!(
        streamed.tree.text_metrics(),
        crate::writer::cjk_rules::measure_text(&legacy.content)
    );

    // Streaming refresh_index rebuilt the same summary from disk.
    let indexed = repo
        .summaries()
        .iter()
        .find(|summary| summary.id == "note.txt")
        .unwrap();
    assert_eq!(indexed.title_preview, legacy.summary.title_preview);
    assert_eq!(indexed.char_count, legacy.summary.char_count);
    assert_eq!(indexed.genko_cells, legacy.summary.genko_cells);
    assert_eq!(
        indexed.last_modified_secs,
        legacy.summary.last_modified_secs
    );

    // Backup streaming load keeps the `<id>.bak` summary identity.
    fs::write(dir.join("note.txt.bak"), "備份標題\r\n備份本文").unwrap();
    let legacy_bak = repo.load_backup("note.txt").unwrap();
    let streamed_bak = repo.load_backup_tree("note.txt").unwrap();
    assert_eq!(streamed_bak.summary, legacy_bak.summary);
    assert_eq!(streamed_bak.tree.to_string_full(), legacy_bak.content);

    // Initial-tree load prefers the requested draft, like the legacy API.
    let mut repo = repo;
    let initial = repo.load_or_create_initial_tree(Some("note.txt")).unwrap();
    assert_eq!(initial.summary.id, "note.txt");
    assert_eq!(initial.tree.to_string_full(), legacy.content);
}

#[test]
fn streaming_scan_removes_equal_tmp_and_reports_differing_tmp() {
    let sandbox = TestSandbox::new("drafts_streaming_tmp_scan");
    let dir = sandbox.root();
    // Main is LF, .tmp is CRLF with identical normalized content.
    fs::write(dir.join("same.txt"), "甲\n乙\n丙").unwrap();
    fs::write(dir.join("same.txt.tmp"), "甲\r\n乙\r丙").unwrap();
    // Differing by one character.
    fs::write(dir.join("diff.txt"), "正式版原稿").unwrap();
    fs::write(dir.join("diff.txt.tmp"), "正式版原稿X").unwrap();
    // Invalid UTF-8 .tmp must be ignored safely.
    fs::write(dir.join("bad.txt"), "正常原稿").unwrap();
    fs::write(dir.join("bad.txt.tmp"), [0xE6, 0xAD, 0xFF]).unwrap();

    let mut repo = DraftRepository::open(dir);
    // Invalid main/tmp handling in refresh must not break indexing.
    let candidates = repo.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1, "candidates={candidates:?}");
    let candidate = &candidates[0];
    assert_eq!(candidate.draft_id, "diff.txt");
    assert_eq!(candidate.kind, RecoveryKind::TempFile);
    let main_expected = crate::writer::cjk_rules::measure_text("正式版原稿");
    let tmp_expected = crate::writer::cjk_rules::measure_text("正式版原稿X");
    let main_summary = candidate.main_summary.as_ref().unwrap();
    assert_eq!(
        main_summary.char_count,
        main_expected.visible_grapheme_count
    );
    assert_eq!(main_summary.genko_cells, main_expected.genko_cells);
    assert_eq!(
        candidate.recovery_summary.char_count,
        tmp_expected.visible_grapheme_count
    );
    assert_eq!(
        candidate.recovery_summary.genko_cells,
        tmp_expected.genko_cells
    );
    assert!(!dir.join("same.txt.tmp").exists(), "equal .tmp removed");
    assert!(
        dir.join("bad.txt.tmp").exists(),
        "invalid .tmp ignored, kept"
    );

    // Streaming recovery applies the .tmp and backs up the old main.
    let recovered = repo.apply_recovery_tree(candidate).unwrap();
    assert_eq!(recovered.tree.to_string_full(), "正式版原稿X");
    assert_eq!(
        fs::read_to_string(dir.join("diff.txt")).unwrap(),
        "正式版原稿X"
    );
    assert_eq!(
        fs::read_to_string(dir.join("diff.txt.bak")).unwrap(),
        "正式版原稿"
    );
    assert!(!dir.join("diff.txt.tmp").exists());
}

#[test]
fn streaming_scan_recovers_corrupt_main_from_backup_without_touching_bak() {
    let sandbox = TestSandbox::new("drafts_streaming_bak_scan");
    let dir = sandbox.root();
    fs::write(dir.join("lost.txt"), [0xFF, 0xFE, 0x41]).unwrap();
    fs::write(dir.join("lost.txt.bak"), "失われた原稿\r\nバックアップ").unwrap();
    let bak_before = fs::read(dir.join("lost.txt.bak")).unwrap();

    let mut repo = DraftRepository::open(dir);
    let candidates = repo.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1, "candidates={candidates:?}");
    assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
    assert!(candidates[0].main_summary.is_none());
    let expected = crate::writer::cjk_rules::measure_text("失われた原稿\nバックアップ");
    assert_eq!(
        candidates[0].recovery_summary.char_count,
        expected.visible_grapheme_count
    );
    assert_eq!(
        candidates[0].recovery_summary.genko_cells,
        expected.genko_cells
    );

    let recovered = repo.apply_recovery_tree(&candidates[0]).unwrap();
    assert_eq!(
        recovered.tree.to_string_full(),
        "失われた原稿\nバックアップ"
    );
    assert_eq!(
        recovered.summary.char_count,
        expected.visible_grapheme_count
    );
    assert_eq!(
        fs::read_to_string(dir.join("lost.txt")).unwrap(),
        "失われた原稿\nバックアップ"
    );
    assert_eq!(
        fs::read(dir.join("lost.txt.bak")).unwrap(),
        bak_before,
        ".bak must never be overwritten by backup recovery"
    );
    assert!(repo.scan_recovery_candidates().is_empty());
}

#[test]
fn apply_recovery_tree_clears_stale_wal_for_temp_and_backup() {
    let sandbox = TestSandbox::new("drafts_recovery_clears_wal");
    let dir = sandbox.root();
    fs::write(dir.join("temp.txt"), "正式版").unwrap();
    fs::write(dir.join("temp.txt.tmp"), "暫定版").unwrap();
    fs::write(dir.join("lost.txt.bak"), "備份版").unwrap();

    let mut repo = DraftRepository::open(dir);
    // Stale WAL files left behind by a failed startup compaction.
    for id in ["temp.txt", "lost.txt"] {
        let wal_path = wal::wal_file_path(dir, id);
        fs::create_dir_all(wal_path.parent().unwrap()).unwrap();
        fs::write(&wal_path, b"stale").unwrap();
    }

    let candidates = repo.scan_recovery_candidates();
    assert_eq!(candidates.len(), 2, "candidates={candidates:?}");
    for candidate in &candidates {
        let recovered = repo.apply_recovery_tree(candidate).unwrap();
        assert_eq!(recovered.summary.id, candidate.draft_id);
        assert!(
            !wal::wal_file_path(dir, &candidate.draft_id).exists(),
            "accepted {:?} recovery must clear its stale .wal",
            candidate.kind
        );
    }
    assert_eq!(fs::read_to_string(dir.join("temp.txt")).unwrap(), "暫定版");
    assert_eq!(fs::read_to_string(dir.join("lost.txt")).unwrap(), "備份版");
}

fn write_append_wal(dir: &Path, id: &str, base: &str, inserted: &str) {
    use crate::writer::paragraph_tree::ByteReplaceOp;
    let base_tree = ParagraphTree::from_str(base);
    let mut after_tree = base_tree.clone();
    after_tree.replace_byte_range(after_tree.byte_len(), after_tree.byte_len(), inserted);
    let ops = vec![ByteReplaceOp {
        start_byte: base_tree.byte_len() as u64,
        old_len: 0,
        inserted: inserted.as_bytes().to_vec(),
    }];
    let metrics = after_tree.text_metrics();
    let wal_ops: Vec<wal::WalOp> = ops.into_iter().map(wal::WalOp::Replace).collect();
    wal::append_wal_frame(&wal::AppendWalFrameArgs {
        drafts_dir: dir,
        draft_id: id,
        wal_epoch: wal::WAL_EPOCH,
        base_byte_len: base_tree.byte_len() as u64,
        base_doc_hash: base_tree.doc_hash(),
        lsn: 1,
        ops: &wal_ops,
        after_byte_len: after_tree.byte_len() as u64,
        after_doc_hash: after_tree.doc_hash(),
        after_visible_chars: u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX),
        after_genko_cells: u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX),
    })
    .unwrap();
}

#[test]
fn wal_reconcile_scenario_a_cleans_stale_wal() {
    let sandbox = TestSandbox::new("wal_reconcile_a");
    let dir = sandbox.root();
    let base = "旧基準です\n";
    let inserted = "圧實済み追加\n";
    let after = format!("{base}{inserted}");
    fs::write(dir.join("note.txt"), &after).unwrap();
    write_append_wal(dir, "note.txt", base, inserted);

    let mut repo = DraftRepository::open(dir);
    assert_eq!(
        repo.take_wal_reconcile_events(),
        vec![WalReconcileEvent::CleanedStale {
            draft_id: "note.txt".to_string()
        }]
    );
    assert!(!wal::wal_file_path(dir, "note.txt").exists());
    assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
}

#[test]
fn wal_reconcile_scenario_b_recovers_and_preserves_tmp() {
    let sandbox = TestSandbox::new("wal_reconcile_b");
    let dir = sandbox.root();
    let base = "基準原稿です\n";
    let inserted = "復元追加です\n";
    let after = format!("{base}{inserted}");
    fs::write(dir.join("note.txt"), base).unwrap();
    fs::write(dir.join("note.txt.tmp"), "保留中の暫定原稿").unwrap();
    write_append_wal(dir, "note.txt", base, inserted);

    let mut repo = DraftRepository::open(dir);
    assert_eq!(
        repo.take_wal_reconcile_events(),
        vec![WalReconcileEvent::Recovered {
            draft_id: "note.txt".to_string(),
            frames_replayed: 1
        }]
    );
    assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
    assert!(!wal::wal_file_path(dir, "note.txt").exists());
    assert_eq!(
        fs::read_to_string(dir.join("note.txt.tmp")).unwrap(),
        "保留中の暫定原稿",
        "existing .tmp recovery candidate must be preserved verbatim"
    );
}

#[test]
fn wal_reconcile_scenario_c_quarantines_external_edit() {
    let sandbox = TestSandbox::new("wal_reconcile_c");
    let dir = sandbox.root();
    let base = "基準原稿です\n";
    let external = "PCで外部編集した原稿\n";
    fs::write(dir.join("note.txt"), external).unwrap();
    write_append_wal(dir, "note.txt", base, "WAL側の追加\n");
    let wal_before = fs::read(wal::wal_file_path(dir, "note.txt")).unwrap();

    let mut repo = DraftRepository::open(dir);
    assert_eq!(
        repo.take_wal_reconcile_events(),
        vec![WalReconcileEvent::QuarantinedConflict {
            draft_id: "note.txt".to_string()
        }]
    );
    assert_eq!(
        fs::read_to_string(dir.join("note.txt")).unwrap(),
        external,
        "externally edited main file must never be overwritten"
    );
    assert!(!wal::wal_file_path(dir, "note.txt").exists());
    let conflict_path = wal::wal_dir_path(dir).join("note.txt.wal.conflict");
    assert_eq!(fs::read(&conflict_path).unwrap(), wal_before);
}

#[test]
fn wal_reconcile_scenario_d_recovers_from_matching_backup() {
    let sandbox = TestSandbox::new("wal_reconcile_d");
    let dir = sandbox.root();
    let base = "備份基準です\n";
    let inserted = "備份から復元追加\n";
    let after = format!("{base}{inserted}");
    fs::write(dir.join("note.txt"), [0xFF, 0xFE, 0x41]).unwrap();
    fs::write(dir.join("note.txt.bak"), base).unwrap();
    write_append_wal(dir, "note.txt", base, inserted);

    let mut repo = DraftRepository::open(dir);
    assert_eq!(
        repo.take_wal_reconcile_events(),
        vec![WalReconcileEvent::RecoveredFromBackup {
            draft_id: "note.txt".to_string(),
            frames_replayed: 1
        }]
    );
    assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
    assert_eq!(
        fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        base,
        ".bak must be preserved byte-for-byte"
    );
    assert!(!wal::wal_file_path(dir, "note.txt").exists());
}

#[test]
fn deferred_temp_recovery_rename_failure_preserves_existing_tmp() {
    let sandbox = TestSandbox::new("drafts_deferred_tmp_rename_failure");
    let dir = sandbox.root();
    fs::create_dir(dir.join("doc.txt")).unwrap();
    fs::write(dir.join("doc.txt.tmp"), "保留すべき暫定版").unwrap();

    let mut repo = DraftRepository::open(dir);
    repo.mark_temp_recovery_deferred("doc.txt");

    assert!(repo.save_draft("doc.txt", "新しい版").is_err());
    assert_eq!(
        fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
        "保留すべき暫定版"
    );
    assert!(!dir.join("doc.txt.tmp.save").exists());
}

#[test]
fn bak_recovery_scan_reuses_valid_index_cache_and_catches_corruption() {
    let sandbox = TestSandbox::new("drafts_bak_index_cache");
    let dir = sandbox.root();
    let main_path = dir.join("doc.txt");
    fs::write(&main_path, "正常な原稿内容です").unwrap();
    fs::write(dir.join("doc.txt.bak"), "古いバックアップ").unwrap();

    // First open builds and flushes `.index.tsv` with the valid main file.
    let first = DraftRepository::open(dir);
    assert!(first.scan_recovery_candidates().is_empty());
    assert!(dir.join(INDEX_FILE_NAME).is_file());

    // Reopen: valid index entry matches metadata, so recovery skips UTF-8 rescan.
    let reopened = DraftRepository::open(dir);
    assert!(reopened.main_file_matches_valid_index("doc.txt", &main_path));
    assert!(reopened.scan_recovery_candidates().is_empty());

    // Corrupt main with invalid UTF-8 and a different byte length to avoid
    // same-jiffy mtime collision: reopen must drop it from the index and
    // report the backup as a recovery candidate.
    fs::write(&main_path, [0xFF, 0xFE, 0x41]).unwrap();
    let corrupted = DraftRepository::open(dir);
    assert!(!corrupted.main_file_matches_valid_index("doc.txt", &main_path));
    let candidates = corrupted.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].draft_id, "doc.txt");
    assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
}

#[test]
fn ruby_titles_strip_markup_and_v1_index_upgrades_to_v2() {
    let sandbox = TestSandbox::new("drafts_ruby_index_v2");
    let dir = sandbox.root();
    let content = "# ｜章題《しょうだい》\n前｜漢字《かんじ》後";
    let note_path = dir.join("ruby.md");
    fs::write(&note_path, content).unwrap();

    // Seed a stale v1 index sidecar with raw/inflated counts.
    let (file_size, mtime_secs, mtime_nanos) =
        file_index_metadata(&fs::metadata(&note_path).unwrap());
    let index_path = dir.join(INDEX_FILE_NAME);
    fs::write(
        &index_path,
        format!(
            "# momoji-draft-index-v1\nruby.md\t{file_size}\t{mtime_secs}\t{mtime_nanos}\t999\t999\t｜章題《しょうだい》\n"
        ),
    )
    .unwrap();

    let repo = DraftRepository::open(dir);
    assert_eq!(repo.summaries().len(), 1);
    let summary = &repo.summaries()[0];
    assert_eq!(summary.title_preview, "章題");
    let expected = crate::writer::cjk_rules::measure_text(content);
    assert_eq!(summary.char_count, expected.visible_grapheme_count);
    assert_eq!(summary.genko_cells, expected.genko_cells);
    assert_eq!(extract_title_preview("ruby.md", content), "章題");

    let rebuilt = fs::read_to_string(&index_path).unwrap();
    assert!(rebuilt.starts_with("# momoji-draft-index-v2\n"));
}

#[test]
fn draft_repository_respects_plain_mode_and_custom_genko_cols() {
    use crate::writer::cjk_rules::{measure_text_with_config, TextMetricsConfig};
    use crate::writer::inline_text::InlineProjectionMode;

    let sandbox = TestSandbox::new("draft_metrics_config");
    let dir = sandbox.root();
    let content = format!("# ｜甲《乙》\n{}\n", "あ".repeat(22));
    fs::write(dir.join("sample.md"), &content).unwrap();

    // Default JA profile keeps exact v2 header.
    let mut repo = DraftRepository::open(dir);
    let ja_summary = repo.summaries()[0].clone();
    assert_eq!(ja_summary.title_preview, "甲");
    let index_path = dir.join(INDEX_FILE_NAME);
    assert!(fs::read_to_string(&index_path)
        .unwrap()
        .starts_with("# momoji-draft-index-v2\n"));

    // Switching to Plain + 25 cols invalidates the index and recomputes counts.
    let custom = TextMetricsConfig {
        projection_mode: InlineProjectionMode::Plain,
        genko_cols: 25,
    };
    repo.set_metrics_config(custom);
    let custom_summary = repo.summaries()[0].clone();
    let expected = measure_text_with_config(&content, custom);
    assert_eq!(custom_summary.title_preview, "｜甲《乙》");
    assert_eq!(custom_summary.char_count, expected.visible_grapheme_count);
    assert_eq!(custom_summary.genko_cells, expected.genko_cells);
    assert_ne!(custom_summary.char_count, ja_summary.char_count);
    assert_ne!(custom_summary.genko_cells, ja_summary.genko_cells);
    assert!(fs::read_to_string(&index_path)
        .unwrap()
        .starts_with("# momoji-draft-index-v2 mode=plain cols=25\n"));

    // Reopening with the same config matches exactly.
    let reopened = DraftRepository::open_with_metrics(dir, custom);
    assert_eq!(reopened.summaries()[0], custom_summary);
}
