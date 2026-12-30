use super::*;
use crate::display::{DisplayBackend, DisplayError, DrawGrayRequest};
use crate::hardware::KoboHardware;
use crate::kernel::{HardwareKeyStroke, KeyCode, PairingPrompt, PairingPromptKind};
use crate::lexicon::{CompositeLexicon, LexiconStore};
use crate::ui::{LexiconTab, LexiconTouchAction};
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

struct TestEntry<'a> {
    headword: &'a str,
    reading: &'a str,
    brief_note: &'a str,
    definition: &'a str,
}

struct TestMember<'a> {
    surface: &'a str,
    reading: &'a str,
    usage: &'a str,
}

struct TestGroup<'a> {
    label: &'a str,
    usage_notes: &'a str,
    members: &'a [TestMember<'a>],
}

fn push_blob_str(blob: &mut Vec<u8>, s: &str) -> (u32, u32) {
    let off = u32::try_from(blob.len()).expect("blob fits u32");
    let len = u32::try_from(s.len()).expect("string fits u32");
    blob.extend_from_slice(s.as_bytes());
    (off, len)
}

fn build_test_mmlx(
    entries: &[TestEntry<'_>],
    groups: &[TestGroup<'_>],
    links: &[(&str, u32)],
) -> Vec<u8> {
    let mut sorted: Vec<&TestEntry<'_>> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        a.headword
            .as_bytes()
            .cmp(b.headword.as_bytes())
            .then_with(|| a.reading.as_bytes().cmp(b.reading.as_bytes()))
    });

    let mut reading_order: Vec<u32> = (0..sorted.len() as u32).collect();
    reading_order.sort_by(|&ia, &ib| {
        let a = sorted[ia as usize];
        let b = sorted[ib as usize];
        a.reading
            .as_bytes()
            .cmp(b.reading.as_bytes())
            .then_with(|| a.headword.as_bytes().cmp(b.headword.as_bytes()))
    });

    let mut sorted_links: Vec<(&str, u32)> = links.to_vec();
    sorted_links.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut blob = Vec::new();
    let mut entry_table = Vec::new();
    for entry in &sorted {
        let (h_off, h_len) = push_blob_str(&mut blob, entry.headword);
        let (r_off, r_len) = push_blob_str(&mut blob, entry.reading);
        let (b_off, b_len) = push_blob_str(&mut blob, entry.brief_note);
        let (d_off, d_len) = push_blob_str(&mut blob, entry.definition);
        for v in [h_off, h_len, r_off, r_len, b_off, b_len, d_off, d_len] {
            entry_table.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut reading_table = Vec::new();
    for idx in reading_order {
        reading_table.extend_from_slice(&idx.to_le_bytes());
    }

    let mut link_table = Vec::new();
    for (hw, gid) in &sorted_links {
        let (h_off, h_len) = push_blob_str(&mut blob, hw);
        for v in [h_off, h_len, *gid] {
            link_table.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut group_table = Vec::new();
    let mut member_table = Vec::new();
    let mut member_cursor = 0u32;
    for group in groups {
        let (l_off, l_len) = push_blob_str(&mut blob, group.label);
        let (u_off, u_len) = push_blob_str(&mut blob, group.usage_notes);
        let member_count = u32::try_from(group.members.len()).expect("member count");
        for v in [l_off, l_len, u_off, u_len, member_cursor, member_count] {
            group_table.extend_from_slice(&v.to_le_bytes());
        }
        for member in group.members {
            let (s_off, s_len) = push_blob_str(&mut blob, member.surface);
            let (r_off, r_len) = push_blob_str(&mut blob, member.reading);
            let (us_off, us_len) = push_blob_str(&mut blob, member.usage);
            for v in [s_off, s_len, r_off, r_len, us_off, us_len] {
                member_table.extend_from_slice(&v.to_le_bytes());
            }
        }
        member_cursor += member_count;
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MMLX");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_le_bytes());
    out.extend_from_slice(&member_cursor.to_le_bytes());
    out.extend_from_slice(&(sorted_links.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&entry_table);
    out.extend_from_slice(&reading_table);
    out.extend_from_slice(&link_table);
    out.extend_from_slice(&group_table);
    out.extend_from_slice(&member_table);
    out.extend_from_slice(&blob);
    out
}

fn sample_composite_lexicon() -> Arc<CompositeLexicon> {
    let entries = [
        TestEntry {
            headword: "薔薇",
            reading: "ばら",
            brief_note: "バラ科の低木・花",
            definition: "トゲを持つ美しい花を咲かせる植物。",
        },
        TestEntry {
            headword: "ローズ",
            reading: "ろーず",
            brief_note: "西洋風の呼称",
            definition: "薔薇の外来語表記。",
        },
        TestEntry {
            headword: "バラ",
            reading: "ばら",
            brief_note: "カタカナ表記",
            definition: "薔薇の片仮名表記。",
        },
        TestEntry {
            headword: "美しい",
            reading: "うつくしい",
            brief_note: "見た目が整い立派",
            definition: "心や目を楽しませるほど整っているさま。",
        },
        TestEntry {
            headword: "麗しい",
            reading: "うるわしい",
            brief_note: "気品ある美しさ",
            definition: "端正で美しく心和むさま。",
        },
        TestEntry {
            headword: "華麗",
            reading: "かれい",
            brief_note: "華やかで美しい",
            definition: "豪華で目を見張る美しさ。",
        },
        TestEntry {
            headword: "前漢",
            reading: "ぜんかん",
            brief_note: "中国の王朝（前期）",
            definition: "紀元前202年から続いた漢王朝前期。",
        },
        TestEntry {
            headword: "西漢",
            reading: "せいかん",
            brief_note: "前漢の別称",
            definition: "都が長安（西）にあったことに由来する呼称。",
        },
        TestEntry {
            headword: "静寂",
            reading: "せいじゃく",
            brief_note: "物音のない静けさ",
            definition: "静まり返って音が絶えた状態。",
        },
        TestEntry {
            headword: "寂寞",
            reading: "せきばく",
            brief_note: "ひっそり寂しい",
            definition: "物寂しく静かなさま。",
        },
    ];
    let g0 = [
        TestMember {
            surface: "薔薇",
            reading: "ばら",
            usage: "▽赤い薔薇",
        },
        TestMember {
            surface: "ローズ",
            reading: "",
            usage: "▽ローズの香り",
        },
        TestMember {
            surface: "バラ",
            reading: "",
            usage: "",
        },
    ];
    let g1 = [
        TestMember {
            surface: "美しい",
            reading: "",
            usage: "▽美しい花",
        },
        TestMember {
            surface: "麗しい",
            reading: "",
            usage: "▽麗しい風景",
        },
        TestMember {
            surface: "華麗",
            reading: "",
            usage: "",
        },
    ];
    let g2 = [
        TestMember {
            surface: "前漢",
            reading: "",
            usage: "",
        },
        TestMember {
            surface: "西漢",
            reading: "",
            usage: "",
        },
    ];
    let g3 = [
        TestMember {
            surface: "静寂",
            reading: "",
            usage: "▽夜の静寂",
        },
        TestMember {
            surface: "寂寞",
            reading: "",
            usage: "▽寂寞たる荒野",
        },
    ];
    let g4 = [
        TestMember {
            surface: "静寂",
            reading: "",
            usage: "",
        },
        TestMember {
            surface: "無音",
            reading: "",
            usage: "▽無音の部屋",
        },
    ];
    let groups = [
        TestGroup {
            label: "薔薇の類語",
            usage_notes: "1. 「薔薇」は和風の漢字表記。",
            members: &g0,
        },
        TestGroup {
            label: "美しさの類語",
            usage_notes: "1. 「美しい」は最も一般的。",
            members: &g1,
        },
        TestGroup {
            label: "前漢の別称",
            usage_notes: "",
            members: &g2,
        },
        TestGroup {
            label: "静けさの類語",
            usage_notes: "1. 「静寂」は音のない静けさ。\n2. 「寂寞」は寂しさを含む。",
            members: &g3,
        },
        TestGroup {
            label: "音がないこと",
            usage_notes: "1. 「無音」は物理的に音がないこと。",
            members: &g4,
        },
    ];
    let links = [
        ("薔薇", 0),
        ("ローズ", 0),
        ("バラ", 0),
        ("美しい", 1),
        ("麗しい", 1),
        ("華麗", 1),
        ("前漢", 2),
        ("西漢", 2),
        ("静寂", 3),
        ("寂寞", 3),
        ("静寂", 4),
        ("無音", 4),
        ("類語のみ語", 4),
    ];
    let store =
        LexiconStore::from_bytes(build_test_mmlx(&entries, &groups, &links)).expect("valid mmlx");
    Arc::new(CompositeLexicon::new(Some(store)))
}

fn test_app_with_lexicon(tag: &str, lexicon: Arc<CompositeLexicon>) -> (WriterApp, TestSandbox) {
    let sandbox = TestSandbox::new(&format!("app_{tag}"));
    let root = sandbox.root();
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let ime = build_ime_controller_with_lexicon(
        Box::new(EmptyKkcDictionary),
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

#[test]
fn plain_word_lookup_navigation_replace_and_single_undo() {
    // 1. static_only fallback (homophones only, no MMLX synonyms).
    let (mut static_app, static_root) = test_app("lex_overlay_static_only");
    static_app
        .doc_buffer_mut()
        .set_text("長さを測る。", None, true);
    let measure_pos = "長さを".len();
    static_app
        .doc_buffer_mut()
        .set_cursor_and_selection(measure_pos, None);
    assert_eq!(
        static_app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    match static_app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "測る");
            assert_eq!(state.query_reading.as_deref(), Some("はかる"));
            assert_eq!(state.active_tab, LexiconTab::Dictionary);
            assert!(!state.read_only);
            assert!(state
                .candidates
                .iter()
                .all(|c| c.kind == LexiconCandidateKind::Homophone));
            assert!(state.candidates.iter().any(|c| c.surface == "計る"));
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    // Enter on Dictionary tab is a no-op; Tab switches to Thesaurus.
    assert_eq!(
        static_app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::None
    );
    assert_eq!(
        static_app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        static_app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        static_app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Up)),
        RefreshMode::QualityGc16
    );
    let chosen_surface = match static_app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => state.candidates[0].surface.clone(),
        other => panic!("expected Lexicon overlay, got {other:?}"),
    };
    assert_eq!(
        static_app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert!(static_app.editor_overlay().is_none());
    assert_eq!(
        static_app.doc_buffer().text(),
        format!("長さを{chosen_surface}。")
    );
    assert!(static_app.doc_dirty());
    assert_eq!(
        static_app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
        RefreshMode::QualityGc16
    );
    assert_eq!(static_app.doc_buffer().text(), "長さを測る。");
    stop_test_app(static_app, static_root);

    // 2. MMLX v2 synonym replacement + single Undo.
    let (mut app, root) = test_app_with_lexicon("lex_overlay_mmlx", sample_composite_lexicon());
    app.doc_buffer_mut().set_text("夜の静寂。", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "静寂");
            assert_eq!(state.active_tab, LexiconTab::Thesaurus);
            assert_eq!(state.synonym_groups.len(), 2);
            assert_eq!(state.candidates[0].surface, "寂寞");
            assert_eq!(state.candidates[0].kind, LexiconCandidateKind::Synonym);
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "夜の寂寞。");
    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), "夜の静寂。");
    stop_test_app(app, root);
}

#[test]
fn ruby_word_replace_strips_obsolete_reading_and_undoes_exact_bytes() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_ruby", sample_composite_lexicon());
    let orig = "赤い｜薔薇《ばら》が咲く";
    app.doc_buffer_mut().set_text(orig, None, true);
    let inside_base = "赤い｜薔".len();
    app.doc_buffer_mut()
        .set_cursor_and_selection(inside_base, None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "薔薇");
            assert_eq!(state.query_reading.as_deref(), Some("ばら"));
            assert_eq!(state.candidates[0].surface, "ローズ");
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "赤いローズが咲く");
    assert!(!app.doc_buffer().text().contains("《ばら》"));

    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);
    stop_test_app(app, root);
}

#[test]
fn inflected_longest_match_fallback_and_empty_paragraph_handling() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_longest", sample_composite_lexicon());
    app.doc_buffer_mut().set_text("とても美しい花", None, true);
    let on_kanji = "とても".len();
    app.doc_buffer_mut()
        .set_cursor_and_selection(on_kanji, None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "美しい");
            assert_eq!(state.candidates[0].surface, "麗しい");
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "とても麗しい花");

    // Unrecorded word falls back cleanly and shows empty-state overlay.
    app.doc_buffer_mut().set_text("未登録語", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(0, None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "未登録語");
            assert!(state.definitions.is_empty());
            assert!(state.candidates.is_empty());
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::None
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::ForceFull
    );

    // Empty / whitespace-only paragraph does not open and sets transient notice.
    for text in ["", "   　"] {
        app.doc_buffer_mut().set_text(text, None, true);
        app.clear_transient_notice();
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
            RefreshMode::QualityGc16
        );
        assert!(app.editor_overlay().is_none());
        assert!(app.status_notice().is_some());
    }
    stop_test_app(app, root);
}

#[test]
fn partial_ruby_selection_preserves_unselected_base_char_and_undoes() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_partial", sample_composite_lexicon());
    let orig = "前｜漢字《かんじ》後";
    app.doc_buffer_mut().set_text(orig, None, true);
    let sel_end = "前｜漢".len();
    app.doc_buffer_mut()
        .set_cursor_and_selection(sel_end, Some(0));

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "前漢");
            assert_eq!(state.candidates[0].surface, "西漢");
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "西漢字後");

    app.handle_key_stroke(ctrl_stroke(KeyCode::Z));
    assert_eq!(app.doc_buffer().text(), orig);
    stop_test_app(app, root);
}

#[test]
fn multi_paragraph_selection_rejects_cleanly_with_notice() {
    let (mut app, root) =
        test_app_with_lexicon("lex_overlay_multi_para", sample_composite_lexicon());
    app.doc_buffer_mut().set_text("一段落\n二段落", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(15, Some(0));
    app.clear_transient_notice();

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.status_notice().is_some());
    assert_eq!(app.doc_buffer().text(), "一段落\n二段落");
    stop_test_app(app, root);
}

#[test]
fn read_only_bak_pane_and_draft_focus_block_write_back() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_readonly", sample_composite_lexicon());
    let draft_id = app.current_draft_id().to_string();
    app.drafts.save_draft(&draft_id, "夜の静寂。").unwrap();
    app.drafts.reset_backup_cycle();
    app.drafts.save_draft(&draft_id, "朝の光。").unwrap();

    assert_eq!(app.toggle_split_diff(), RefreshMode::ForceFull);
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    assert!(app.active_document().is_read_only());
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert!(state.read_only);
            assert_eq!(state.query_word, "静寂");
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Num1)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "夜の静寂。");
    assert!(app.editor_overlay().is_some());
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());

    // Draft focus mode also marks overlay read-only and blocks mutation.
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().set_text("夜の静寂。", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);
    app.update_config(|c| c.draft_focus_mode = true);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => assert!(state.read_only),
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
    assert_eq!(app.doc_buffer().text(), "夜の静寂。");
    stop_test_app(app, root);
}

#[test]
fn touch_tabs_groups_candidates_and_outside_dismiss_work() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_touch", sample_composite_lexicon());
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    app.doc_buffer_mut().set_text("夜の静寂。", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);

    // Open on Dictionary tab -> tap Thesaurus tab -> tap NextGroup -> tap candidate 0 (無音).
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let thes_btn = app.last_lexicon_layout().unwrap().thesaurus_tab_btn;
    let (tx, ty) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        thes_btn.center_x(),
        thes_btn.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(tx, ty, &mut hw),
        RefreshMode::QualityGc16
    );
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let next_group = app
        .last_lexicon_layout()
        .unwrap()
        .next_group_btn
        .expect("next group button for multi-group word");
    let (gx, gy) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        next_group.center_x(),
        next_group.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(gx, gy, &mut hw),
        RefreshMode::QualityGc16
    );
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let row_rect = app.last_lexicon_layout().unwrap().candidate_rows[0].rect;
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        row_rect.center_x(),
        row_rect.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert!(app.last_lexicon_layout().is_none());
    assert_eq!(app.doc_buffer().text(), "夜の無音。");

    // Outside tap over inactive split pane dismisses without switching panes.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert_eq!(app.active_pane_id(), PaneId::Primary);
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let layout = app.last_lexicon_layout().expect("layout cached").clone();
    assert_eq!(layout.hit_test(2.0, 2.0), LexiconTouchAction::OutsideCard);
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
    assert!(app.last_lexicon_layout().is_none());
    assert_eq!(app.active_pane_id(), PaneId::Primary);

    // Read-only tap on thesaurus-only word `無音` (auto-focused on Thesaurus) highlights without mutating.
    app.update_config(|c| c.draft_focus_mode = true);
    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.active_tab, LexiconTab::Thesaurus);
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let ro_row = app
        .last_lexicon_layout()
        .expect("layout cached")
        .candidate_rows[0]
        .rect;
    let (rx, ry) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        ro_row.center_x(),
        ro_row.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(rx, ry, &mut hw),
        RefreshMode::QualityGc16
    );
    assert!(app.editor_overlay().is_some());
    assert_eq!(app.doc_buffer().text(), "夜の無音。");

    stop_test_app(app, root);
}

#[test]
fn dual_tab_scrolling_group_switching_and_empty_dict_auto_focus_thesaurus() {
    let long_def = (1..=30)
        .map(|i| format!("{i}. 長い辞典解説の行です。"))
        .collect::<Vec<_>>()
        .join("\n");
    let entries = [TestEntry {
        headword: "長文",
        reading: "ちょうぶん",
        brief_note: "長い定義",
        definition: &long_def,
    }];
    let g0 = [
        TestMember {
            surface: "長文",
            reading: "",
            usage: "▽長文を書く",
        },
        TestMember {
            surface: "大作",
            reading: "",
            usage: "▽大作に挑む",
        },
    ];
    let g1 = [
        TestMember {
            surface: "長文",
            reading: "",
            usage: "",
        },
        TestMember {
            surface: "長編",
            reading: "",
            usage: "▽長編小説",
        },
    ];
    let long_notes = (1..=30)
        .map(|i| format!("{i}. 使い分けの解説。"))
        .collect::<Vec<_>>()
        .join("\n");
    let groups = [
        TestGroup {
            label: "長い文章",
            usage_notes: &long_notes,
            members: &g0,
        },
        TestGroup {
            label: "長い作品",
            usage_notes: "1. 「長編」は小説など。",
            members: &g1,
        },
    ];
    let links = [("長文", 0), ("長文", 1), ("類語のみ", 1)];
    let store =
        LexiconStore::from_bytes(build_test_mmlx(&entries, &groups, &links)).expect("valid mmlx");
    let (mut app, root) = test_app_with_lexicon(
        "lex_overlay_scroll",
        Arc::new(CompositeLexicon::new(Some(store))),
    );
    let fb = NoopDisplay::new(600, 800);

    app.doc_buffer_mut().set_text("長文", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(0, None);
    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
    app.render_and_flush(&fb, RefreshMode::ForceFull);

    // Dictionary scroll down, page down, home.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(s)) => assert!(s.dict_scroll_line > 0),
        other => panic!("expected Lexicon, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::PageDown)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Home)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(s)) => assert_eq!(s.dict_scroll_line, 0),
        other => panic!("expected Lexicon, got {other:?}"),
    }

    // Tab -> Thesaurus notes scroll -> Right switches group & resets notes scroll.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::PageDown)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(s)) => assert!(s.notes_scroll_line > 0),
        other => panic!("expected Lexicon, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Right)),
        RefreshMode::QualityGc16
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(s)) => {
            assert_eq!(s.active_group_index, 1);
            assert_eq!(s.notes_scroll_line, 0);
            assert_eq!(s.candidates[0].surface, "長編");
        }
        other => panic!("expected Lexicon, got {other:?}"),
    }
    app.close_editor_overlay();

    // Thesaurus-only entry opens directly on Thesaurus tab.
    app.doc_buffer_mut().set_text("類語のみ", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(0, None);
    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(s)) => {
            assert_eq!(s.active_tab, LexiconTab::Thesaurus);
            assert!(s.definitions.is_empty());
            assert_eq!(s.synonym_groups.len(), 1);
        }
        other => panic!("expected Lexicon, got {other:?}"),
    }

    stop_test_app(app, root);
}

#[test]
fn preemption_clears_lexicon_overlay_and_cached_layout() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_preempt", sample_composite_lexicon());
    let fb = NoopDisplay::new(600, 800);
    app.doc_buffer_mut().set_text("夜の静寂。", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("夜の".len(), None);

    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert!(app.last_lexicon_layout().is_some());
    app.teardown_transient_modes(TeardownReason::Sleep);
    assert!(app.editor_overlay().is_none());
    assert!(app.last_lexicon_layout().is_none());

    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    app.set_menu_open(true);
    assert!(app.editor_overlay().is_none());
    assert!(app.last_lexicon_layout().is_none());
    app.set_menu_open(false);

    app.handle_key_stroke(ctrl_stroke(KeyCode::T));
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
    assert!(app.last_lexicon_layout().is_none());

    stop_test_app(app, root);
}

#[test]
fn outline_list_ignores_ctrl_t_and_stale_token_aborts_safely() {
    let (mut app, root) =
        test_app_with_lexicon("lex_overlay_outline_stale", sample_composite_lexicon());
    app.doc_buffer_mut()
        .set_text("# 章\n夜の静寂。", None, true);
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    assert!(app.outline_focused());

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::None
    );
    assert!(app.editor_overlay().is_none());

    assert_eq!(app.focus_primary_editor(), RefreshMode::QualityGc16);
    app.doc_buffer_mut()
        .set_cursor_and_selection("# 章\n夜の".len(), None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    assert!(matches!(
        app.editor_overlay(),
        Some(EditorOverlay::Lexicon(_))
    ));

    app.doc_buffer_mut().insert("!");
    let after_mutation = app.doc_buffer().text().into_owned();
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), after_mutation);
    assert!(app.status_notice().is_some());

    stop_test_app(app, root);
}

#[test]
fn lexicon_overlay_targets_iteration_and_ideograph_marks_intact() {
    let (mut app, root) = test_app_with_lexicon("lex_overlay_marks", sample_composite_lexicon());

    for (text, mark_offset) in [("人々", "人".len()), ("〆切", 0)] {
        for cur in [0, mark_offset] {
            app.doc_buffer_mut().set_text(text, None, true);
            app.doc_buffer_mut().set_cursor_and_selection(cur, None);
            assert_eq!(
                app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
                RefreshMode::ForceFull
            );
            match app.editor_overlay() {
                Some(EditorOverlay::Lexicon(state)) => {
                    assert_eq!(state.query_word, text, "text={text} cur={cur}");
                }
                other => panic!("expected Lexicon overlay for {text} at {cur}, got {other:?}"),
            }
            app.close_editor_overlay();
        }
    }

    stop_test_app(app, root);
}

#[test]
fn longest_dict_match_does_not_slice_into_adjacent_ruby_span() {
    let entries = [TestEntry {
        headword: "大東",
        reading: "だいとう",
        brief_note: "合成テスト語",
        definition: "ルビ境界跨ぎ回帰テスト用の語。",
    }];
    let store = LexiconStore::from_bytes(build_test_mmlx(&entries, &[], &[])).expect("valid mmlx");
    let lexicon = Arc::new(CompositeLexicon::new(Some(store)));
    let (mut app, root) = test_app_with_lexicon("lex_ruby_boundary", lexicon);

    app.doc_buffer_mut()
        .set_text("大｜東京《とうきょう》", None, true);
    app.doc_buffer_mut().set_cursor_and_selection(0, None);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::T)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "大");
            assert_eq!(state.binding.raw_range, 0.."大".len());
        }
        other => panic!("expected Lexicon overlay, got {other:?}"),
    }

    stop_test_app(app, root);
}
