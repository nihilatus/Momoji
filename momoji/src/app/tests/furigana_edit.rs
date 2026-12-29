use super::*;
use crate::display::{DisplayBackend, DisplayError, DrawGrayRequest};
use crate::hardware::KoboHardware;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::ImePhase;
use crate::kernel::{HardwareKeyStroke, KeyCode, PairingPrompt, PairingPromptKind};
use crate::ui::FuriganaTouchAction;
use std::sync::Arc;

struct NoopDisplay {
    w: u16,
    h: u16,
}

impl NoopDisplay {
    fn new(w: u16, h: u16) -> Self {
        Self { w, h }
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
        Ok(())
    }
    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        Ok(())
    }
}

struct FuriganaMockDict;

impl KkcDictionary for FuriganaMockDict {
    fn pos_count(&self) -> usize {
        10
    }
    fn lookup_exact(&self, yomi: &str, _max_results: usize) -> Vec<DictToken> {
        match yomi {
            "かんじ" => vec![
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
            ],
            "おと" => vec![DictToken {
                yomi: "おと".into(),
                surface: "音".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            }],
            "まえかん" => vec![DictToken {
                yomi: "まえかん".into(),
                surface: "前漢".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            }],
            "かん" => vec![
                DictToken {
                    yomi: "かん".into(),
                    surface: "漢".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "かん".into(),
                    surface: "館".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1100,
                    role: PosRole::Content,
                    comment: None,
                },
            ],
            "はかる" => vec![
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
                    surface: "計る".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1100,
                    role: PosRole::Content,
                    comment: None,
                },
            ],
            _ => Vec::new(),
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
        for key in ["まえかん", "かんじ", "はかる", "かん", "おと"] {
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

fn test_app_with_furigana_dict(tag: &str) -> (WriterApp, TestSandbox) {
    let sandbox = TestSandbox::new(&format!("app_{tag}"));
    let root = sandbox.root();
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let lexicon = Arc::new(CompositeLexicon::static_only());
    let ime = build_ime_controller_with_lexicon(
        Box::new(FuriganaMockDict),
        user_store,
        Arc::clone(&lexicon),
    );
    let app = WriterApp::new(WriterAppDeps {
        config: AppConfig::default(),
        config_path: root.join("momoji.conf"),
        ime: Box::new(ime),
        lexicon,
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
    (app, sandbox)
}

fn type_keys(app: &mut WriterApp, keys: &[KeyCode]) {
    for &key in keys {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
}

#[test]
fn kanji_autotarget_romaji_commit_and_single_undo() {
    let (mut app, root) = test_app_with_furigana_dict("furi_kanji_commit");
    app.doc_buffer_mut().set_text("これは漢字", None, true);
    let end = "これは漢字".len();
    app.doc_buffer_mut().set_cursor_and_selection(end, None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢字");
            assert_eq!(f.reading_input, "");
            assert!(!f.had_existing_ruby);
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }

    // Type romaji "kanji" -> Enter commits IME -> Enter confirms Ruby.
    type_keys(
        &mut app,
        &[KeyCode::K, KeyCode::A, KeyCode::N, KeyCode::J, KeyCode::I],
    );
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), "これは｜漢字《かんじ》");
    assert_eq!(app.doc_buffer().cursor(), "これは｜漢字《かんじ》".len());
    assert!(app.doc_dirty());
    assert!(app.ime.learning_enabled());

    // Single Ctrl+Z atomically reverts.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "これは漢字");

    // Kanji extenders (`々`/`ヶ`/`ヵ`) stay attached to contiguous Kanji run.
    for (text, expected_base) in [("人々", "人々"), ("一ヶ月", "一ヶ月"), ("三ヵ所", "三ヵ所")]
    {
        app.doc_buffer_mut().set_text(text, None, true);
        app.doc_buffer_mut()
            .set_cursor_and_selection(text.len(), None);
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
            RefreshMode::ForceFull
        );
        match app.editor_overlay() {
            Some(EditorOverlay::FuriganaEdit(f)) => assert_eq!(f.base_text, expected_base),
            other => panic!("expected FuriganaEdit for {text}, got {other:?}"),
        }
        app.close_editor_overlay();
    }

    // Active body IME conversion + Ctrl+J commits auto-ruby directly without opening modal;
    // pressing Ctrl+J again opens the existing-ruby editor for quick adjustment.
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
        ],
    );
    assert_eq!(app.ime.phase(), ImePhase::InlineConvert);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》");
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢字");
            assert_eq!(f.reading_input, "かんじ");
            assert!(f.had_existing_ruby);
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    app.close_editor_overlay();

    // WordCharClass fallback on non-kanji words (hiragana/katakana/latin).
    app.doc_buffer_mut().set_text("テスト", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("テスト".len(), None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert_eq!(f.base_text, "テスト"),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }

    stop_test_app(app, root);
}

#[test]
fn edit_existing_ruby_priority_and_noop_enter() {
    let (mut app, root) = test_app_with_furigana_dict("furi_edit_existing");
    let orig = "｜漢字《かんじ》";
    app.doc_buffer_mut().set_text(orig, None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);
    app.doc_buffer_mut()
        .set_cursor_and_selection(orig.len(), None);

    // Touching end pre-fills reading; immediate Enter is a zero-mutation no-op.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢字");
            assert_eq!(f.reading_input, "かんじ");
            assert!(f.had_existing_ruby);
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    let version_before = app.doc_buffer().edit_version();
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), orig);
    assert_eq!(app.doc_buffer().edit_version(), version_before);
    assert!(!app.doc_dirty());

    // Priority check between adjacent Rubies: preceding end wins over following start.
    let adj = "｜漢《かん》｜字《じ》";
    app.doc_buffer_mut().set_text(adj, None, true);
    let between = "｜漢《かん》".len();
    app.doc_buffer_mut().set_cursor_and_selection(between, None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢");
            assert_eq!(f.reading_input, "かん");
        }
        other => panic!("expected preceding Ruby, got {other:?}"),
    }
    app.close_editor_overlay();

    // Editing reading replaces atomically.
    app.doc_buffer_mut().set_text(orig, None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("｜漢".len(), None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    type_keys(
        &mut app,
        &[
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::O,
            KeyCode::T,
            KeyCode::O,
            KeyCode::Enter, // commit IME
            KeyCode::Enter, // confirm Ruby
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜漢字《おと》");
    assert_eq!(app.doc_buffer().cursor(), "｜漢字《おと》".len());

    stop_test_app(app, root);
}

#[test]
fn remove_and_unwrap_ruby_via_empty_enter_and_touch_button() {
    let (mut app, root) = test_app_with_furigana_dict("furi_unwrap");
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    let orig = "｜漢字《かんじ》";
    app.doc_buffer_mut().set_text(orig, None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection(orig.len(), None);

    // 1. Clear reading + Enter -> unwrap.
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    type_keys(
        &mut app,
        &[
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "漢字");
    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);

    // 2. Touch [ルビ削除] button -> unwrap.
    app.doc_buffer_mut()
        .set_cursor_and_selection(orig.len(), None);
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let remove_btn = app
        .last_furigana_layout()
        .expect("layout cached")
        .remove_btn
        .expect("remove_btn shown for existing ruby");
    let (rx, ry) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        remove_btn.center_x(),
        remove_btn.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(rx, ry, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), "漢字");
    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);

    stop_test_app(app, root);
}

#[test]
fn partial_ruby_and_inner_base_selections_preserve_unselected_chars() {
    let (mut app, root) = test_app_with_furigana_dict("furi_partial");
    let orig = "前｜漢字《かんじ》後";

    // 1. Cross-boundary selection "前漢" (0..9).
    app.doc_buffer_mut().set_text(orig, None, true);
    let sel_end = "前｜漢".len();
    app.doc_buffer_mut()
        .set_cursor_and_selection(sel_end, Some(0));
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "前漢");
            assert_eq!(f.reading_input, "");
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    type_keys(
        &mut app,
        &[
            KeyCode::M,
            KeyCode::A,
            KeyCode::E,
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::Enter,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜前漢《まえかん》字後");
    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);

    // 2. Strict inner-base selection "漢" (6..9).
    let inner_start = "前｜".len();
    let inner_end = "前｜漢".len();
    app.doc_buffer_mut()
        .set_cursor_and_selection(inner_end, Some(inner_start));
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢");
            assert_eq!(f.reading_input, "");
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::Enter,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "前｜漢《かん》字後");
    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);

    stop_test_app(app, root);
}

#[test]
fn candidate_bar_docking_and_gikun_isolation_without_side_effects() {
    let (mut app, root) = test_app_with_furigana_dict("furi_candidate_bar");
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    app.doc_buffer_mut().set_text("測る", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);
    app.update_config(|c| c.ime.native_mode = false);
    assert!(app.save_config());
    assert!(!app.config_dirty());

    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    type_keys(
        &mut app,
        &[
            KeyCode::H,
            KeyCode::A,
            KeyCode::K,
            KeyCode::A,
            KeyCode::R,
            KeyCode::U,
            KeyCode::Space,
            KeyCode::Space,
        ],
    );
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);

    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let card = app
        .last_furigana_layout()
        .expect("furigana layout cached")
        .card;
    let bar = app
        .last_candidate_bar()
        .expect("candidate bar rendered for RubyField")
        .clone();
    assert!(!bar.slots.is_empty());
    assert!(
        card.bottom < bar.slots[0].rect.top,
        "card bottom {} must sit above candidate bar top {}",
        card.bottom,
        bar.slots[0].rect.top
    );
    if let Some(note_rect) = bar.note_rect {
        assert!(
            card.bottom < note_rect.top,
            "card bottom {} must sit above note rect top {}",
            card.bottom,
            note_rect.top
        );
    }

    // Touch candidate slot writes ONLY into reading_input.
    let slot = bar.slots[0].rect;
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        slot.center_x(),
        slot.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => assert!(!f.reading_input.is_empty()),
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    assert_eq!(app.doc_buffer().text(), "測る");
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!app.config_dirty());

    // Enter PreEdit again, then double-Esc cancels cleanly with zero state mutation.
    type_keys(&mut app, &[KeyCode::K, KeyCode::A]);
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), "測る");
    assert!(!app.doc_dirty());
    assert!(!app.ime.learning_store().unwrap().is_learning_dirty());
    assert!(!app.config_dirty());
    assert!(!app.config().ime.native_mode);

    // Non-IME modal (Lexicon) suppresses CandidateBar.
    app.open_lexicon_overlay(0..6, "測る").unwrap();
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert!(app.last_candidate_bar().is_none());

    stop_test_app(app, root);
}

#[test]
fn read_only_draft_focus_multi_para_and_length_guards_reject_with_notice() {
    let (mut app, root) = test_app_with_furigana_dict("furi_guards");

    // 1. Draft focus mode.
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.update_config(|c| c.draft_focus_mode = true);
    app.clear_transient_notice();
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.status_notice().is_some());
    app.update_config(|c| c.draft_focus_mode = false);

    // 2. Multi-paragraph selection.
    app.doc_buffer_mut().set_text("漢\n字", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(7, Some(0));
    app.clear_transient_notice();
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.status_notice().is_some());

    // 3. > 32 grapheme selection.
    let long = "漢".repeat(33);
    app.doc_buffer_mut().set_text(&long, None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection(long.len(), Some(0));
    app.clear_transient_notice();
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.status_notice().is_some());

    // 4. Empty / whitespace-only positions.
    for text in ["", "   　"] {
        app.doc_buffer_mut().set_text(text, None, true);
        app.clear_transient_notice();
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
            RefreshMode::QualityGc16
        );
        assert!(app.editor_overlay().is_none());
        assert!(app.status_notice().is_some());
    }

    // 5. Read-only .bak pane in SplitDiff.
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
    app.clear_transient_notice();
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.status_notice().is_some());

    stop_test_app(app, root);
}

#[test]
fn touch_buttons_outside_card_and_preemption_clear_layouts() {
    let (mut app, root) = test_app_with_furigana_dict("furi_touch_preempt");
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(6, None);

    // 1. Touch [確定].
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Enter,
        ],
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let confirm = app
        .last_furigana_layout()
        .expect("layout cached")
        .confirm_btn;
    let (cx, cy) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        confirm.center_x(),
        confirm.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(cx, cy, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.last_furigana_layout().is_none());
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》");

    // 2. Touch [キャンセル].
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let cancel = app
        .last_furigana_layout()
        .expect("layout cached")
        .cancel_btn;
    let (xx, xy) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        cancel.center_x(),
        cancel.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(xx, xy, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.last_furigana_layout().is_none());

    // 3. Outside card tap over inactive split pane closes without switching panes.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert_eq!(app.active_pane_id(), PaneId::Primary);
    app.doc_buffer_mut().set_cursor_and_selection(6, None);
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let layout = app.last_furigana_layout().expect("layout cached").clone();
    assert_eq!(layout.hit_test(2.0, 2.0), FuriganaTouchAction::OutsideCard);
    let (ox, oy) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        2.0,
        2.0,
    );
    assert_eq!(
        app.handle_touch_tap(ox, oy, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.last_furigana_layout().is_none());
    assert_eq!(app.active_pane_id(), PaneId::Primary);

    // 4. Sleep, OverlayMenu, Pairing clear last_furigana_layout & last_candidate_bar.
    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert!(app.last_furigana_layout().is_some());
    app.teardown_transient_modes(TeardownReason::Sleep);
    assert!(app.last_furigana_layout().is_none());
    assert!(app.last_candidate_bar().is_none());

    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    app.set_menu_open(true);
    assert!(app.last_furigana_layout().is_none());
    assert!(app.last_candidate_bar().is_none());
    app.set_menu_open(false);

    app.handle_key_stroke(ctrl_stroke(KeyCode::J));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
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
    assert!(app.last_furigana_layout().is_none());
    assert!(app.last_candidate_bar().is_none());

    stop_test_app(app, root);
}

#[test]
fn furigana_edit_targets_iteration_and_ideograph_marks_intact() {
    let (mut app, root) = test_app_with_furigana_dict("furi_kanji_marks");

    for (text, mark_offset) in [("人々", "人".len()), ("〆切", 0)] {
        for cur in [0, mark_offset] {
            app.doc_buffer_mut().set_text(text, None, true);
            app.doc_buffer_mut().set_cursor_and_selection(cur, None);
            assert_eq!(
                app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
                RefreshMode::ForceFull
            );
            match app.editor_overlay() {
                Some(EditorOverlay::FuriganaEdit(state)) => {
                    assert_eq!(state.base_text, text, "text={text} cur={cur}");
                }
                other => panic!("expected FuriganaEdit for {text} at {cur}, got {other:?}"),
            }
            app.close_editor_overlay();
        }
    }

    stop_test_app(app, root);
}

#[test]
fn furigana_ime_arrows_stay_horizontal_in_vertical_rl_document() {
    let (mut app, root) = test_app_with_furigana_dict("furi_horizontal_ime");
    app.update_config(|c| {
        c.direction = crate::kernel::WritingDirection::VerticalRl;
        c.ime.vertical_arrow_mode = crate::kernel::VerticalImeArrowMode::VisualDirection;
    });
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(6, None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    // Enter two-clause conversion ("かんじ" + "おと").
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::O,
            KeyCode::T,
            KeyCode::O,
            KeyCode::Space,
        ],
    );
    assert_eq!(app.ime.phase(), ImePhase::InlineConvert);
    let state = app.ime.render_state();
    assert_eq!(state.clause_spans.len(), 2);
    assert_eq!(
        state.clause_spans.iter().position(|c| c.is_focused),
        Some(0)
    );

    // Right moves focus to the next clause (horizontal IME semantics, NOT CandidateBar).
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Right));
    assert_eq!(app.ime.phase(), ImePhase::InlineConvert);
    assert_eq!(
        app.ime
            .render_state()
            .clause_spans
            .iter()
            .position(|c| c.is_focused),
        Some(1)
    );

    // Left moves focus back to the previous clause.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Left));
    assert_eq!(app.ime.phase(), ImePhase::InlineConvert);
    assert_eq!(
        app.ime
            .render_state()
            .clause_spans
            .iter()
            .position(|c| c.is_focused),
        Some(0)
    );

    // Down opens CandidateBar, and a second Down steps candidate index.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down));
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);
    let initial_idx = app.ime.render_state().selected_candidate_index;
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down));
    assert_eq!(
        app.ime.render_state().selected_candidate_index,
        initial_idx + 1
    );

    stop_test_app(app, root);
}

#[test]
fn auto_ruby_mode_b_on_demand_and_idle_blank_editor() {
    let (mut app, root) = test_app_with_furigana_dict("furi_mode_b");
    assert!(!app.config().auto_ruby_mode);

    // 1. Default OFF + Enter commits plain text (no ruby).
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "漢字");

    // 2. Idle Ctrl+J opens BLANK editor (does not prefill previous conversion).
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.base_text, "漢字");
            assert_eq!(f.reading_input, "");
            assert!(!f.had_existing_ruby);
        }
        other => panic!("expected blank FuriganaEdit, got {other:?}"),
    }
    app.close_editor_overlay();

    // 3. During conversion, Ctrl+J / KatakanaHiragana / Shift+Enter commit auto-ruby without modal.
    let shift_stroke = |key| HardwareKeyStroke {
        key,
        shift: true,
        ctrl: false,
        alt: false,
    };
    for trigger in [
        ctrl_stroke(KeyCode::J),
        HardwareKeyStroke::simple(KeyCode::KatakanaHiragana),
        shift_stroke(KeyCode::Enter),
    ] {
        app.doc_buffer_mut().set_text("", None, true);
        type_keys(
            &mut app,
            &[
                KeyCode::K,
                KeyCode::A,
                KeyCode::N,
                KeyCode::J,
                KeyCode::I,
                KeyCode::Space,
            ],
        );
        assert_eq!(app.ime.phase(), ImePhase::InlineConvert);
        assert_eq!(app.handle_key_stroke(trigger), RefreshMode::QualityGc16);
        assert!(app.editor_overlay().is_none(), "trigger={trigger:?}");
        assert_eq!(app.ime.phase(), ImePhase::Idle);
        assert_eq!(
            app.doc_buffer().text(),
            "｜漢字《かんじ》",
            "trigger={trigger:?}"
        );
        // Single Ctrl+Z reverts the entire ruby insertion atomically.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().text(), "", "undo trigger={trigger:?}");
    }

    stop_test_app(app, root);
}

#[test]
fn auto_ruby_mode_a_toggle_commits_skip_focus_mode_and_ruby_field_isolation() {
    let (mut app, root) = test_app_with_furigana_dict("furi_mode_a");
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    let shift_stroke = |key| HardwareKeyStroke {
        key,
        shift: true,
        ctrl: false,
        alt: false,
    };

    // 1. Toggle ON via Ctrl+Shift+J, OFF via Shift+KatakanaHiragana, ON via menu action.
    let mut ctrl_shift_j = ctrl_stroke(KeyCode::J);
    ctrl_shift_j.shift = true;
    assert_eq!(
        app.handle_key_stroke(ctrl_shift_j),
        RefreshMode::QualityGc16
    );
    assert!(app.config().auto_ruby_mode);
    assert_eq!(app.status_notice(), Some("自動ルビ ON"));

    assert_eq!(
        app.handle_key_stroke(shift_stroke(KeyCode::KatakanaHiragana)),
        RefreshMode::QualityGc16
    );
    assert!(!app.config().auto_ruby_mode);
    assert_eq!(app.status_notice(), Some("自動ルビ OFF"));

    assert_eq!(
        app.apply_menu_action(crate::ui::MenuTouchAction::SetAutoRubyMode(true), &mut hw),
        RefreshMode::QualityGc16
    );
    assert!(app.config().auto_ruby_mode);

    // 2. Mode ON + Enter commits auto-ruby.
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》");

    // 3. Mode ON + Shift+Enter skips auto-ruby ONCE (plain commit).
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
        ],
    );
    assert_eq!(
        app.handle_key_stroke(shift_stroke(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "漢字");

    // 4. Mode ON + numeric candidate pick (`1`).
    app.doc_buffer_mut().set_text("", None, true);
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
            KeyCode::Num1,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》");

    // 5. Mode ON + candidate bar touch pick.
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::H,
            KeyCode::A,
            KeyCode::K,
            KeyCode::A,
            KeyCode::R,
            KeyCode::U,
            KeyCode::Space,
            KeyCode::Space,
        ],
    );
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let slot = app.last_candidate_bar().expect("candidate bar").slots[0].rect;
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        slot.center_x(),
        slot.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "｜測《はか》る");

    // 6. Mode ON + next-char auto-commit (`.` -> `｜漢字《かんじ》。`).
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Period,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》。");

    // 7. PreEdit direct Enter stays plain hiragana (not wrapped).
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "かんじ");

    // 8. draft_focus_mode still permits forward auto-ruby while typing.
    app.update_config(|c| c.draft_focus_mode = true);
    app.doc_buffer_mut().set_text("", None, true);
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Enter,
        ],
    );
    assert_eq!(app.doc_buffer().text(), "｜漢字《かんじ》");
    app.update_config(|c| c.draft_focus_mode = false);

    // 9. RubyField IME NEVER emits ruby markup inside reading_input.
    app.doc_buffer_mut().set_text("漢字", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(6, None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::J)),
        RefreshMode::ForceFull
    );
    type_keys(
        &mut app,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Enter,
        ],
    );
    match app.editor_overlay() {
        Some(EditorOverlay::FuriganaEdit(f)) => {
            assert_eq!(f.reading_input, "漢字");
            assert!(!f.reading_input.contains('｜'));
        }
        other => panic!("expected FuriganaEdit, got {other:?}"),
    }
    app.close_editor_overlay();

    // 10. user_store learning table stays free of Ruby delimiters.
    app.ime
        .learning_store_mut()
        .expect("learning store")
        .flush_learning_now()
        .expect("flush learning");
    for file in ["dict/learned_freq.tsv", "dict/learned_bigram.tsv"] {
        let path = root.root().join(file);
        if path.exists() {
            let tsv = fs::read_to_string(&path).expect("utf8 learning tsv");
            assert!(!tsv.contains('｜'), "{tsv}");
            assert!(!tsv.contains('《'), "{tsv}");
            assert!(!tsv.contains('》'), "{tsv}");
        }
    }

    stop_test_app(app, root);
}

#[test]
fn real_mozc_auto_ruby_publication_regression() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets missing: {} / {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return;
    }

    let sandbox = TestSandbox::new("app_furi_real_mozc_auto_ruby");
    let root = sandbox.root();
    let dict = crate::ime::MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let lexicon = Arc::new(CompositeLexicon::static_only());
    let ime = build_ime_controller_with_lexicon(Box::new(dict), user_store, Arc::clone(&lexicon));
    let mut app = WriterApp::new(WriterAppDeps {
        config: AppConfig {
            auto_ruby_mode: true,
            ..AppConfig::default()
        },
        config_path: root.join("momoji.conf"),
        ime: Box::new(ime),
        lexicon,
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

    let char_to_key = |ch: char| match ch {
        'a' => KeyCode::A,
        'b' => KeyCode::B,
        'c' => KeyCode::C,
        'd' => KeyCode::D,
        'e' => KeyCode::E,
        'f' => KeyCode::F,
        'g' => KeyCode::G,
        'h' => KeyCode::H,
        'i' => KeyCode::I,
        'j' => KeyCode::J,
        'k' => KeyCode::K,
        'l' => KeyCode::L,
        'm' => KeyCode::M,
        'n' => KeyCode::N,
        'o' => KeyCode::O,
        'p' => KeyCode::P,
        'q' => KeyCode::Q,
        'r' => KeyCode::R,
        's' => KeyCode::S,
        't' => KeyCode::T,
        'u' => KeyCode::U,
        'v' => KeyCode::V,
        'w' => KeyCode::W,
        'x' => KeyCode::X,
        'y' => KeyCode::Y,
        'z' => KeyCode::Z,
        other => panic!("unexpected romaji char {other}"),
    };

    let convert_and_assert = |app: &mut WriterApp, romaji: &str, expected_opt: Option<&str>| {
        app.doc_buffer_mut().set_text("", None, true);
        for ch in romaji.chars() {
            app.handle_key_stroke(HardwareKeyStroke::simple(char_to_key(ch)));
        }
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
        let got = app.doc_buffer().text();
        if let Some(expected) = expected_opt {
            assert_eq!(got, expected, "romaji={romaji}");
        }
        // Invariant check on ALL real Mozc outputs: zero ruby spans covering
        // ASCII digits/letters, pure kana-only base, or standalone 〇〇.
        let projected = crate::writer::inline_text::project_paragraph(&got);
        for run in projected.runs() {
            if let crate::writer::inline_text::InlineRun::Ruby {
                base_range,
                ruby_range,
                ..
            } = run
            {
                let base = &got[base_range.clone()];
                let reading = &got[ruby_range.clone()];
                assert!(!reading.is_empty(), "empty reading in {got}");
                assert!(
                    !base.chars().any(|c| c.is_ascii_alphanumeric()),
                    "ascii inside ruby base: {got}"
                );
                assert!(
                    !base.chars().all(|c| c == '〇'),
                    "mask 〇〇 inside ruby base: {got}"
                );
                assert!(
                    !base
                        .chars()
                        .all(|c| ('\u{3040}'..='\u{30FF}').contains(&c) || c == 'ー'),
                    "kana-only ruby base: {got}"
                );
            }
        }
    };

    convert_and_assert(&mut app, "utsukushii", Some("｜美《うつく》しい"));
    convert_and_assert(&mut app, "iiau", Some("｜言《い》い｜合《あ》う"));
    convert_and_assert(&mut app, "omoidasu", Some("｜思《おも》い｜出《だ》す"));
    convert_and_assert(&mut app, "gomibako", Some("ゴミ｜箱《ばこ》"));
    convert_and_assert(&mut app, "keshigomu", Some("｜消《け》しゴム"));
    // Mozc OSS dictionary stores 国立国会図書館 as a single monolithic proper-noun token,
    // so only invariants (non-empty reading, no ASCII/kana-only/〇〇) are asserted here.
    convert_and_assert(&mut app, "kokuritsukokkaitoshokan", None);
    convert_and_assert(&mut app, "shinsekai", Some("｜新世界《しんせかい》"));
    convert_and_assert(&mut app, "kasumigaseki", None);
    convert_and_assert(&mut app, "marumaru", None);
    convert_and_assert(&mut app, "sannin", None);

    // Multi-clause >4-kanji compound nouns stay unmerged across clause boundaries.
    convert_and_assert(
        &mut app,
        "toukyoutoshibuyaku",
        Some("｜東京都《とうきょうと》｜渋谷区《しぶやく》"),
    );
    convert_and_assert(
        &mut app,
        "toukyoudaigakubungakubu",
        Some("｜東京大学《とうきょうだいがく》｜文学部《ぶんがくぶ》"),
    );
    // Single monolithic proper-noun token in Mozc OSS dictionary: invariant-checked only.
    convert_and_assert(&mut app, "seitokaishikkoubu", None);

    // Explicitly pick candidate surfaces when offered by Mozc (`3人`, `〇〇`) and verify
    // they stay plain without ruby over ASCII digits or mask characters.
    let pick_candidate_and_assert_plain = |app: &mut WriterApp, romaji: &str, target: &str| {
        app.doc_buffer_mut().set_text("", None, true);
        for ch in romaji.chars() {
            app.handle_key_stroke(HardwareKeyStroke::simple(char_to_key(ch)));
        }
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        let idx = app
            .ime
            .render_state()
            .active_candidates
            .iter()
            .position(|c| c.surface == target);
        if let Some(i) = idx {
            assert!(app.ime.focus_candidate_by_index(i));
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
            assert_eq!(
                app.doc_buffer().text(),
                target,
                "romaji={romaji} target={target}"
            );
        } else {
            let _ = app.ime.discard_composition();
        }
    };
    pick_candidate_and_assert_plain(&mut app, "sannin", "3人");
    pick_candidate_and_assert_plain(&mut app, "marumaru", "〇〇");

    stop_test_app(app, sandbox);
}

#[test]
fn ruby_features_disabled_profile_blocks_overlay_and_auto_ruby() {
    use crate::writer::inline_text::{
        project_paragraph_with_mode, InlineProjectionMode, InlineRun,
    };

    let (mut app, sandbox) = test_app("app_furi_ruby_disabled_profile");
    app.update_config(|cfg| cfg.auto_ruby_mode = true);
    let sample = "甲｜乙讀了《紅樓夢》";
    app.doc_buffer_mut().set_text(sample, Some(0), true);
    assert_eq!(
        app.doc_buffer().projection_mode(),
        InlineProjectionMode::ExplicitRuby
    );
    assert!(app.build_menu_state().auto_ruby_mode);

    app.set_typeset_profile(crate::writer::TYPESET_PROFILE_ZH_TW);
    // Already-open document switches to Plain and preserves 《書名號》 literally.
    assert_eq!(
        app.doc_buffer().typeset_profile(),
        crate::writer::TYPESET_PROFILE_ZH_TW
    );
    assert_eq!(
        app.doc_buffer().projection_mode(),
        InlineProjectionMode::Plain
    );
    let projected = project_paragraph_with_mode(sample, app.doc_buffer().projection_mode());
    assert!(projected.is_plain_identity());
    assert_eq!(projected.visible_base_text(), sample);
    assert!(projected
        .runs()
        .iter()
        .all(|run| matches!(run, InlineRun::Plain { .. })));

    // Newly created documents also inherit the active profile and Plain mode.
    let new_doc_id = app
        .workspace
        .add_clean_empty_document("draft_zh_tw_new.txt".to_string());
    let new_doc = app.document(new_doc_id).expect("new doc exists");
    assert_eq!(
        new_doc.buffer.typeset_profile(),
        crate::writer::TYPESET_PROFILE_ZH_TW
    );
    assert_eq!(
        new_doc.buffer.projection_mode(),
        InlineProjectionMode::Plain
    );

    // Status bar and menu view models mask auto_ruby_mode even if config still has true,
    // and expose ruby_features_enabled = false so the menu hides the Auto Ruby row.
    let menu_state = app.build_menu_state();
    assert!(!menu_state.ruby_features_enabled);
    assert!(!menu_state.auto_ruby_mode);
    // ParagraphTree metrics also switch to Plain mode (counting literal ｜ and 《》).
    assert_eq!(
        app.doc_buffer().text_metrics().visible_grapheme_count,
        unicode_segmentation::UnicodeSegmentation::graphemes(sample, true).count()
    );
    let snapshot = app.pane_render_snapshot(app.active_document_id());
    assert!(
        !app.build_writer_render_model(&snapshot, &[], 0, false)
            .auto_ruby_mode
    );

    // Ctrl+J, Ctrl+Shift+J, KatakanaHiragana, and Shift+KatakanaHiragana are ignored.
    for stroke in [
        ctrl_stroke(KeyCode::J),
        HardwareKeyStroke::with_mods(KeyCode::J, true, true, false),
        HardwareKeyStroke::simple(KeyCode::KatakanaHiragana),
        HardwareKeyStroke::with_mods(KeyCode::KatakanaHiragana, true, false, false),
    ] {
        assert_eq!(
            app.handle_key_stroke(stroke),
            RefreshMode::None,
            "stroke={stroke:?} must be a no-op when ruby_features_enabled is false"
        );
        assert!(app.editor_overlay().is_none());
        assert!(app.config().auto_ruby_mode);
    }

    // Direct, programmatic, and menu-enable calls are also safely gated.
    assert_eq!(app.open_furigana_edit_from_cursor(), RefreshMode::None);
    assert_eq!(
        app.open_furigana_edit(0..3, "甲", ""),
        Err(BindingInvalidReason::RubyDisabled)
    );
    assert!(app.editor_overlay().is_none());
    let mut hw = KoboHardware::detect();
    assert_eq!(
        app.apply_menu_action(crate::ui::MenuTouchAction::SetAutoRubyMode(true), &mut hw),
        RefreshMode::None
    );

    // Auto-ruby commit formatter returns plain surface even when explicitly requested.
    let conv = crate::ime::CommittedConversion {
        surface: "漢字".to_string(),
        clauses: vec![crate::ime::CommittedClause {
            surface: "漢字".to_string(),
            reading: "かんじ".to_string(),
            morphemes: vec![crate::ime::CommittedMorpheme {
                surface: "漢字".to_string(),
                reading: "かんじ".to_string(),
            }],
        }],
    };
    assert_eq!(app.format_body_ime_commit("漢字", Some(conv), true), "漢字");

    stop_test_app(app, sandbox);
}
