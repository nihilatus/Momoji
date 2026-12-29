use super::super::*;
use super::*;
use crate::app::persistence::FlushOptions;

#[test]
fn config_changes_are_deferred_and_reverting_to_saved_values_clears_dirty() {
    let (mut app, root) = test_app("config_dirty");
    let saved_font_size = app.config().font_size_px;

    app.update_config(|config| {
        config.brightness = Some(60);
        config.font_size_px = saved_font_size + 2;
        config.ime.native_mode = false;
    });
    assert!(app.config_dirty());
    assert!(!app.config_path().exists());

    app.update_config(|config| {
        config.brightness = None;
        config.font_size_px = saved_font_size;
        config.ime.native_mode = true;
    });
    assert!(!app.config_dirty());
    assert!(!app.has_dirty_since());

    app.update_config(|config| config.font_size_px = saved_font_size);
    assert!(!app.config_dirty());
    assert!(!app.config_path().exists());
    stop_test_app(app, root);
}

#[test]
fn first_edit_after_idle_waits_for_a_full_autosave_period() {
    let (mut app, root) = test_app("autosave_period");
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    app.active_document_mut().set_dirty_since_for_test(None);
    app.doc_buffer_mut().insert("first");
    app.mark_doc_dirty();

    app.tick_timers();
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");
    assert!(app.doc_dirty());

    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers();
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "first");
    assert!(!app.doc_dirty());
    stop_test_app(app, root);
}

#[test]
fn flushing_an_edit_undone_to_the_saved_content_skips_disk_write() {
    let (mut app, root) = test_app("undo_to_saved");
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    let modified = fs::metadata(&draft_path).unwrap().modified().unwrap();
    app.doc_buffer_mut().insert("temporary");
    app.mark_doc_dirty();
    assert!(app.doc_buffer_mut().undo());
    app.mark_doc_dirty();

    assert!(app.flush_all_dirty(FlushOptions::forced(false)));
    assert!(!app.doc_dirty());
    assert_eq!(
        fs::metadata(&draft_path).unwrap().modified().unwrap(),
        modified
    );
    assert!(!draft_path.with_extension("txt.bak").exists());
    stop_test_app(app, root);
}

#[test]
fn async_autosave_preserves_dirty_when_user_edits_during_inflight_save() {
    let (mut app, root) = test_app("async_inflight_edit");
    app.enable_async_autosave();
    let draft_path = root.root().join("drafts").join(app.current_draft_id());

    app.doc_buffer_mut().insert("version1");
    app.mark_doc_dirty();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers(); // submits snapshot "version1" to the worker

    // Type while the background write is (or may be) in flight.
    app.doc_buffer_mut().insert("X");
    app.mark_doc_dirty();
    app.drain_in_flight_save();

    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1");
    assert!(app.doc_dirty(), "in-flight edit must not be swallowed");

    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1X");
    assert!(!app.doc_dirty());
    stop_test_app(app, root);
}

#[test]
fn sync_save_and_draft_switch_drain_inflight_async_save_safely() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("async_drain_switch");
    app.enable_async_autosave();
    let first_id = app.current_draft_id().to_string();
    let first_path = root.root().join("drafts").join(&first_id);
    app.drafts.save_draft("other.txt", "other-content").unwrap();

    app.doc_buffer_mut().insert("draft-one");
    app.mark_doc_dirty();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers(); // background job in flight for draft-one

    // Ctrl+S-style synchronous flush must fence the background writer.
    let flush = app.flush_and_save_draft_result(false);
    assert!(flush.manuscript_saved());
    assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one");

    // SelectDraft must also drain before switching buffers.
    app.doc_buffer_mut().insert("-more");
    app.mark_doc_dirty();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers();
    let mut hw = KoboHardware::detect();
    app.apply_menu_action(
        MenuTouchAction::SelectDraft("other.txt".to_string()),
        &mut hw,
    );
    assert_eq!(app.current_draft_id(), "other.txt");
    assert_eq!(app.doc_buffer().text().as_ref(), "other-content");
    assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one-more");
    stop_test_app(app, root);
}

#[test]
fn async_autosave_failure_sets_error_notice_and_recovers_on_retry() {
    let (mut app, root) = test_app("async_failure_retry");
    app.enable_async_autosave();
    let draft_path = root.root().join("drafts").join(app.current_draft_id());
    let staging_blocker = root
        .root()
        .join("drafts")
        .join(format!("{}.tmp.save", app.current_draft_id()));
    fs::create_dir(&staging_blocker).unwrap();

    app.doc_buffer_mut().insert("will fail");
    app.mark_doc_dirty();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers();
    app.drain_in_flight_save();
    assert!(app.doc_dirty());
    assert!(app.save_error_notice().is_some());
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");

    fs::remove_dir(&staging_blocker).unwrap();
    app.persistence.clear_flush_retry_after();
    app.active_document_mut()
        .set_dirty_since_for_test(Some(Instant::now() - AUTOSAVE_INTERVAL));
    app.tick_timers();
    app.drain_in_flight_save();
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), "will fail");
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    stop_test_app(app, root);
}

#[test]
fn unified_flush_persists_draft_learning_and_config_then_clears_dirty() {
    let (mut app, root) = test_app("flush_all");
    app.doc_buffer_mut().insert("manuscript");
    app.mark_doc_dirty();
    app.update_config(|config| config.font_size_px += 2);
    let store = app.ime.learning_store_mut().unwrap();
    store.record_selection("かな", "仮名");
    store.record_bigram_selection("音楽を", "きく", "聴く");

    assert!(app.flush_all_dirty(FlushOptions::forced(false)));
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(app.current_draft_id())).unwrap(),
        "manuscript"
    );
    assert!(
        fs::read_to_string(root.root().join("dict").join("learned_freq.tsv"))
            .unwrap()
            .contains("かな\t仮名")
    );
    assert!(
        fs::read_to_string(root.root().join("dict").join("learned_bigram.tsv"))
            .unwrap()
            .contains("音楽を\tきく\t聴く")
    );
    assert!(fs::read_to_string(app.config_path())
        .unwrap()
        .contains(&format!("font_size_px={}", app.config().font_size_px)));
    assert!(!app.doc_dirty());
    assert!(!app.config_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!app.has_dirty_since());
    stop_test_app(app, root);
}

#[test]
fn async_autosave_persists_bigram_learning_file() {
    let (mut app, root) = test_app("async_bigram_save");
    app.enable_async_autosave();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_bigram_selection("音楽を", "きく", "聴く");

    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    app.tick_timers();
    app.drain_in_flight_save();

    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!root.root().join("dict").join("learned_freq.tsv").exists());
    assert!(
        fs::read_to_string(root.root().join("dict").join("learned_bigram.tsv"))
            .unwrap()
            .contains("音楽を\tきく\t聴く")
    );
    stop_test_app(app, root);
}

#[test]
fn async_autosave_bigram_only_skips_unigram_write_and_retains_dirty_on_bigram_error() {
    let (mut app, root) = test_app("async_bigram_only_isolation");
    app.enable_async_autosave();
    let dict_dir = root.root().join("dict");
    let learned_path = dict_dir.join("learned_freq.tsv");
    let bigram_path = dict_dir.join("learned_bigram.tsv");

    // 1. Blocking learned_freq.tsv with a directory must not prevent a
    // bigram-only async autosave from succeeding and clearing dirty.
    fs::create_dir(&learned_path).unwrap();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_bigram_selection("音楽を", "きく", "聴く");
    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    app.tick_timers();
    app.drain_in_flight_save();

    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(fs::read_to_string(&bigram_path)
        .unwrap()
        .contains("音楽を\tきく\t聴く"));
    fs::remove_dir(&learned_path).unwrap();

    // 2. Blocking learned_bigram.tsv with a directory must fail the
    // bigram-only async autosave and keep learning dirty.
    fs::remove_file(&bigram_path).unwrap();
    fs::create_dir(&bigram_path).unwrap();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_bigram_selection("話を", "きく", "聞く");
    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    app.tick_timers();
    app.drain_in_flight_save();

    assert!(app.ime.learning_store().unwrap().is_learning_dirty());

    fs::remove_dir(&bigram_path).unwrap();
    assert!(app
        .ime
        .learning_store_mut()
        .unwrap()
        .flush_learning_now()
        .is_ok());
    stop_test_app(app, root);
}

#[test]
fn advance_virtual_time_shifts_learning_dirty_since_without_premature_autosave() {
    let (mut app, root) = test_app("virtual_time_learning");
    app.advance_virtual_time(Duration::from_secs(100));

    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(
        app.ime.learning_store().unwrap().is_learning_dirty(),
        "learning made after advancing 100s must not flush prematurely"
    );
    assert!(!root.root().join("dict/learned_freq.tsv").exists());

    app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
    app.tick_timers();
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(
        fs::read_to_string(root.root().join("dict/learned_freq.tsv"))
            .unwrap()
            .contains("かな\t仮名")
    );
    stop_test_app(app, root);
}

#[test]
fn learning_dirty_clock_pins_first_dirty_and_restarts_after_inflight_save() {
    use crate::writer::save_worker::{LearningSaveDone, SaveJobDone};

    let (mut app, root) = test_app("learning_clock_semantics");
    app.freeze_sim_clock();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    app.observe_learning_dirty();
    let t0 = app.persistence.learning_dirty_since().unwrap();

    // Repeated selections while already dirty must not reset the quiet timer.
    app.advance_virtual_time(Duration::from_secs(10));
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かんじ", "漢字");
    app.observe_learning_dirty();
    assert_eq!(app.persistence.learning_dirty_since(), Some(t0));

    // Snapshot rev1, then record new learning before rev1's save completes:
    // completing rev1 must leave learning dirty and restart the timer at `now`.
    let rev1 = app.ime.learning_store().unwrap().learning_revision();
    app.advance_virtual_time(Duration::from_secs(5));
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("もじ", "文字");
    let completion_now = app.now();
    app.apply_async_save_done(SaveJobDone {
        draft: None,
        learning: Some(LearningSaveDone {
            revision: rev1,
            result: Ok(()),
        }),
        config: None,
    });
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    assert_eq!(app.persistence.learning_dirty_since(), Some(completion_now));

    // Completing the newest revision clears both dirty state and timer.
    let rev2 = app.ime.learning_store().unwrap().learning_revision();
    app.apply_async_save_done(SaveJobDone {
        draft: None,
        learning: Some(LearningSaveDone {
            revision: rev2,
            result: Ok(()),
        }),
        config: None,
    });
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert_eq!(app.persistence.learning_dirty_since(), None);
    stop_test_app(app, root);
}

#[test]
fn body_candidate_bar_pick_observes_learning_dirty_immediately() {
    use crate::ime::ImePhase;
    use crate::kernel::{HardwareKeyStroke, KeyCode};
    use crate::ui::writer_view::CandidateTapAction;

    let (mut app, root) = test_app("touch_candidate_pick_learning_clock");
    app.freeze_sim_clock();
    app.advance_virtual_time(Duration::from_secs(42));
    for key in [KeyCode::K, KeyCode::A, KeyCode::Space, KeyCode::Space] {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert_eq!(app.persistence.learning_dirty_since(), None);

    let expected_now = app.now();
    assert!(app
        .apply_candidate_bar_tap(CandidateTapAction::PickCandidate(0))
        .is_some());
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    assert_eq!(app.persistence.learning_dirty_since(), Some(expected_now));
    stop_test_app(app, root);
}

#[test]
fn unified_flush_retains_only_the_failed_config_dirty_flag() {
    let (mut app, root) = test_app("flush_failure");
    fs::create_dir(app.config_path()).unwrap();
    app.doc_buffer_mut().insert("saved despite config error");
    app.mark_doc_dirty();
    app.update_config(|config| config.font_size_px += 2);

    assert!(!app.flush_all_dirty(FlushOptions::forced(false)));
    assert!(!app.doc_dirty());
    assert!(app.config_dirty());
    assert!(app.has_dirty_since());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(app.current_draft_id())).unwrap(),
        "saved despite config error"
    );
    stop_test_app(app, root);
}

#[test]
fn unified_flush_keeps_learning_dirty_when_learning_file_cannot_be_replaced() {
    let (mut app, root) = test_app("learning_failure");
    let learning_path = root.root().join("dict").join("learned_freq.tsv");
    fs::create_dir(&learning_path).unwrap();
    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");

    assert!(!app.flush_all_dirty(FlushOptions::forced(false)));
    assert!(app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(app.has_dirty_since());

    fs::remove_dir(&learning_path).unwrap();
    assert!(app
        .ime
        .learning_store_mut()
        .unwrap()
        .flush_learning_now()
        .is_ok());
    stop_test_app(app, root);
}

#[test]
fn exit_requests_record_manual_and_low_battery_reasons() {
    let (mut manual_app, manual_root) = test_app("manual_exit_reason");
    manual_app.request_exit(ExitReason::ReturnToKobo);
    assert!(manual_app.exit_requested());
    assert_eq!(manual_app.exit_reason(), Some(ExitReason::ReturnToKobo));
    stop_test_app(manual_app, manual_root);

    let (mut low_battery_app, low_battery_root) = test_app("low_battery_exit_reason");
    low_battery_app.request_exit(ExitReason::LowBattery);
    assert!(low_battery_app.exit_requested());
    assert_eq!(low_battery_app.exit_reason(), Some(ExitReason::LowBattery));
    stop_test_app(low_battery_app, low_battery_root);
}

#[test]
fn auxiliary_persistence_failure_does_not_block_draft_switch_new_draft_recovery_or_exit() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    // 1. momoji.conf 書き込み不能時: 原稿保存は成功扱いとなり、切替・新規・手動保存・終了を阻まない
    let (mut app, root) = test_app("aux_failure_config");
    let mut hw = KoboHardware::detect();
    let original_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "別原稿").unwrap();
    fs::create_dir(app.config_path()).unwrap();

    app.doc_buffer_mut().insert("第一原稿の本文");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    let refresh = app.apply_menu_action(
        MenuTouchAction::SelectDraft("other.txt".to_string()),
        &mut hw,
    );
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(!app.menu_open());
    assert_eq!(app.current_draft_id(), "other.txt");
    assert_eq!(app.doc_buffer().text(), "別原稿");
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(&original_id)).unwrap(),
        "第一原稿の本文"
    );
    let select_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
    assert!(select_notice.contains("設定の保存失敗"));
    assert!(select_notice.contains("原稿は保存済"));

    app.doc_buffer_mut().insert("追記");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    let refresh = app.apply_menu_action(MenuTouchAction::SaveCurrentDraft, &mut hw);
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(!app.menu_open());
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
        "別原稿追記"
    );
    let save_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
    assert!(save_notice.contains("保存しました"));
    assert!(save_notice.contains("設定の保存失敗"));
    assert!(!save_notice.contains("保存に失敗しました"));

    app.doc_buffer_mut().insert("さらに追記");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    let prev_id = app.current_draft_id().to_string();
    let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(!app.menu_open());
    assert_ne!(app.current_draft_id(), prev_id);
    assert_eq!(app.doc_buffer().text(), "");
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(&prev_id)).unwrap(),
        "別原稿追記さらに追記"
    );
    let new_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
    assert!(new_notice.starts_with("新規原稿:"));
    assert!(new_notice.contains("設定の保存失敗"));

    app.doc_buffer_mut().insert("終了前保存");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    let new_id = app.current_draft_id().to_string();
    let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
    assert_eq!(refresh, RefreshMode::None);
    assert!(app.exit_requested());
    assert_eq!(app.exit_reason(), Some(ExitReason::ReturnToKobo));
    assert!(!app.exit_save_failure_confirmed());
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(&new_id)).unwrap(),
        "終了前保存"
    );
    stop_test_app(app, root);

    // 2. learned_freq.tsv 書き込み不能時: 同様に原稿切替・新規作成・終了を阻まない
    let (mut app, root) = test_app("aux_failure_learning");
    let mut hw = KoboHardware::detect();
    let first_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "別原稿").unwrap();
    fs::create_dir(root.root().join("dict").join("learned_freq.tsv")).unwrap();

    app.ime
        .learning_store_mut()
        .unwrap()
        .record_selection("かな", "仮名");
    app.doc_buffer_mut().insert("学習失敗時保存");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    let refresh = app.apply_menu_action(
        MenuTouchAction::SelectDraft("other.txt".to_string()),
        &mut hw,
    );
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert_eq!(app.current_draft_id(), "other.txt");
    assert!(app.save_error_notice().is_none());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(&first_id)).unwrap(),
        "学習失敗時保存"
    );
    let notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
    assert!(notice.contains("学習辞書の保存失敗"));
    assert!(notice.contains("原稿は保存済"));

    app.doc_buffer_mut().insert("追記");
    app.mark_doc_dirty();
    app.set_menu_open(true);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw),
        RefreshMode::ForceFull
    );
    assert_ne!(app.current_draft_id(), "other.txt");
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
        "別原稿追記"
    );

    app.doc_buffer_mut().insert("終了");
    app.mark_doc_dirty();
    let third_id = app.current_draft_id().to_string();
    app.set_menu_open(true);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw),
        RefreshMode::None
    );
    assert!(app.exit_requested());
    assert!(!app.exit_save_failure_confirmed());
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join(&third_id)).unwrap(),
        "終了"
    );
    stop_test_app(app, root);

    // 3. momoji.conf 書き込み不能時でも accept_current_recovery は適用できる
    let rec_root = TestSandbox::new("aux_failure_recovery");
    let drafts_dir = rec_root.root().join("drafts");
    fs::create_dir_all(&drafts_dir).unwrap();
    fs::write(drafts_dir.join("current.txt"), "現原稿").unwrap();
    fs::write(drafts_dir.join("note.txt"), "旧正式").unwrap();
    fs::write(drafts_dir.join("note.txt.tmp"), "復旧版").unwrap();
    fs::create_dir(rec_root.root().join("momoji.conf")).unwrap();
    let user_store = UserDictionaryStore::open(&rec_root.root().join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(EmptyKkcDictionary),
        user_store,
    ));
    let mut rec_app = WriterApp::new(WriterAppDeps {
        config: AppConfig {
            last_draft_id: Some("current.txt".to_string()),
            ..AppConfig::default()
        },
        config_path: rec_root.root().join("momoji.conf"),
        ime: Box::new(ime),
        lexicon: std::sync::Arc::new(crate::lexicon::CompositeLexicon::static_only()),
        drafts: DraftRepository::open(&drafts_dir),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(TestBluetoothBackend),
            std::sync::Arc::new(crate::kernel::NoopHidProbe),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w: 600,
        native_h: 800,
    });
    rec_app.doc_buffer_mut().insert("追記");
    rec_app.mark_doc_dirty();
    rec_app.update_config(|config| config.font_size_px += 2);
    assert!(rec_app.has_pending_recovery());
    assert!(rec_app.accept_current_recovery());
    assert!(!rec_app.has_pending_recovery());
    assert_eq!(rec_app.current_draft_id(), "note.txt");
    assert_eq!(rec_app.doc_buffer().text(), "復旧版");
    assert_eq!(
        fs::read_to_string(drafts_dir.join("current.txt")).unwrap(),
        "現原稿追記"
    );
    assert!(rec_app.save_error_notice().is_none());
    let rec_notice = rec_app
        .status_notice
        .as_ref()
        .map(|(s, _)| s.as_str())
        .unwrap();
    assert!(rec_notice.starts_with("復旧しました:"));
    assert!(rec_notice.contains("設定の保存失敗"));
    stop_test_app(rec_app, rec_root);
}

#[test]
fn manuscript_persistence_failure_blocks_draft_switch_new_draft_recovery_and_exit() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("manuscript_failure_blocks");
    let mut hw = KoboHardware::detect();
    let original_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "別原稿").unwrap();

    app.doc_buffer_mut().insert("unsaved work");
    app.mark_doc_dirty();
    fs::create_dir(
        root.root()
            .join("drafts")
            .join(format!("{}.tmp.save", original_id)),
    )
    .unwrap();

    app.set_menu_open(true);
    let refresh = app.apply_menu_action(
        MenuTouchAction::SelectDraft("other.txt".to_string()),
        &mut hw,
    );
    assert_eq!(refresh, RefreshMode::QualityGc16);
    assert!(!app.menu_open());
    assert_eq!(app.current_draft_id(), original_id);
    assert_eq!(app.doc_buffer().text(), "unsaved work");
    assert!(app.doc_dirty());
    assert!(app
        .save_error_notice()
        .is_some_and(|s| s.contains("保存失敗(未保存)")));
    assert!(app
        .status_notice
        .as_ref()
        .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));

    app.set_menu_open(true);
    let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
    assert_eq!(refresh, RefreshMode::QualityGc16);
    assert!(!app.menu_open());
    assert_eq!(app.current_draft_id(), original_id);
    assert_eq!(app.doc_buffer().text(), "unsaved work");
    assert!(app.doc_dirty());
    assert!(app
        .status_notice
        .as_ref()
        .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));

    app.set_menu_open(true);
    let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(!app.menu_open());
    assert!(!app.exit_requested());
    assert!(app.exit_save_failure_confirmed());
    assert_eq!(
        app.status_notice.as_ref().map(|(s, _)| s.as_str()),
        Some("保存失敗！再度終了すると未保存のまま終了します")
    );

    app.set_menu_open(true);
    let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
    assert_eq!(refresh, RefreshMode::None);
    assert!(app.exit_requested());
    assert_eq!(app.exit_reason(), Some(ExitReason::ReturnToKobo));
    stop_test_app(app, root);

    // accept_current_recovery も現在原稿の保存に失敗した場合はブロックする
    let rec_root = TestSandbox::new("manuscript_failure_recovery");
    let drafts_dir = rec_root.root().join("drafts");
    fs::create_dir_all(&drafts_dir).unwrap();
    fs::write(drafts_dir.join("current.txt"), "元原稿").unwrap();
    fs::write(drafts_dir.join("other.txt"), "別原稿").unwrap();
    fs::write(drafts_dir.join("other.txt.tmp"), "復旧候補").unwrap();
    let user_store = UserDictionaryStore::open(&rec_root.root().join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(EmptyKkcDictionary),
        user_store,
    ));
    let mut rec_app = WriterApp::new(WriterAppDeps {
        config: AppConfig {
            last_draft_id: Some("current.txt".to_string()),
            ..AppConfig::default()
        },
        config_path: rec_root.root().join("momoji.conf"),
        ime: Box::new(ime),
        lexicon: std::sync::Arc::new(crate::lexicon::CompositeLexicon::static_only()),
        drafts: DraftRepository::open(&drafts_dir),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(TestBluetoothBackend),
            std::sync::Arc::new(crate::kernel::NoopHidProbe),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w: 600,
        native_h: 800,
    });
    assert!(rec_app.has_pending_recovery());
    rec_app.doc_buffer_mut().insert("未保存編集");
    rec_app.mark_doc_dirty();
    fs::create_dir(drafts_dir.join("current.txt.tmp.save")).unwrap();

    assert!(!rec_app.accept_current_recovery());
    assert!(rec_app.has_pending_recovery());
    assert_eq!(rec_app.current_draft_id(), "current.txt");
    assert_eq!(rec_app.doc_buffer().text(), "元原稿未保存編集");
    assert!(rec_app.doc_dirty());
    assert!(rec_app
        .status_notice
        .as_ref()
        .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));
    stop_test_app(rec_app, rec_root);
}

#[test]
fn undo_to_saved_content_after_save_failure_clears_error_and_exit_latch() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("undo_clears_save_error");
    let draft_id = app.current_draft_id().to_string();
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{draft_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();

    app.doc_buffer_mut().insert("unsaved work");
    app.mark_doc_dirty();

    // First ConfirmExit: the save fails, the error notice is recorded
    // and the exit-save-failure latch arms (exit is not requested).
    let mut hw = KoboHardware::detect();
    app.set_menu_open(true);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.exit_requested());
    assert!(app.doc_dirty());
    assert!(app
        .save_error_notice()
        .is_some_and(|s| s.contains("保存失敗(未保存)")));
    assert!(app.exit_save_failure_confirmed());

    // Undo back to the exact persisted content. The `.tmp.save`
    // blocker stays in place, so the flush must succeed through the
    // base-fingerprint short-circuit (no disk write needed) — and
    // that path must clear both the error notice and the latch.
    assert!(app.doc_buffer_mut().undo());
    app.mark_doc_dirty();
    let result = app.flush_and_save_draft_result(false);
    assert!(result.manuscript_saved());
    assert!(!app.doc_dirty());
    assert!(app.save_error_notice().is_none());
    assert!(!app.exit_save_failure_confirmed());

    fs::remove_dir(&blocker).unwrap();
    stop_test_app(app, root);
}
