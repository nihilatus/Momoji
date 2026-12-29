use super::super::*;
use super::*;

#[test]
fn defer_current_recovery_protects_deferred_tmp_when_editing_and_saving_same_draft() {
    let root = TestSandbox::new("defer_recovery_protects_tmp");
    let drafts_dir = root.root().join("drafts");
    fs::create_dir_all(&drafts_dir).unwrap();
    fs::write(drafts_dir.join("note.txt"), "正式版").unwrap();
    fs::write(drafts_dir.join("note.txt.tmp"), "保留された暫定版").unwrap();

    let user_store = UserDictionaryStore::open(&root.root().join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(EmptyKkcDictionary),
        user_store,
    ));
    let mut app = WriterApp::new(WriterAppDeps {
        config: AppConfig {
            last_draft_id: Some("note.txt".to_string()),
            ..AppConfig::default()
        },
        config_path: root.root().join("momoji.conf"),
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

    assert!(app.has_pending_recovery());
    assert_eq!(app.current_draft_id(), "note.txt");

    app.defer_current_recovery();
    assert!(!app.has_pending_recovery());

    app.doc_buffer_mut().insert("追記");
    app.mark_doc_dirty();
    let res1 = app.flush_and_save_draft_result(false);
    assert!(res1.manuscript_saved());
    assert_eq!(
        fs::read_to_string(drafts_dir.join("note.txt")).unwrap(),
        "正式版追記"
    );
    assert_eq!(
        fs::read_to_string(drafts_dir.join("note.txt.tmp")).unwrap(),
        "保留された暫定版"
    );

    app.doc_buffer_mut().insert("さらに追記");
    app.mark_doc_dirty();
    let res2 = app.flush_and_save_draft_result(false);
    assert!(res2.manuscript_saved());
    assert_eq!(
        fs::read_to_string(drafts_dir.join("note.txt")).unwrap(),
        "正式版追記さらに追記"
    );
    assert_eq!(
        fs::read_to_string(drafts_dir.join("note.txt.tmp")).unwrap(),
        "保留された暫定版"
    );

    let reopened = DraftRepository::open(&drafts_dir);
    let candidates = reopened.scan_recovery_candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].draft_id, "note.txt");
    assert_eq!(candidates[0].kind, RecoveryKind::TempFile);

    stop_test_app(app, root);
}
