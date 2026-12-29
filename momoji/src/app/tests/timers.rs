use super::super::*;
use super::*;
use crate::display::NullDisplay;
use crate::writer::compute_page_numbers;
use std::fs;
use std::time::{Duration, Instant};

fn wal_ready_app(tag: &str) -> (WriterApp, momoji_test_support::TestSandbox, String) {
    let (mut app, root) = test_app(tag);
    app.enable_async_autosave();
    let big = "あ".repeat(90_000);
    app.doc_buffer_mut().set_text(big.clone(), None, true);
    app.mark_doc_dirty();
    assert!(app.flush_and_save_draft_result(false).manuscript_saved());
    assert!(!app.active_document().has_uncompacted_wal());
    assert_eq!(
        app.active_document()
            .base_disk_fingerprint()
            .map(|(len, _)| len),
        Some(big.len() as u64)
    );
    (app, root, big)
}

fn big_dirty_app(tag: &str) -> (WriterApp, momoji_test_support::TestSandbox) {
    let (mut app, root) = test_app(tag);
    app.enable_async_autosave();
    // 270,000 bytes: > 256 KiB (large-file idle trigger applies)
    // and <= 1 MiB (60-second ceiling).
    let big = "あ".repeat(90_000);
    app.doc_buffer_mut().set_text(big, None, true);
    app.mark_doc_dirty();
    // Phase 2: a WAL-eligible doc would autosave at 30s via WAL.
    // Clear the WAL base so these tests keep exercising the
    // Phase 1 adaptive-ceiling path for non-WAL large files.
    app.active_document_mut().clear_wal_base_for_test();
    (app, root)
}

#[test]
fn intermediate_layout_refinement_never_requests_a_repaint() {
    let (mut app, root) = test_app("layout_refinement_refresh_gate");
    let text = (0..520)
        .map(|idx| format!("{idx}:あいうえお\n"))
        .collect::<String>();
    app.doc_buffer_mut().set_text(text, None, true);
    let display = NullDisplay;
    app.render_and_flush(&display, RefreshMode::ForceFull);
    assert!(app.layout_cache_mut().has_unmeasured());

    let first = app.tick_timers();
    assert_eq!(first, RefreshMode::None);
    assert!(app.layout_cache_mut().has_unmeasured());
    while app.layout_cache_mut().has_unmeasured() {
        let mode = app.tick_timers();
        if app.layout_cache_mut().has_unmeasured() {
            assert_eq!(mode, RefreshMode::None);
        } else {
            assert!(matches!(mode, RefreshMode::None | RefreshMode::QualityGc16));
        }
    }
    stop_test_app(app, root);
}

#[test]
fn refinement_synchronizes_a_shorter_buffer_before_slicing() {
    let (mut app, root) = test_app("layout_refinement_buffer_sync");
    let text = (0..520)
        .map(|idx| format!("{idx}:abcdefあいうえお\n"))
        .collect::<String>();
    app.doc_buffer_mut().set_text(text, None, true);
    app.layout_cache_mut()
        .set_layout_key(crate::writer::LayoutKey::vertical(3));
    let pane_id = app.active_pane_id();
    app.workspace.sync_pane_layout_cache(pane_id);
    assert!(app.layout_cache_mut().has_unmeasured());

    app.doc_buffer_mut().set_text("短い", None, false);
    let _ = app.tick_timers();
    assert_eq!(app.layout_cache_mut().total_paras(), 1);
    stop_test_app(app, root);
}

#[test]
fn async_tick_flushes_only_config_and_learning_via_worker() {
    let (mut app, root) = test_app("async_aux_only");
    app.enable_async_autosave();
    app.update_config(|config| config.font_size_px += 2);
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    assert!(app.config_dirty());
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!app.doc_dirty());

    app.advance_virtual_time(Duration::from_secs(31));
    app.tick_timers();
    assert!(
        app.save_worker_is_busy(),
        "auxiliary-only flush must go through the background worker"
    );
    app.drain_in_flight_save();

    assert!(
        !app.config_dirty(),
        "config dirty cleared by worker completion"
    );
    assert!(
        !app.ime.learning_store().unwrap().is_learning_dirty(),
        "learning dirty cleared by worker completion"
    );
    assert!(!app.has_dirty_since());
    assert!(fs::read_to_string(app.config_path())
        .unwrap()
        .contains(&format!("font_size_px={}", app.config().font_size_px)));
    assert!(
        fs::read_to_string(root.root().join("dict").join("learned_freq.tsv"))
            .unwrap()
            .contains("かな\t仮名")
    );
    stop_test_app(app, root);
}

#[test]
fn large_learning_defers_background_flush_to_five_minutes_but_forced_flush_is_immediate() {
    let (mut app, root) = test_app("async_large_learning_defer");
    app.enable_async_autosave();
    let learned_path = root.root().join("dict").join("learned_freq.tsv");
    let store = app.ime.learning_store_mut().unwrap();
    for i in 0..2_001 {
        store.record_selection(&format!("よみ{i}"), &format!("語{i}"));
    }
    assert_eq!(store.learned_count(), 2_001);
    app.doc_buffer_mut().insert("本文");
    app.mark_doc_dirty();

    // At 31s the dirty draft flushes through the worker, but the large
    // learning store must not hitchhike on that job.
    app.advance_virtual_time(Duration::from_secs(31));
    app.tick_timers();
    assert!(app.save_worker_is_busy(), "draft part must submit at 31s");
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(
        app.ime.learning_store().unwrap().is_learning_dirty(),
        "large learning store stays dirty until its 5-minute period"
    );
    assert!(
        !fs::read_to_string(&learned_path)
            .unwrap_or_default()
            .contains("よみ2000\t語2000"),
        "learned_freq.tsv must not be rewritten at 31s"
    );

    // At 300s the background worker finally persists learning.
    app.advance_virtual_time(Duration::from_secs(269));
    app.tick_timers();
    assert!(
        app.save_worker_is_busy(),
        "learning part must submit at 300s"
    );
    app.drain_in_flight_save();
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(fs::read_to_string(&learned_path)
        .unwrap()
        .contains("よみ2000\t語2000"));

    // A forced flush ignores the 5-minute period entirely.
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("よみ追加", "語追加");
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    let result = app.flush_and_save_draft_result(false);
    assert!(result.manuscript_saved());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(fs::read_to_string(&learned_path)
        .unwrap()
        .contains("よみ追加\t語追加"));
    // The forced rewrite must retain the entries the 300s autosave wrote:
    // the two saves interleave without overwriting or losing data.
    let on_disk = fs::read_to_string(&learned_path).unwrap();
    assert!(on_disk.contains("よみ2000\t語2000"));
    assert!(on_disk.contains("よみ追加\t語追加"));
    assert_eq!(app.ime.learning_store().unwrap().learned_count(), 2_002);
    stop_test_app(app, root);
}

#[test]
fn small_learning_never_triggers_a_background_job_before_its_cooldown() {
    let (mut app, root) = big_dirty_app("async_small_learning_no_early_trigger");
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    let learned_path = root.root().join("dict").join("learned_freq.tsv");

    // Large draft edited at t=25s (autosave needs 10s idle or the 60s
    // ceiling); a small-store learning selection lands at t=29s.
    app.advance_virtual_time(Duration::from_secs(25));
    app.doc_buffer_mut().insert("x");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(4));
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());

    // At t=30s neither the draft (only 5s idle) nor learning (1s into
    // its cooldown) is due: the small-store hitchhike must not let the
    // learning dirty flag trigger an early background write.
    app.advance_virtual_time(Duration::from_secs(1));
    app.tick_timers();
    assert!(
        !app.save_worker_is_busy(),
        "fresh small-store learning must not trigger a job at 30s"
    );
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!fs::read_to_string(&learned_path)
        .unwrap_or_default()
        .contains("かな\t仮名"));

    // At t=35s the draft's 10s idle gate fires and the small learning
    // store hitchhikes on that job as before.
    app.advance_virtual_time(Duration::from_secs(5));
    app.tick_timers();
    assert!(app.save_worker_is_busy(), "10s idle must trigger");
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(fs::read_to_string(&draft_path).unwrap().ends_with('x'));
    assert!(fs::read_to_string(&learned_path)
        .unwrap()
        .contains("かな\t仮名"));
    stop_test_app(app, root);
}

#[test]
fn small_learning_freq_updates_at_thirty_seconds_not_before() {
    let (mut app, root) = test_app("small_learning_freq_persist");
    app.enable_async_autosave();
    let learned_path = root.root().join("dict").join("learned_freq.tsv");

    // Persist frequency 1 up front.
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    assert!(app.flush_and_save_draft_result(false).manuscript_saved());
    assert!(fs::read_to_string(&learned_path)
        .unwrap()
        .contains("かな\t仮名\t1\t"));

    // Second selection of the same word plus a draft edit, both at t=0.
    app.doc_buffer_mut().insert("本文");
    app.mark_doc_dirty();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");

    // At t=29s the shared 30s period has not elapsed: the on-disk
    // frequency must still be 1.
    app.advance_virtual_time(Duration::from_secs(29));
    app.tick_timers();
    assert!(!app.save_worker_is_busy());
    let on_disk = fs::read_to_string(&learned_path).unwrap();
    assert!(on_disk.contains("かな\t仮名\t1\t"));
    assert!(!on_disk.contains("かな\t仮名\t2\t"));

    // At t=31s the draft (and hitchhiking small-store learning) flush:
    // the persisted frequency becomes 2.
    app.advance_virtual_time(Duration::from_secs(2));
    app.tick_timers();
    assert!(app.save_worker_is_busy());
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    let on_disk = fs::read_to_string(&learned_path).unwrap();
    assert!(on_disk.contains("かな\t仮名\t2\t"));
    assert!(!on_disk.contains("かな\t仮名\t1\t"));
    stop_test_app(app, root);
}

#[test]
fn repeated_section_moves_persist_byte_for_byte_after_reopen() {
    let (mut app, root) = test_app("repeated_section_moves_persist");
    let mut text = String::new();
    for i in 1..=16 {
        text.push_str(&format!("# 第{i}章\n本文{i}です。\n"));
    }
    app.doc_buffer_mut().set_text(text, None, true);
    app.mark_doc_dirty();

    // Bubble the last section (heading paragraph 30) to the top with
    // 15 consecutive moves.
    let mut target = crate::writer::TreeParaIdx(30);
    for _ in 0..15 {
        target = app
            .doc_buffer_mut()
            .move_section(target, -1)
            .expect("section move must succeed");
    }
    assert_eq!(target, crate::writer::TreeParaIdx(0));
    let expected_text = app.doc_buffer().to_string_full();
    let expected_hash = app.doc_buffer().paragraph_tree().doc_hash();
    assert!(expected_text.starts_with("# 第16章\n"));

    assert!(app.flush_and_save_draft_result(false).manuscript_saved());
    let draft_id = app.current_draft_id().to_string();
    let drafts_dir = root.root().join("drafts");
    let repo = crate::writer::DraftRepository::open(&drafts_dir);
    let rec = repo.load_draft_tree(&draft_id).unwrap();
    assert_eq!(rec.tree.to_string_full(), expected_text);
    assert_eq!(rec.tree.doc_hash(), expected_hash);
    drop(repo);
    stop_test_app(app, root);
}

#[test]
fn big_document_idle_autosaves_ten_seconds_after_thirty_second_gate() {
    let (mut app, root) = big_dirty_app("async_big_idle");
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    assert!(app.doc_buffer().byte_len() > 256 * 1024);

    // Last edit at t=25s; at t=30s the 30s gate is met but the
    // 10s idle condition is not (only 5s idle), so nothing submits.
    app.advance_virtual_time(Duration::from_secs(25));
    app.doc_buffer_mut().insert("x");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(5));
    app.tick_timers();
    assert!(!app.save_worker_is_busy(), "5s idle must not trigger");
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");

    // Stopping for 10s triggers immediately (well before the 60s ceiling).
    app.advance_virtual_time(Duration::from_secs(5));
    app.tick_timers();
    assert!(app.save_worker_is_busy(), "10s idle must trigger");
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(fs::read_to_string(&draft_path).unwrap().ends_with('x'));
    stop_test_app(app, root);
}

#[test]
fn big_document_continuous_typing_forces_save_at_sixty_second_ceiling() {
    let (mut app, root) = big_dirty_app("async_big_ceiling");
    let draft_path = root.root().join("drafts").join(app.current_draft_id());

    for step in 1..=12 {
        app.advance_virtual_time(Duration::from_secs(5));
        app.doc_buffer_mut().insert("x");
        app.mark_doc_dirty();
        app.tick_timers();
        if step < 12 {
            assert!(
                !app.save_worker_is_busy(),
                "typing every 5s must not submit before the ceiling (step {step})"
            );
            assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");
        }
    }
    assert!(
        app.save_worker_is_busy(),
        "60s ceiling must force a save despite continuous typing"
    );
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        app.doc_buffer().text().as_ref()
    );
    stop_test_app(app, root);
}

#[test]
fn draft_tab_defers_index_refresh_while_save_in_flight() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("async_draft_tab_pending");
    app.enable_async_autosave();
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    app.doc_buffer_mut().insert("version1");
    app.mark_doc_dirty();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - crate::app::AUTOSAVE_INTERVAL));
    app.tick_timers();
    assert!(app.save_worker_is_busy());

    // A draft appearing on disk after the cached index was built.
    fs::write(
        root.root().join("drafts").join("other.txt"),
        "外部標題\n本文",
    )
    .unwrap();
    assert!(!app
        .drafts
        .summaries()
        .iter()
        .any(|summary| summary.id == "other.txt"));

    app.set_menu_open(true);
    let mut hw = KoboHardware::detect();
    let refresh = app.apply_menu_action(MenuTouchAction::SelectTab(MenuTab::Draft), &mut hw);
    assert_eq!(refresh, RefreshMode::QualityGc16);
    assert_eq!(app.active_tab(), MenuTab::Draft);
    assert!(app.persistence.draft_index_refresh_pending());
    assert!(
        app.save_worker_is_busy(),
        "opening the Draft tab must not drain/block on the save"
    );
    assert!(!app
        .drafts
        .summaries()
        .iter()
        .any(|summary| summary.id == "other.txt"));

    app.drain_in_flight_save();
    assert!(!app.persistence.draft_index_refresh_pending());
    let other = app
        .drafts
        .summaries()
        .iter()
        .find(|summary| summary.id == "other.txt")
        .expect("deferred refresh must pick up the new draft");
    assert_eq!(other.title_preview, "外部標題");
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1");
    assert!(!app.doc_dirty());
    stop_test_app(app, root);
}

#[test]
fn wal_background_appends_then_lifecycle_flush_compacts() {
    let (mut app, root, big) = wal_ready_app("wal_lifecycle");
    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let wal_path = root
        .root()
        .join("drafts")
        .join(".wal")
        .join(format!("{draft_id}.wal"));
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

    // First edit: 30s tick appends WAL frame 1; main file untouched.
    app.doc_buffer_mut().insert("x");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    assert!(app.save_worker_is_busy());
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_lsn(), 1);
    assert!(wal_path.is_file());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        big,
        "main file must not be rewritten while WAL is active"
    );

    // Second edit: WAL accumulates frame 2.
    app.doc_buffer_mut().insert("y");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(app.active_document().wal_lsn(), 2);
    assert!(!app.doc_dirty());
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

    // Lifecycle boundary (Ctrl+S / suspend / exit path): compaction.
    let result = app.flush_and_save_draft_result(false);
    assert!(result.manuscript_saved());
    assert!(!app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_lsn(), 0);
    assert!(!wal_path.exists());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        app.doc_buffer().text().as_ref()
    );
    stop_test_app(app, root);
}

#[test]
fn wal_undo_back_to_base_clears_wal_without_rewriting_main_or_bak() {
    let (mut app, root, big) = wal_ready_app("wal_undo_base");
    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let bak_path = root.root().join("drafts").join(format!("{draft_id}.bak"));
    let wal_path = root
        .root()
        .join("drafts")
        .join(".wal")
        .join(format!("{draft_id}.wal"));
    let bak_before = fs::read(&bak_path).unwrap();

    app.doc_buffer_mut().insert("x");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(app.active_document().wal_lsn(), 1);
    assert!(wal_path.is_file());

    // Undo to the exact on-disk base content, then let the next
    // 30s tick run: ClearedToBase must drop the WAL with zero
    // main-file (and zero backup) writes.
    assert!(app.doc_buffer_mut().undo());
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(!app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_lsn(), 0);
    assert!(!wal_path.exists());
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);
    assert_eq!(fs::read(&bak_path).unwrap(), bak_before);
    stop_test_app(app, root);
}

#[test]
fn wal_emergency_append_preserves_edits_when_compaction_fails() {
    let (mut app, root, big) = wal_ready_app("wal_emergency");
    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let wal_path = root
        .root()
        .join("drafts")
        .join(".wal")
        .join(format!("{draft_id}.wal"));
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{draft_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();

    app.doc_buffer_mut().insert("z");
    app.mark_doc_dirty();
    let result = app.flush_and_save_draft_result(false);
    // Compaction failed: the suspend guard must still see failure…
    assert!(!result.manuscript_saved());
    assert!(app.doc_dirty());
    assert!(app.save_error_notice().is_some());
    // …while the emergency WAL frame preserves the latest edit.
    assert!(app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_lsn(), 1);
    assert!(wal_path.is_file());
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

    fs::remove_dir(&blocker).unwrap();
    stop_test_app(app, root);
}

#[test]
fn wal_compaction_failure_after_wal_save_keeps_dirty_and_error_notice() {
    let (mut app, root, _big) = wal_ready_app("wal_compaction_failure");
    let draft_id = app.current_draft_id().to_string();

    // Background WAL append succeeds: frame 1 lands, the document is
    // clean and its content equals the last saved (WAL) state.
    app.doc_buffer_mut().insert("x");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    assert!(app.save_worker_is_busy());
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_lsn(), 1);
    assert!(app.is_saved_state());

    // No further editing: a lifecycle flush now tries to compact the
    // WAL into the main file, but the `.tmp.save` blocker makes the
    // compaction fail. The failure must stay visible — neither the
    // flush post-processing nor a later autosave tick may wash the
    // dirty flag and error notice away just because the WAL content
    // matches the saved state.
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{draft_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();
    let result = app.flush_and_save_draft_result(false);
    assert!(!result.manuscript_saved());
    assert!(app.doc_dirty());
    assert!(app.save_error_notice().is_some());

    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    assert!(app.doc_dirty());
    assert!(app.save_error_notice().is_some());

    fs::remove_dir(&blocker).unwrap();
    stop_test_app(app, root);
}

#[test]
fn outline_move_section_on_large_doc_uses_compact_swap_blocks_wal_and_replays() {
    let (mut app, root) = test_app("wal_swap_e2e");
    app.enable_async_autosave();
    let chapter_a_body = "甲の本文です。\n".repeat(6000);
    let chapter_b_body = "乙の本文です。\n".repeat(6000);
    let big = format!("# 第一章\n{chapter_a_body}# 第二章\n{chapter_b_body}");
    assert!(big.len() > 256 * 1024, "big.len={}", big.len());
    app.doc_buffer_mut().set_text(big.clone(), None, true);
    app.mark_doc_dirty();
    assert!(app.flush_and_save_draft_result(false).manuscript_saved());

    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let wal_path = root
        .root()
        .join("drafts")
        .join(".wal")
        .join(format!("{draft_id}.wal"));
    let drafts_dir = root.root().join("drafts");

    // Move the whole second chapter above the first (paragraph
    // 6001 is "# 第二章": heading A + 6000 body paras precede it),
    // then make a one-character edit after the swap.
    assert_eq!(
        app.doc_buffer_mut()
            .move_section(crate::writer::TreeParaIdx(6001), -1),
        Some(crate::writer::TreeParaIdx(0))
    );
    app.doc_buffer_mut().insert("!");
    app.mark_doc_dirty();
    let expected_text = app.doc_buffer().to_string_full();
    let expected_hash = app.doc_buffer().paragraph_tree().doc_hash();

    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    assert!(app.save_worker_is_busy());
    app.drain_in_flight_save();
    assert!(!app.doc_dirty());
    assert!(app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_epoch(), 1);
    assert_eq!(app.active_document().wal_lsn(), 1);
    let wal_frame_bytes = app.active_document().wal_write_offset() - 1024;
    assert!(
        wal_frame_bytes < 512,
        "swap WAL frame must stay tiny, got {wal_frame_bytes} bytes"
    );
    assert!(app.doc_buffer().pending_swaps_snapshot().is_empty());
    assert!(wal_path.is_file());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        big,
        "main file must not be compacted by the WAL append"
    );

    // Simulate power loss: drop the app without any lifecycle
    // flush, then reopen the repository — startup reconciliation
    // must replay SwapBlocks + the edit and compact the main file.
    app.bt.shutdown(Duration::from_secs(2));
    drop(app);
    let mut repo = crate::writer::DraftRepository::open(&drafts_dir);
    let events = repo.take_wal_reconcile_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            crate::writer::WalReconcileEvent::Recovered {
                frames_replayed: 1,
                ..
            }
        )),
        "events={events:?}"
    );
    let rec = repo.load_draft_tree(&draft_id).unwrap();
    assert_eq!(rec.tree.to_string_full(), expected_text);
    assert_eq!(rec.tree.doc_hash(), expected_hash);
    assert!(!wal_path.exists());
    drop(repo);
    drop(root);
}

#[test]
fn slab_overflow_compacts_and_flips_epoch_in_place_reusing_same_slab() {
    let (mut app, root, _big) = wal_ready_app("wal_slab_overflow");
    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let wal_path = root
        .root()
        .join("drafts")
        .join(".wal")
        .join(format!("{draft_id}.wal"));

    // 64 tiny edits fill epoch 1's frame allowance.
    for i in 0..64 {
        app.doc_buffer_mut().insert("x");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(app.active_document().wal_epoch(), 1, "iter {i}");
        assert_eq!(app.active_document().wal_lsn(), i + 1, "iter {i}");
        assert!(!app.doc_dirty(), "iter {i}");
    }
    let slab_capacity = app.active_document().wal_slab_capacity();
    assert!(slab_capacity >= 128 * 1024);
    assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);

    // The 65th edit hits the frame ceiling: background compaction
    // rewrites the main file and flips the SAME slab to epoch 2.
    app.doc_buffer_mut().insert("y");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(app.active_document().wal_epoch(), 2);
    assert_eq!(app.active_document().wal_lsn(), 0);
    assert_eq!(app.active_document().wal_write_offset(), 1024);
    assert_eq!(app.active_document().wal_slab_capacity(), slab_capacity);
    assert!(wal_path.is_file(), "slab must be reused, not deleted");
    assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        app.doc_buffer().text().as_ref()
    );

    // The next edit writes epoch-2 LSN 1 into the same slab.
    app.doc_buffer_mut().insert("z");
    app.mark_doc_dirty();
    app.advance_virtual_time(Duration::from_secs(30));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(app.active_document().wal_epoch(), 2);
    assert_eq!(app.active_document().wal_lsn(), 1);
    assert!(app.active_document().wal_write_offset() > 1024);
    assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);

    // Lifecycle flush removes the slab entirely.
    let result = app.flush_and_save_draft_result(false);
    assert!(result.manuscript_saved());
    assert!(!app.active_document().has_uncompacted_wal());
    assert_eq!(app.active_document().wal_epoch(), 0);
    assert!(!wal_path.exists());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        app.doc_buffer().text().as_ref()
    );
    stop_test_app(app, root);
}

#[test]
fn converged_refinement_updates_cursor_page_when_total_pages_are_unchanged() {
    let (mut app, root) = test_app("layout_refinement_cursor_page");
    let mut paragraph_starts = Vec::new();
    let mut text = String::new();
    for idx in 0..201 {
        paragraph_starts.push(text.len());
        if idx < 50 {
            text.push_str("abcdef\n");
        } else if (150..200).contains(&idx) {
            text.push_str("か\u{3099}か\u{3099}か\u{3099}\n");
        } else {
            text.push_str("あ\n");
        }
    }
    app.doc_buffer_mut().set_text(text, None, true);
    app.doc_buffer_mut()
        .move_cursor(paragraph_starts[100], false);
    app.layout_cache_mut()
        .set_layout_key(crate::writer::LayoutKey::vertical(3));
    let pane_id = app.active_pane_id();
    app.workspace.sync_pane_layout_cache(pane_id);
    let units_per_page = 2;
    let cursor = app.doc_buffer().cursor();
    let cursor_start = {
        let (pane, doc) = app.workspace.active_pane_and_doc_mut();
        pane.layout_cache_mut().cursor_start_unit_buf(
            &doc.buffer,
            cursor,
            units_per_page,
            &mut app.fonts,
        )
    };
    let old_total_units = app.layout_cache_mut().total_units();
    app.viewport_mut().seed_window_for_test(
        units_per_page,
        cursor_start,
        cursor_start,
        old_total_units,
    );
    let (old_disp, old_per_page, old_total) = app.viewport().page_window();
    let old_pages = compute_page_numbers(old_disp, old_per_page, old_total);

    let mut final_refresh = None;
    for _ in 0..8 {
        let mode = app.tick_timers();
        if !app.layout_cache_mut().has_unmeasured() {
            final_refresh = Some(mode);
            break;
        }
    }
    assert!(!app.layout_cache_mut().has_unmeasured());
    assert_eq!(app.layout_cache_mut().total_units(), old_total_units);
    let (new_disp, new_per_page, new_total) = app.viewport().page_window();
    let new_pages = compute_page_numbers(new_disp, new_per_page, new_total);
    assert_eq!(new_pages.1, old_pages.1);
    assert_ne!(new_pages.0, old_pages.0);
    assert_eq!(final_refresh, Some(RefreshMode::QualityGc16));
    stop_test_app(app, root);
}

#[test]
fn needs_fast_timer_tick_reflects_active_timers_and_idle_state() {
    let (mut app, root) = test_app("needs_fast_timer_tick");
    let display = NullDisplay;
    app.doc_buffer_mut().set_text("短い原稿", None, true);
    app.render_and_flush(&display, RefreshMode::ForceFull);
    assert!(!app.needs_fast_timer_tick());

    // Transient status notice keeps the loop on the fast timer.
    app.set_notice("保存しました");
    assert!(app.needs_fast_timer_tick());
    app.advance_virtual_time(Duration::from_secs(10));
    let _ = app.tick_timers();
    assert!(!app.needs_fast_timer_tick());

    // Bluetooth menu tab needs fast polling; other tabs / closed menu do not.
    app.set_menu_open(true);
    app.set_active_tab(MenuTab::Bluetooth);
    assert!(app.needs_fast_timer_tick());
    app.set_active_tab(MenuTab::Draft);
    assert!(!app.needs_fast_timer_tick());
    app.set_menu_open(false);
    assert!(!app.needs_fast_timer_tick());

    // Pending display retry keeps the loop fast until cleared.
    let now = app.now();
    app.display.force_display_retry_due(now);
    assert!(app.needs_fast_timer_tick());
    let _ = app.tick_timers();
    assert!(!app.needs_fast_timer_tick());

    // Unmeasured layout keeps the loop fast until refinement converges.
    let text = (0..520)
        .map(|idx| format!("{idx}:あいうえお\n"))
        .collect::<String>();
    app.doc_buffer_mut().set_text(text, None, true);
    app.render_and_flush(&display, RefreshMode::ForceFull);
    assert!(app.layout_cache_mut().has_unmeasured());
    assert!(app.needs_fast_timer_tick());
    while app.layout_cache_mut().has_unmeasured() {
        let _ = app.tick_timers();
    }
    assert!(!app.needs_fast_timer_tick());

    stop_test_app(app, root);
}

fn push_test_recovery(app: &mut WriterApp, draft_id: &str) {
    app.pending_recoveries
        .push(crate::writer::RecoveryCandidate {
            draft_id: draft_id.to_string(),
            kind: crate::writer::RecoveryKind::TempFile,
            recovery_path: std::path::PathBuf::from(format!("{draft_id}.tmp")),
            recovery_summary: crate::writer::DraftSummary {
                id: draft_id.to_string(),
                file_name: draft_id.to_string(),
                title_preview: "preview".to_string(),
                char_count: 3,
                genko_cells: 3,
                last_modified_secs: 0,
            },
            main_summary: None,
        });
}

fn show_test_pairing_prompt(app: &WriterApp) {
    let sink = app.bt.pairing_sink();
    let fixture = momoji_test_support::pairing_prompt("android_confirm_042815");
    sink.show(crate::kernel::PairingPrompt {
        id: sink.next_prompt_id(),
        kind: crate::kernel::PairingPromptKind::ConfirmPasskey,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });
}

#[test]
fn timer_notice_expiry_and_autosave_repaints_respect_non_menu_modals() {
    // 1. Notice expiry clears status_notice but suppresses repaint under Recovery and Pairing.
    let (mut app, root) = test_app("timer_notice_non_menu_modals");
    push_test_recovery(&mut app, "rec_notice.txt");
    assert!(app.has_any_modal());
    app.set_notice("一時通知");
    app.advance_virtual_time(Duration::from_secs(10));
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(app.status_notice.is_none());

    app.pending_recoveries.clear();
    show_test_pairing_prompt(&app);
    assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);
    app.set_notice("ペア通知");
    app.advance_virtual_time(Duration::from_secs(10));
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(app.status_notice.is_none());
    stop_test_app(app, root);

    // 2. Sync autosave failure & recovery under RecoveryModal still persist and clear
    // save_error_notice while suppressing background QualityGc16 repaints.
    let (mut app, root) = test_app("timer_sync_autosave_recovery_modal");
    let draft_id = app.current_draft_id().to_string();
    let draft_path = root.root().join("drafts").join(&draft_id);
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{draft_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();
    push_test_recovery(&mut app, "rec_sync.txt");

    app.doc_buffer_mut().insert("saved under modal");
    app.mark_doc_dirty();
    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(app.doc_dirty());
    assert!(app.save_error_notice().is_some());

    fs::remove_dir(&blocker).unwrap();
    app.persistence.clear_flush_retry_after();
    app.advance_virtual_time(Duration::from_secs(1));
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        "saved under modal"
    );
    stop_test_app(app, root);

    // 3. Async autosave completion under RecoveryModal saves the draft and suppresses repaint.
    let (mut app, root) = test_app("timer_async_autosave_recovery_modal");
    app.enable_async_autosave();
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    push_test_recovery(&mut app, "rec_async.txt");

    app.doc_buffer_mut().insert("async under modal");
    app.mark_doc_dirty();
    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(app.save_worker_is_busy());
    // Wait for the background worker directly so we can inspect tick_timers()'s refresh mode.
    let mut done = None;
    for _ in 0..200 {
        if let Some(d) = app.persistence.try_recv_done() {
            done = Some(d);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let done = done.expect("async save worker must finish");
    assert_eq!(app.apply_async_save_done(done), RefreshMode::None);
    assert!(!app.doc_dirty());
    assert_eq!(
        fs::read_to_string(&draft_path).unwrap(),
        "async under modal"
    );
    stop_test_app(app, root);
}
