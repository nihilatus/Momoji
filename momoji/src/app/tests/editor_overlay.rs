use super::*;
use crate::app::surfaces::ActiveModal;
use crate::app::CommitImeOptions;
use crate::display::{DisplayBackend, DisplayError, DrawGrayRequest};
use crate::hardware::KoboHardware;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::ImePhase;
use crate::kernel::{HardwareKeyStroke, KeyCode, PairingPrompt, PairingPromptKind};
use crate::lexicon::LexiconQuery;
use crate::ui::writer_view::compute_candidate_bar_layout;
use crate::ui::{menu_trigger_rect, MenuTouchAction};
use std::cell::Cell;
use std::sync::Arc;

pub(super) struct NoopDisplay {
    w: u16,
    h: u16,
    draws: Cell<usize>,
}

impl NoopDisplay {
    pub(super) fn new(w: u16, h: u16) -> Self {
        Self {
            w,
            h,
            draws: Cell::new(0),
        }
    }
}

impl DisplayBackend for NoopDisplay {
    fn width(&self) -> u16 {
        self.w
    }
    fn height(&self) -> u16 {
        self.h
    }
    fn draw_gray(&self, _req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        self.draws.set(self.draws.get() + 1);
        Ok(())
    }
    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        Ok(())
    }
}

struct RubyMockDict;

impl KkcDictionary for RubyMockDict {
    fn pos_count(&self) -> usize {
        10
    }
    fn lookup_exact(&self, yomi: &str, _max_results: usize) -> Vec<DictToken> {
        if yomi == "かんじ" {
            vec![
                DictToken {
                    yomi: "かんじ".into(),
                    surface: "漢字".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "かんじ".into(),
                    surface: "感じ".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1200,
                    role: PosRole::Content,
                    comment: None,
                },
            ]
        } else if yomi == "はかる" {
            vec![
                DictToken {
                    yomi: "はかる".into(),
                    surface: "測る".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "はかる".into(),
                    surface: "図る".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1100,
                    role: PosRole::Content,
                    comment: None,
                },
            ]
        } else if yomi == "りょう" {
            vec![DictToken {
                yomi: "りょう".into(),
                surface: "｜《りょう》\n".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            }]
        } else {
            Vec::new()
        }
    }
    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        _max_chars: usize,
        _per_reading_limit: usize,
    ) -> Vec<DictToken> {
        let tail = &text[start_byte..];
        for key in ["かんじ", "はかる", "りょう"] {
            if tail.starts_with(key) {
                return self.lookup_exact(key, 16);
            }
        }
        Vec::new()
    }
    fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
        100
    }
    fn pos_role(&self, _lid: usize) -> PosRole {
        PosRole::Content
    }
}

fn test_app_with_ruby_dict(tag: &str) -> (WriterApp, TestSandbox, Arc<CompositeLexicon>) {
    let sandbox = TestSandbox::new(&format!("app_{tag}"));
    let root = sandbox.root();
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let lexicon = Arc::new(CompositeLexicon::static_only());
    let ime =
        build_ime_controller_with_lexicon(Box::new(RubyMockDict), user_store, Arc::clone(&lexicon));
    let app = WriterApp::new(WriterAppDeps {
        config: AppConfig::default(),
        config_path: root.join("momoji.conf"),
        ime: Box::new(ime),
        lexicon: Arc::clone(&lexicon),
        drafts: DraftRepository::open(root.join("drafts")),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(TestBluetoothBackend),
            Arc::new(crate::kernel::NoopHidProbe),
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
    (app, sandbox, lexicon)
}

fn type_keys(app: &mut WriterApp, keys: &[KeyCode]) {
    for &key in keys {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
}

#[test]
fn double_esc_in_furigana_edit_has_zero_side_effects() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_double_esc");
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);
    // Start body in alphanumeric mode to verify save/restore without config_dirty.
    app.update_config(|c| c.ime.native_mode = false);
    assert!(app.save_config());
    assert!(!app.config_dirty());

    let refresh = app
        .open_furigana_edit(0..6, "漢字", "")
        .expect("open furigana");
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert_eq!(app.ime_target(), ImeTarget::RubyField);
    assert!(!app.ime.learning_enabled());
    assert_eq!(app.active_modal(), Some(ActiveModal::EditorOverlay));

    // Type reading -> Space -> Space into CandidateBar.
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Space,
        ],
    );
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);

    // 1st Esc cancels CandidateBar straight to Idle while keeping FuriganaEdit open.
    let r1 = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
    assert_eq!(r1, RefreshMode::QualityGc16);
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(app.ime_target(), ImeTarget::RubyField);
    assert!(app.editor_overlay().is_some());

    // Toggle ruby IME mode in-memory; AppConfig must stay untouched.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Eisu));
    assert!(!app.config().ime.native_mode);
    assert!(!app.config_dirty());

    // Idle non-confirm keys never leak into body doc.
    type_keys(
        &mut app,
        &[
            KeyCode::Tab,
            KeyCode::Backspace,
            KeyCode::Left,
            KeyCode::Right,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "漢字");

    // 2nd Esc closes FuriganaEdit cleanly.
    let r2 = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
    assert_eq!(r2, RefreshMode::ForceFull);
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);
    assert!(app.ime.learning_enabled());
    assert!(!app.config().ime.native_mode);
    assert!(!app.config_dirty());
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert_eq!(app.doc_buffer().text(), "漢字");

    stop_test_app(app, root);
}

#[test]
fn candidate_bar_touch_commits_sanitized_text_into_ruby_field_only() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_cand_touch");
    let mut hw = KoboHardware::detect();
    app.doc_buffer_mut().set_text("本文", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    type_keys(
        &mut app,
        &[
            KeyCode::R,
            KeyCode::Y,
            KeyCode::O,
            KeyCode::U,
            KeyCode::Space,
            KeyCode::Space,
        ],
    );
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);
    let state = app.ime.render_state();
    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);
    let layout = compute_candidate_bar_layout(
        lw,
        lh,
        &state.active_candidates,
        state.selected_candidate_index,
        app.config().font_size_px as f32,
        &mut app.fonts,
    )
    .expect("candidate bar layout");
    let item = layout.slots[0].rect;
    app.last_candidate_bar = Some(layout);

    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        item.center_x(),
        item.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.reading_input, "りょう");
            assert_eq!(f.reading_cursor, "りょう".len());
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    assert_eq!(app.doc_buffer().text(), "本文");
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!app.config_dirty());

    stop_test_app(app, root);
}

#[test]
fn hard_commit_guard_discards_ruby_ime_without_mutating_body() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_commit_guard");
    app.doc_buffer_mut().set_text("本文", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);

    assert!(!app.commit_ime_into_active_document_with(CommitImeOptions::default()));
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(app.doc_buffer().text(), "本文");
    assert!(!app.doc_dirty());

    stop_test_app(app, root);
}

#[test]
fn body_render_isolation_and_has_any_modal_during_furigana_edit() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_body_render_isolation");
    let fb = NoopDisplay::new(600, 800);
    app.doc_buffer_mut().set_text("一段落目", None, true);
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    app.render_and_flush(&fb, RefreshMode::ForceFull);

    app.open_furigana_edit(0..12, "一段落目", "").unwrap();
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);
    assert!(app.has_any_modal());
    assert_eq!(app.body_ime_render_state().phase, ImePhase::Idle);
    assert!(!app.body_ime_render_state().is_composing());

    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    assert!(
        !app.active_pane()
            .last_drawn_stamp()
            .expect("drawn stamp")
            .has_ime_or_phantom
    );
    // Single-pane render path also stays clean and modal-aware.
    assert!(app.disable_split_screen());
    app.open_furigana_edit(0..12, "一段落目", "").unwrap();
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    assert_eq!(app.body_ime_render_state().phase, ImePhase::Idle);

    stop_test_app(app, root);
}

#[test]
fn bt_pairing_preemption_tears_down_furigana_edit() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_bt_preempt");
    app.doc_buffer_mut().set_text("本文", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);

    let sink = app.bt.pairing_sink();
    sink.show(PairingPrompt {
        id: sink.next_prompt_id(),
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: "11:22:33:44:55:66".into(),
        device_name: "KB".into(),
        code: Some("123456".into()),
        entered: Some(0),
        summary: crate::kernel::PairingSummaryKind::Custom("Confirm".into()),
        confirmed_by_user: false,
    });
    let _ = app.tick_timers();

    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert!(app.ime.learning_enabled());
    assert_eq!(app.doc_buffer().text(), "本文");
    assert!(!app.doc_dirty());
    assert_eq!(app.active_modal(), Some(ActiveModal::Pairing));

    stop_test_app(app, root);
}

#[test]
fn mutual_exclusion_and_workspace_transitions_teardown_editor_overlay() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_teardown_matrix");
    let mut hw = KoboHardware::detect();
    app.doc_buffer_mut().set_text("# 章\n本文", None, true);
    app.drafts.save_draft("other.txt", "別稿").unwrap();
    let other_id = "other.txt".to_string();

    // 1. Direct teardown Sleep / Shutdown closes both menu and overlay.
    for reason in [TeardownReason::Sleep, TeardownReason::Shutdown] {
        app.set_menu_open(true);
        assert!(app.menu_open());
        app.teardown_transient_modes(reason);
        assert!(!app.menu_open());

        app.open_furigana_edit(0..6, "本文", "").unwrap();
        assert!(app.editor_overlay().is_some());
        app.teardown_transient_modes(reason);
        assert!(app.editor_overlay().is_none());
    }

    // 2. Opening OverlayMenu via setter and via touch trigger closes EditorOverlay.
    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.set_menu_open(true);
    assert!(app.editor_overlay().is_none());
    assert!(app.menu_open());
    app.set_menu_open(false);

    // 3. Touch trigger while Lexicon overlay is open swallows (modal priority).
    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);
    let trigger = menu_trigger_rect(lw, lh);
    app.open_lexicon_overlay(0..6, "本文").unwrap();
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        trigger.center_x(),
        trigger.center_y(),
    );
    assert_eq!(app.handle_touch_tap(nx, ny, &mut hw), RefreshMode::None);
    assert!(app.editor_overlay().is_some());
    assert!(!app.menu_open());

    // 4. Toggle split, switch active pane, set pane document, outline, disconnect.
    app.toggle_split_screen();
    assert!(app.editor_overlay().is_none());

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.switch_active_pane(PaneId::Secondary);
    assert!(app.editor_overlay().is_none());

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    assert!(app.set_pane_document(PaneId::Secondary, &other_id, false));
    assert!(app.editor_overlay().is_none());

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.toggle_split_diff();
    assert!(app.editor_overlay().is_none());

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.toggle_outline();
    assert!(app.editor_overlay().is_none());

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    let refresh = app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected);
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(app.editor_overlay().is_none());

    // 5. SelectDraft action tears down overlay.
    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.apply_menu_action(MenuTouchAction::SelectDraft(other_id), &mut hw);
    assert!(app.editor_overlay().is_none());

    // 6. Setting active doc read-only tears down overlay without leaking IME.
    app.open_furigana_edit(0..6, "本文", "").unwrap();
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    app.set_active_document_read_only(true);
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime.phase(), ImePhase::Idle);

    stop_test_app(app, root);
}

#[test]
fn binding_token_validation_and_bak_read_only_lexicon_lookup() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_binding_token");
    app.doc_buffer_mut().set_text("漢字本文", None, true);
    let token = app.capture_binding_token(0..6);
    assert_eq!(app.validate_binding_token(&token, true), Ok(()));

    // Edit advances edit_version.
    app.doc_buffer_mut().insert("!");
    assert_eq!(
        app.validate_binding_token(&token, false),
        Err(BindingInvalidReason::EditVersionChanged)
    );

    // Out-of-bounds range.
    let bad_range = app.capture_binding_token(0..999);
    assert_eq!(
        app.validate_binding_token(&bad_range, false),
        Err(BindingInvalidReason::RangeOutOfBounds)
    );

    // Draft focus mode blocks writable validation.
    let ok_token = app.capture_binding_token(0..6);
    app.update_config(|c| c.draft_focus_mode = true);
    assert_eq!(
        app.validate_binding_token(&ok_token, true),
        Err(BindingInvalidReason::DraftFocusMode)
    );
    assert_eq!(app.validate_binding_token(&ok_token, false), Ok(()));
    app.update_config(|c| c.draft_focus_mode = false);

    // Generation change via set_text.
    let gen_token = app.capture_binding_token(0..6);
    app.doc_buffer_mut().set_text("新世代本文", None, true);
    assert_eq!(
        app.validate_binding_token(&gen_token, false),
        Err(BindingInvalidReason::GenerationChanged)
    );

    // SplitDiff `.bak` secondary pane: writable rejected, read-only lexicon allowed.
    let draft_id = app.current_draft_id().to_string();
    app.drafts.save_draft(&draft_id, "旧版本文").unwrap();
    app.drafts.reset_backup_cycle();
    app.drafts.save_draft(&draft_id, "新版本文").unwrap();
    assert_eq!(app.toggle_split_diff(), RefreshMode::ForceFull);
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    assert!(app.active_document().is_read_only());

    let bak_token = app.capture_binding_token(0..6);
    assert_eq!(
        app.validate_binding_token(&bak_token, true),
        Err(BindingInvalidReason::ReadOnly)
    );
    assert_eq!(app.validate_binding_token(&bak_token, false), Ok(()));
    assert_eq!(
        app.open_furigana_edit(0..6, "旧版", ""),
        Err(BindingInvalidReason::ReadOnly)
    );
    assert_eq!(
        app.open_lexicon_overlay(0..6, "旧版"),
        Ok(RefreshMode::ForceFull)
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(lex)) => assert!(lex.read_only),
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }

    stop_test_app(app, root);
}

#[test]
fn shared_composite_lexicon_serves_both_app_and_ime_notes() {
    let (mut app, root, lexicon) = test_app_with_ruby_dict("overlay_shared_lexicon");
    assert!(Arc::ptr_eq(&app.lexicon_arc(), &lexicon));
    assert_eq!(
        app.lexicon().lookup_brief_note("はかる", "測る").as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    for key in [
        KeyCode::H,
        KeyCode::A,
        KeyCode::K,
        KeyCode::A,
        KeyCode::R,
        KeyCode::U,
        KeyCode::Space,
        KeyCode::Space,
    ] {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
    let state = app.ime.render_state();
    let measure = state
        .active_candidates
        .iter()
        .find(|c| c.surface == "測る")
        .expect("測る candidate");
    assert_eq!(measure.note.as_deref(), Some("長さ・高さ・深さ・面積"));
    assert!(Arc::strong_count(&lexicon) >= 3);

    // Fallback path when no lexicon file exists under a base directory.
    let fallback = load_composite_lexicon(Some(root.root()));
    assert!(fallback.store().is_none());
    assert_eq!(
        fallback.lookup_brief_note("はかる", "測る").as_deref(),
        Some("長さ・高さ・深さ・面積")
    );

    stop_test_app(app, root);
}

#[test]
fn teardown_transient_modes_reports_overlay_closure_and_escalates_refresh() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_teardown_return");
    app.doc_buffer_mut().set_text("本文", None, true);

    // Returns false when no EditorOverlay is open.
    assert!(!app.teardown_transient_modes(TeardownReason::KeyboardDisconnected));

    // Direct teardown returns true for both FuriganaEdit and Lexicon.
    app.open_furigana_edit(0..6, "本文", "").unwrap();
    assert!(app.teardown_transient_modes(TeardownReason::KeyboardDisconnected));
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);

    app.open_lexicon_overlay(0..6, "本文").unwrap();
    assert!(app.teardown_transient_modes(TeardownReason::KeyboardDisconnected));
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);

    // Keyboard disconnect handler escalates to ForceFull both when active name
    // changes (Some("KB") -> None) and when it was already None.
    app.set_active_keyboard_name(Some("KB".into()));
    app.open_furigana_edit(0..6, "本文", "").unwrap();
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);

    app.open_lexicon_overlay(0..6, "本文").unwrap();
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);

    // BT pairing prompt escalation: QualityGc16 without overlay, ForceFull with overlay.
    let sink = app.bt.pairing_sink();
    sink.show(PairingPrompt {
        id: sink.next_prompt_id(),
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: "11:22:33:44:55:66".into(),
        device_name: "KB".into(),
        code: Some("123456".into()),
        entered: Some(0),
        summary: crate::kernel::PairingSummaryKind::Custom("Confirm".into()),
        confirmed_by_user: false,
    });
    assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);
    sink.clear();
    let _ = app.tick_timers();

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    sink.show(PairingPrompt {
        id: sink.next_prompt_id(),
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: "11:22:33:44:55:66".into(),
        device_name: "KB".into(),
        code: Some("654321".into()),
        entered: Some(0),
        summary: crate::kernel::PairingSummaryKind::Custom("Confirm".into()),
        confirmed_by_user: false,
    });
    assert_eq!(app.tick_timers(), RefreshMode::ForceFull);
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime_target(), ImeTarget::BodyEditor);
    sink.clear();
    let _ = app.tick_timers();

    // Split switch_active_pane escalates to ForceFull only when closing an overlay.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    app.open_lexicon_overlay(0..6, "本文").unwrap();
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());

    stop_test_app(app, root);
}

#[test]
fn shared_overlay_atomic_replacement_skips_noop_and_clears_phantom_gap() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_shared_replace");
    app.doc_buffer_mut().set_text("静寂", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);

    // No-op replacement skips dirty/undo mutation and closes the overlay.
    app.open_lexicon_overlay(0..6, "静寂").unwrap();
    let noop_binding = app.capture_binding_token(0..6);
    assert_eq!(
        app.apply_overlay_atomic_replacement(&noop_binding, "静寂", "stale"),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert!(!app.doc_dirty());
    assert!(!app.doc_buffer_mut().undo());

    // Mutating replacement clears an active phantom gap, marks dirty, and is single-step undoable.
    app.doc_buffer_mut().set_text("あ静寂", None, true);
    app.doc_buffer_mut().move_cursor("あ".len(), false);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::QualityGc16
    );
    assert!(app.has_phantom_gap());
    let edit_binding = app.capture_binding_token(0..6);
    assert_eq!(
        app.apply_overlay_atomic_replacement(&edit_binding, "寂寞", "stale"),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "寂寞");
    assert!(app.doc_dirty());
    assert!(!app.has_phantom_gap());
    assert!(app.doc_buffer_mut().undo());
    assert_eq!(app.doc_buffer().text(), "静寂");

    stop_test_app(app, root);
}

#[test]
fn furigana_edit_supports_idle_muhenkan_and_henkan_without_mutating_app_config() {
    let (mut app, root, _) = test_app_with_ruby_dict("overlay_muhenkan_henkan");
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);
    assert!(app.config().ime.native_mode);
    assert!(app.save_config());
    assert!(!app.config_dirty());

    app.open_furigana_edit(0..6, "漢字", "")
        .expect("open furigana");
    assert_eq!(app.ime_target(), ImeTarget::RubyField);
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert!(f.ruby_ime_prefs.native_mode),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }

    // Idle Muhenkan switches isolated ruby_ime_prefs to [A]
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert!(!f.ruby_ime_prefs.native_mode),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    assert!(app.config().ime.native_mode);
    assert!(!app.config_dirty());

    // Typing "AI" inserts directly into reading_input
    app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::A, true, false, false));
    app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::I, true, false, false));
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert_eq!(f.reading_input, "AI"),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }

    // Repeated Muhenkan in [A] -> RefreshMode::None
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::None
    );

    // Idle Henkan switches isolated ruby_ime_prefs back to [あ]
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert!(f.ruby_ime_prefs.native_mode),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    assert!(app.config().ime.native_mode);
    assert!(!app.config_dirty());

    // Repeated Henkan in [あ] -> RefreshMode::None
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan)),
        RefreshMode::None
    );

    stop_test_app(app, root);
}
