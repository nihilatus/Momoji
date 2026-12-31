use super::*;
use crate::kernel::ImeCandidate;
use crate::kernel::{
    BtDeviceRow, ImePrefs, RectF, ScreenOrientation, WriterFontFamily, WritingDirection,
    FONT_SIZE_DEFAULT_PX, FONT_WEIGHT_DEFAULT,
};
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::ui::overlay_menu::compute_menu_layout;
use crate::writer::{
    prepare_visible_window, BodyInsets, DraftSummary, PaneLayoutCache, RecoveryCandidate,
    RecoveryKind, WindowPrepInput, WriterDocumentBuffer, WriterTypography, WriterViewport,
    DEFAULT_RUBY_SCALE_PERMILLE,
};
use std::path::PathBuf;

fn render_test_screen(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    typography: WriterTypography,
    model: &WriterRenderModel<'_>,
    buf: &WriterDocumentBuffer,
) -> BodyRenderOutput {
    let body_rect = RectF::new(
        0.0,
        0.0,
        canvas.width as f32,
        canvas.height as f32 - STATUS_BAR_HEIGHT,
    );
    let window = prepare_visible_window(
        viewport,
        cache,
        fonts,
        &WindowPrepInput {
            body_rect,
            insets: BodyInsets::DEFAULT,
            typography,
            buf,
            inline: None,
            phantom_gap: None,
        },
    );
    render_writer_screen(
        canvas,
        fonts,
        &PreparedScreenFrame {
            pane: PreparedPaneFrame {
                window: &window,
                buf,
                cache,
                diff: None,
            },
            viewport,
            model,
        },
    )
}

#[test]
fn overlay_menu_state_default_aligns_with_kernel_defaults() {
    let state = OverlayMenuState::default();
    assert_eq!(state.active_tab, MenuTab::Basic);
    assert_eq!(state.direction, WritingDirection::VerticalRl);
    assert_eq!(state.orientation, ScreenOrientation::Landscape90);
    assert_eq!(state.font_family, WriterFontFamily::Mincho);
    assert_eq!(state.font_size_px, FONT_SIZE_DEFAULT_PX);
    assert_eq!(state.font_weight, FONT_WEIGHT_DEFAULT);
    assert_eq!(state.ime, ImePrefs::default());
    assert!(!state.draft_focus_mode);
    assert!(!state.auto_ruby_mode);
    assert_eq!(state.brightness, 0);
    assert_eq!(state.warmth, 0);
    assert!(!state.has_brightness && !state.has_warmth);
    assert!(state.drafts.is_empty() && state.current_draft_id.is_empty());
    assert!(state.bt_devices.is_empty() && state.bt_status == crate::kernel::BtStatusKind::Idle);
}

#[test]
fn five_tab_menu_hit_tests_bluetooth_tab_and_buttons() {
    let mut state = OverlayMenuState {
        active_tab: MenuTab::Basic,
        exit_confirm_armed: false,
        has_bluetooth: true,
        device_name: "Kobo",
        genko_cells_per_sheet: crate::writer::TYPESET_PROFILE_JA.genko_cells_per_sheet(),
        brightness: 40,
        warmth: 20,
        has_brightness: true,
        has_warmth: true,
        battery_pct: 85,
        is_charging: false,
        direction: WritingDirection::VerticalRl,
        orientation: ScreenOrientation::Landscape90,
        font_size_px: 44,
        font_weight: 0,
        font_family: WriterFontFamily::Mincho,
        ime: ImePrefs::default(),
        draft_focus_mode: false,
        ruby_features_enabled: true,
        auto_ruby_mode: false,
        drafts: Vec::new(),
        current_draft_id: String::new(),
        draft_page: 0,
        user_dict_word_count: 0,
        outline_open: false,
        split_enabled: false,
        split_diff_enabled: false,
        open_draft_in_secondary: false,
        bt_powered: false,
        bt_scanning: false,
        bt_status: crate::kernel::BtStatusKind::Custom("待機中".into()),
        bt_connecting_mac: None,
        bt_active_keyboard_name: None,
        bt_devices: vec![BtDeviceRow {
            mac: "AA:BB:CC:DD:EE:FF".into(),
            name: "HHKB-Hybrid_1".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        }],
        bt_page: 0,
    };

    let layout = compute_menu_layout(1448, 1072);
    let bt_tab_rect = layout
        .tab_btns
        .iter()
        .find(|(t, _)| *t == MenuTab::Bluetooth)
        .unwrap()
        .1;
    assert_eq!(
        hit_test_overlay_menu(
            1448,
            1072,
            &state,
            bt_tab_rect.center_x(),
            bt_tab_rect.center_y()
        ),
        MenuTouchAction::SelectTab(MenuTab::Bluetooth)
    );

    state.active_tab = MenuTab::Bluetooth;
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    render_overlay_menu(&mut canvas, &mut fonts, &state);

    // Tapping a device row while it is connecting returns BtCancelConnect
    state.bt_connecting_mac = Some("AA:BB:CC:DD:EE:FF".into());
    render_overlay_menu(&mut canvas, &mut fonts, &state);
    let row_y = layout.body_top + 142.0 + 32.0;
    let row_x = layout.card.left + 120.0;
    assert_eq!(
        hit_test_overlay_menu(1448, 1072, &state, row_x, row_y),
        MenuTouchAction::BtCancelConnect
    );
    state.bt_connecting_mac = None;

    // Two-stage exit confirmation
    assert_eq!(
        hit_test_overlay_menu(
            1448,
            1072,
            &state,
            layout.exit_btn.center_x(),
            layout.exit_btn.center_y()
        ),
        MenuTouchAction::ArmExitConfirm
    );
    state.exit_confirm_armed = true;
    assert_eq!(
        hit_test_overlay_menu(
            1448,
            1072,
            &state,
            layout.exit_btn.center_x(),
            layout.exit_btn.center_y()
        ),
        MenuTouchAction::ConfirmExit
    );
}

#[test]
fn writer_screen_and_candidate_bar_render_without_panic() {
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let cands = vec![
        ImeCandidate {
            surface: "測る".into(),
            reading: "はかる".into(),
            note: Some("長さ・高さ・深さ・面積".into()),
            is_learned: false,
        },
        ImeCandidate {
            surface: "計る".into(),
            reading: "はかる".into(),
            note: Some("時間・数・計算".into()),
            is_learned: false,
        },
    ];
    let model = WriterRenderModel {
        file_name: "draft_1.txt",
        doc_dirty: false,
        committed_char_count: 8,
        committed_genko_cells: 8,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 90,
        is_charging: false,
        bt_keyboard_connected: true,
        status_notice: None,
        show_candidate_bar: true,
        candidates: &cands,
        selected_candidate_index: 0,
    };
    let mut buf = WriterDocumentBuffer::new("吾輩は猫である。");
    buf.move_cursor("吾輩は猫である。".len(), false);
    let mut cache = PaneLayoutCache::new();
    let output = render_test_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WriterTypography {
            direction: WritingDirection::VerticalRl,
            family: WriterFontFamily::Mincho,
            font_size_px: 44.0,
            weight_level: 0,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: crate::writer::TYPESET_PROFILE_JA,
        },
        &model,
        &buf,
    );
    assert_eq!(output.metrics.calls, 1);
    let bar = output
        .candidate_bar
        .expect("candidate bar layout should be produced");
    assert_eq!(bar.slots.len(), 2);
    assert!(bar.note_rect.is_some());
    assert_eq!(bar.note_text.as_deref(), Some("▶ 長さ・高さ・深さ・面積"));
}

#[test]
fn split_geometry_matches_phase4a_rules_for_all_orientations() {
    // Portrait logical + horizontal writing: stacked, primary on top.
    let g = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    assert!(!g.vertical_divider);
    assert_eq!(g.primary.top, 0.0);
    assert!(g.primary.bottom < g.secondary.top);
    assert_eq!(g.divider.bottom - g.divider.top, SPLIT_DIVIDER_THICKNESS);
    assert_eq!(g.secondary.bottom, 1448.0 - STATUS_BAR_HEIGHT);

    // Landscape logical + horizontal writing: side by side, primary left.
    let g = compute_split_geometry(1448, 1072, WritingDirection::Horizontal);
    assert!(g.vertical_divider);
    assert_eq!(g.primary.left, 0.0);
    assert!(g.primary.right < g.secondary.left);
    assert_eq!(g.divider.right - g.divider.left, SPLIT_DIVIDER_THICKNESS);
    assert_eq!(g.secondary.right, 1448.0);
    assert_eq!(g.primary.bottom, 1072.0 - STATUS_BAR_HEIGHT);

    // Portrait logical + vertical writing: side by side, primary RIGHT
    // (right-to-left reading flow), secondary left.
    let g = compute_split_geometry(1072, 1448, WritingDirection::VerticalRl);
    assert!(g.vertical_divider);
    assert_eq!(g.secondary.left, 0.0);
    assert!(g.secondary.right < g.primary.left);
    assert_eq!(g.primary.right, 1072.0);

    // Landscape logical + vertical writing: primary right as well.
    let g = compute_split_geometry(1448, 1072, WritingDirection::VerticalRl);
    assert!(g.vertical_divider);
    assert!(g.secondary.right < g.primary.left);
    assert_eq!(g.primary.right, 1448.0);
    assert_eq!(g.secondary.left, 0.0);

    // Title rects sit at each pane's top with the fixed height.
    let title = g.title_rect(true);
    assert_eq!(title.top, g.primary.top);
    assert_eq!(title.bottom - title.top, SPLIT_TITLE_HEIGHT);
}

#[test]
fn recovery_dialog_renders_and_hit_tests_buttons() {
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    let candidate = RecoveryCandidate {
        draft_id: "draft_1.txt".into(),
        kind: RecoveryKind::TempFile,
        recovery_path: PathBuf::from("draft_1.txt.tmp"),
        recovery_summary: DraftSummary {
            id: "draft_1.txt".into(),
            file_name: "draft_1.txt".into(),
            title_preview: "第一章".into(),
            char_count: 420,
            genko_cells: 420,
            last_modified_secs: 2000,
        },
        main_summary: Some(DraftSummary {
            id: "draft_1.txt".into(),
            file_name: "draft_1.txt".into(),
            title_preview: "第一章".into(),
            char_count: 350,
            genko_cells: 350,
            last_modified_secs: 1800,
        }),
    };

    render_recovery_dialog(&mut canvas, &mut fonts, &candidate, 2);

    // Card is centered at (724, 536) with size 820x560 => card.bottom = 816
    assert_eq!(
        hit_test_recovery_dialog(1448, 1072, 500.0, 680.0),
        RecoveryDialogAction::Accept
    );
    assert_eq!(
        hit_test_recovery_dialog(1448, 1072, 950.0, 680.0),
        RecoveryDialogAction::Discard
    );
    assert_eq!(
        hit_test_recovery_dialog(1448, 1072, 724.0, 760.0),
        RecoveryDialogAction::Defer
    );
    assert_eq!(
        hit_test_recovery_dialog(1448, 1072, 10.0, 10.0),
        RecoveryDialogAction::None
    );

    let layout = compute_recovery_dialog_layout(1448, 1072);
    assert_eq!(
        layout.hit_test(layout.accept_btn.center_x(), layout.accept_btn.center_y()),
        RecoveryDialogAction::Accept
    );
    assert_eq!(
        layout.hit_test(layout.discard_btn.center_x(), layout.discard_btn.center_y()),
        RecoveryDialogAction::Discard
    );
    assert_eq!(
        layout.hit_test(layout.defer_btn.center_x(), layout.defer_btn.center_y()),
        RecoveryDialogAction::Defer
    );
    assert_eq!(layout.hit_test(10.0, 10.0), RecoveryDialogAction::None);
}

#[test]
fn ui_symbols_and_rendered_screens_are_covered_by_gothic_font() {
    use crate::kernel::{PairingPrompt, PairingPromptKind};
    use std::fs;
    use std::path::Path;

    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let fonts_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/momoji-assets")
        .join("fonts");
    let gothic_path = fonts_dir.join("NotoSansJP-VF.ttf");
    if !gothic_path.is_file() {
        if require_real_assets {
            panic!(
                    "required real asset is missing: {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                    gothic_path.display()
                );
        }
        return;
    }

    let gothic_bytes = fs::read(&gothic_path).expect("read NotoSansJP-VF.ttf");
    let font_ref = swash::FontRef::from_index(&gothic_bytes, 0).expect("valid NotoSansJP-VF.ttf");
    let charmap = font_ref.charmap();

    for ch in [
        '▶', '◀', '−', '＋', '°', '・', '、', '。', '「', '」', '！', '（', '）', '／', '：', '？',
        '\u{3000}', // Phase 4A review: read-only notice/tag glyphs
        '読', '専', '取', '編', '集', '同', '稿', '割',
        // Phase 4B outline panel: 見出しなし（行頭に # を入力）,
        // （無題）, ◀ 前へ / 次へ ▶, ×, … and the "{}字" counter.
        '見', '出', '行', '頭', '入', '力', '無', '題', '前', '次', '字', '×', '…',
        // Phase 4C: アウトライン / 分割表示・分割終了 / 副画面で開く /
        // 差分比較・[差分]・差分なし / バックアップ(.bak)がありません.
        'ア', 'ウ', 'ト', 'ラ', 'イ', 'ン', '表', '示', '終', '了', '副', '画', '面', 'で', '開',
        'く', '差', '分', '比', '較', 'バ', 'ッ', 'ク', 'プ', 'が', 'な', 'い', 'ま', 'せ', 'ん',
        'し', 'あ', 'り',
    ] {
        assert_ne!(
            charmap.map(ch),
            0,
            "UI symbol {:?} (U+{:04X}) must exist in NotoSansJP-VF.ttf",
            ch,
            ch as u32
        );
    }

    let mut fonts = SwashFontEngine::load_from_dir(&fonts_dir);
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut viewport = WriterViewport::default();
    let cands = vec![
        ImeCandidate {
            surface: "測る".into(),
            reading: "はかる".into(),
            note: Some("長さ・高さ・深さ・面積".into()),
            is_learned: false,
        },
        ImeCandidate {
            surface: "計る".into(),
            reading: "はかる".into(),
            note: Some("時間・数・計算".into()),
            is_learned: false,
        },
    ];

    let model_cand = WriterRenderModel {
        file_name: "draft_1.txt",
        doc_dirty: true,
        committed_char_count: 8,
        committed_genko_cells: 8,
        ime_mode_badge: "あ",
        draft_focus_mode: true,
        auto_ruby_mode: false,
        battery_pct: 90,
        is_charging: true,
        bt_keyboard_connected: true,
        status_notice: None,
        show_candidate_bar: true,
        candidates: &cands,
        selected_candidate_index: 0,
    };
    let mut symbol_buf = WriterDocumentBuffer::new("吾輩は猫である。");
    symbol_buf.move_cursor("吾輩は猫である。".len(), false);
    let mut symbol_cache = PaneLayoutCache::new();
    render_test_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut symbol_cache,
        WriterTypography {
            direction: WritingDirection::Horizontal,
            family: WriterFontFamily::Gothic,
            font_size_px: 44.0,
            weight_level: 0,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: crate::writer::TYPESET_PROFILE_JA,
        },
        &model_cand,
        &symbol_buf,
    );

    let model_status = WriterRenderModel {
        show_candidate_bar: false,
        is_charging: false,
        bt_keyboard_connected: false,
        status_notice: Some("保存しました: draft_1.txt"),
        ..model_cand
    };
    render_test_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut symbol_cache,
        WriterTypography {
            direction: WritingDirection::Horizontal,
            family: WriterFontFamily::Gothic,
            font_size_px: 44.0,
            weight_level: 0,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: crate::writer::TYPESET_PROFILE_JA,
        },
        &model_status,
        &symbol_buf,
    );

    let model_bat = WriterRenderModel {
        status_notice: None,
        is_charging: true,
        ..model_cand
    };
    render_test_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut symbol_cache,
        WriterTypography {
            direction: WritingDirection::VerticalRl,
            family: WriterFontFamily::Gothic,
            font_size_px: 44.0,
            weight_level: 0,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: crate::writer::TYPESET_PROFILE_JA,
        },
        &model_bat,
        &symbol_buf,
    );

    let drafts: Vec<DraftSummary> = (1..=6)
        .map(|i| DraftSummary {
            id: format!("draft_{}.txt", i),
            file_name: format!("draft_{}.txt", i),
            title_preview: format!("第{}章", i),
            char_count: i * 100,
            genko_cells: i * 100,
            last_modified_secs: 2000,
        })
        .collect();
    let bt_devices: Vec<BtDeviceRow> = (1..=5)
        .map(|i| BtDeviceRow {
            mac: format!("AA:BB:CC:DD:EE:0{}", i),
            name: format!("WriterDeck KB {}", i),
            paired: i % 2 == 1,
            connected: i == 1,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        })
        .collect();

    let mut menu_state = OverlayMenuState {
        active_tab: MenuTab::Basic,
        exit_confirm_armed: false,
        has_bluetooth: true,
        device_name: "Kobo",
        genko_cells_per_sheet: crate::writer::TYPESET_PROFILE_JA.genko_cells_per_sheet(),
        brightness: 40,
        warmth: 20,
        has_brightness: true,
        has_warmth: true,
        battery_pct: 85,
        is_charging: true,
        direction: WritingDirection::VerticalRl,
        orientation: ScreenOrientation::Landscape90,
        font_size_px: 44,
        font_weight: 0,
        font_family: WriterFontFamily::Mincho,
        ime: ImePrefs::default(),
        draft_focus_mode: false,
        ruby_features_enabled: true,
        auto_ruby_mode: false,
        drafts,
        current_draft_id: "draft_1.txt".into(),
        draft_page: 0,
        user_dict_word_count: 1,
        outline_open: false,
        split_enabled: false,
        split_diff_enabled: false,
        open_draft_in_secondary: false,
        bt_powered: true,
        bt_scanning: false,
        bt_status: crate::kernel::BtStatusKind::Custom("待機中".into()),
        bt_connecting_mac: None,
        bt_active_keyboard_name: Some("WriterDeck KB 1".into()),
        bt_devices,
        bt_page: 0,
    };
    for tab in MenuTab::ALL {
        menu_state.active_tab = tab;
        menu_state.exit_confirm_armed = tab == MenuTab::Bluetooth;
        render_overlay_menu(&mut canvas, &mut fonts, &menu_state);
        if tab == MenuTab::Draft {
            // Phase 4C workspace row in its active (inverted) states:
            // アウトライン / 分割終了 / 副画面で開く / 差分比較.
            menu_state.outline_open = true;
            menu_state.split_enabled = true;
            menu_state.split_diff_enabled = true;
            menu_state.open_draft_in_secondary = true;
            render_overlay_menu(&mut canvas, &mut fonts, &menu_state);
            menu_state.outline_open = false;
            menu_state.split_enabled = false;
            menu_state.split_diff_enabled = false;
            menu_state.open_draft_in_secondary = false;
        }
    }

    let recovery_tmp = RecoveryCandidate {
        draft_id: "draft_1.txt".into(),
        kind: RecoveryKind::TempFile,
        recovery_path: PathBuf::from("draft_1.txt.tmp"),
        recovery_summary: DraftSummary {
            id: "draft_1.txt".into(),
            file_name: "draft_1.txt".into(),
            title_preview: "第一章".into(),
            char_count: 420,
            genko_cells: 420,
            last_modified_secs: 2000,
        },
        main_summary: None,
    };
    render_recovery_dialog(&mut canvas, &mut fonts, &recovery_tmp, 2);

    let lex_entries = [LexiconEntryView {
        reading: "せいじゃく",
        brief_note: "物音のない静けさ",
        definition: "静まり返って音が絶えた状態。",
    }];
    let lex_cands = [
        LexiconCandidateView {
            surface: "寂寞",
            reading: "",
            badge: LexiconCandidateBadge::Synonym,
            note: "ひっそり寂しい",
        },
        LexiconCandidateView {
            surface: "無音",
            reading: "",
            badge: LexiconCandidateBadge::Homophone,
            note: "音がないこと",
        },
    ];
    let lex_group = LexiconSynonymGroupView {
        index: 0,
        total: 1,
        label: "静けさ",
        usage_notes: "1. 「静寂」は音のない静けさ。",
    };
    let lex_view = LexiconOverlayView {
        query_word: "静寂",
        query_reading: Some("せいじゃく"),
        read_only: true,
        active_tab: LexiconTab::Dictionary,
        dict_entry_count: lex_entries.len(),
        thesaurus_candidate_count: lex_cands.len(),
        entries: &lex_entries,
        dict_scroll_line: 0,
        active_group: Some(lex_group),
        candidates: &lex_cands,
        selected_index: 0,
        notes_scroll_line: 0,
    };
    let _ = render_lexicon_overlay(&mut canvas, &mut fonts, &lex_view);
    let lex_empty = LexiconOverlayView {
        query_word: "未登録語",
        query_reading: None,
        read_only: false,
        active_tab: LexiconTab::Dictionary,
        dict_entry_count: 0,
        thesaurus_candidate_count: 0,
        entries: &[],
        dict_scroll_line: 0,
        active_group: None,
        candidates: &[],
        selected_index: 0,
        notes_scroll_line: 0,
    };
    let _ = render_lexicon_overlay(&mut canvas, &mut fonts, &lex_empty);

    {
        use crate::kernel::{ImePhase, ImeRenderState};
        let idle = ImeRenderState::idle();
        let furi_new = FuriganaOverlayView {
            base_text: "漢字",
            reading_before_cursor: "",
            reading_after_cursor: "",
            ime_state: &idle,
            ime_mode_label: "あ",
            had_existing_ruby: false,
        };
        let _ = render_furigana_overlay(&mut canvas, &mut fonts, &furi_new);
        let pre_edit = ImeRenderState {
            phase: ImePhase::PreEdit,
            inline_text: "かん".into(),
            inline_cursor_byte: "かん".len(),
            clause_spans: vec![crate::kernel::InlineClauseSpan {
                start_byte: 0,
                end_byte: "かん".len(),
                is_focused: false,
            }],
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let furi_edit = FuriganaOverlayView {
            base_text: "薔薇",
            reading_before_cursor: "ば",
            reading_after_cursor: "ら",
            ime_state: &pre_edit,
            ime_mode_label: "A",
            had_existing_ruby: true,
        };
        let _ = render_furigana_overlay(&mut canvas, &mut fonts, &furi_edit);
    }

    for kind in [
        PairingPromptKind::ConfirmPasskey,
        PairingPromptKind::EnterOnKeyboard,
        PairingPromptKind::Authorizing,
    ] {
        let fixture = momoji_test_support::pairing_prompt("writerdeck_ui_839201");
        let prompt = PairingPrompt {
            id: 1,
            kind,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
            confirmed_by_user: false,
        };
        render_pairing_dialog(&mut canvas, &mut fonts, &prompt, "Kobo");
    }

    // Phase 4B outline panels: focused/unfocused title bars,
    // selected inversion, an untitled heading, the empty state,
    // and a paginated long-title list in both screen shapes.
    {
        use crate::writer::{OutlineEntry, TreeParaIdx};
        let make_entry = |para_idx: usize, level: u8, title: &str, chars: usize| OutlineEntry {
            para_idx: TreeParaIdx(para_idx),
            start_byte: para_idx * 16,
            level,
            title: title.to_string(),
            section_end_para: TreeParaIdx(para_idx + 1),
            section_chars: chars,
            section_genko_cells: chars,
        };
        let outline_entries = vec![
            make_entry(0, 1, "第一章", 1234),
            make_entry(4, 2, "（無題）", 56),
            make_entry(9, 6, "深いところの見出しです", 7),
        ];
        for &(w, h) in &[(1448usize, 1072usize), (1072, 1448)] {
            for focused in [true, false] {
                let geometry = compute_outline_geometry(w, h, outline_entries.len(), 0);
                render_outline_panel(
                    &mut canvas,
                    &mut fonts,
                    &geometry,
                    &outline_entries,
                    1,
                    focused,
                );
                let empty_geometry = compute_outline_geometry(w, h, 0, 0);
                render_outline_panel(&mut canvas, &mut fonts, &empty_geometry, &[], 0, focused);
            }
        }
        let many: Vec<OutlineEntry> = (0..30)
            .map(|i| make_entry(i * 2, 1, &format!("第{}章の見出し", i + 1), i * 37))
            .collect();
        for &(w, h) in &[(1448usize, 1072usize), (1072, 1448)] {
            let geometry = compute_outline_geometry(w, h, many.len(), 0);
            render_outline_panel(&mut canvas, &mut fonts, &geometry, &many, 3, true);
        }
    }

    // Phase 4C split-diff screens: both panes, both writing
    // directions, diff side bars + inline marks, the [差分] title
    // tags and the 差分なし status notice.
    {
        use crate::kernel::RectF;
        use crate::kernel::{ImePhase, ImeRenderState};
        use crate::writer::{DiffKind, WriterDocumentBuffer};

        let left_text = "共通行\n旧行\n変更前の文です\n末尾行";
        let right_text = "共通行\n変更後の文です\n新行\n末尾行";
        let left_marks = PreparedDiffMarks::new(
            crate::writer::LayoutParaIdx(0),
            vec![
                None,
                Some(ParaDiffMark {
                    kind: DiffKind::Deleted,
                    inline_ranges: Vec::new(),
                }),
                Some(ParaDiffMark {
                    kind: DiffKind::Modified,
                    inline_ranges: std::iter::once("変更".len().."変更前".len()).collect(),
                }),
                None,
            ],
        );
        let right_marks = PreparedDiffMarks::new(
            crate::writer::LayoutParaIdx(0),
            vec![
                None,
                Some(ParaDiffMark {
                    kind: DiffKind::Modified,
                    inline_ranges: std::iter::once("変更".len().."変更後".len()).collect(),
                }),
                Some(ParaDiffMark {
                    kind: DiffKind::Inserted,
                    inline_ranges: Vec::new(),
                }),
                None,
            ],
        );
        let idle = ImeRenderState {
            phase: ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
            for (text, diff_marks) in [(left_text, &left_marks), (right_text, &right_marks)] {
                let mut buf = WriterDocumentBuffer::new(text);
                buf.move_cursor(0, false);
                let metrics = buf.text_metrics();
                let model = WriterRenderModel {
                    file_name: "draft_1.txt",
                    doc_dirty: false,
                    committed_char_count: metrics.visible_grapheme_count,
                    committed_genko_cells: metrics.genko_cells,
                    ime_mode_badge: "あ",
                    draft_focus_mode: false,
                    auto_ruby_mode: false,
                    battery_pct: 90,
                    is_charging: false,
                    bt_keyboard_connected: false,
                    status_notice: Some("差分なし"),
                    show_candidate_bar: false,
                    candidates: &[],
                    selected_candidate_index: 0,
                };
                let mut pane_viewport = WriterViewport::default();
                let mut pane_cache = PaneLayoutCache::new();
                let body_rect = RectF::new(
                    0.0,
                    0.0,
                    canvas.width as f32,
                    canvas.height as f32 - STATUS_BAR_HEIGHT,
                );
                let window = prepare_visible_window(
                    &mut pane_viewport,
                    &mut pane_cache,
                    &mut fonts,
                    &WindowPrepInput {
                        body_rect,
                        insets: BodyInsets::DEFAULT,
                        typography: WriterTypography {
                            direction,
                            family: WriterFontFamily::Gothic,
                            font_size_px: 44.0,
                            weight_level: 0,
                            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                            profile: crate::writer::TYPESET_PROFILE_JA,
                        },
                        buf: &buf,
                        inline: None,
                        phantom_gap: None,
                    },
                );
                let _ = &idle;
                render_writer_screen(
                    &mut canvas,
                    &mut fonts,
                    &PreparedScreenFrame {
                        pane: PreparedPaneFrame {
                            window: &window,
                            buf: &buf,
                            cache: &pane_cache,
                            diff: Some(diff_marks),
                        },
                        viewport: &pane_viewport,
                        model: &model,
                    },
                );
            }
        }
        // Split title bars carrying [読専] + [差分].
        let title_rect = RectF::new(0.0, 0.0, 700.0, 200.0);
        render_split_title_bar(
            &mut canvas,
            &mut fonts,
            title_rect,
            true,
            "draft_1.txt.bak [読専] [差分] 1/2",
        );
        render_split_title_bar(
            &mut canvas,
            &mut fonts,
            title_rect,
            false,
            "draft_1.txt [差分] 1/2",
        );
    }

    for glyph in fonts.cached_glyphs() {
        assert_ne!(
            charmap.map(glyph.ch),
            0,
            "missing glyph for {:?} (U+{:04X}) in NotoSansJP-VF.ttf",
            glyph.ch,
            glyph.ch as u32
        );
    }
}

#[test]
fn lexicon_overlay_renders_portrait_landscape_states_with_valid_hit_rects() {
    let entries = [LexiconEntryView {
        reading: "ばら",
        brief_note: "バラ科の低木",
        definition: "トゲを持つ美しい花を咲かせる植物。\n".repeat(12).leak(),
    }];
    let candidates = [
        LexiconCandidateView {
            surface: "ローズ",
            reading: "",
            badge: LexiconCandidateBadge::Synonym,
            note: "外来語表記",
        },
        LexiconCandidateView {
            surface: "バラ",
            reading: "",
            badge: LexiconCandidateBadge::Homophone,
            note: "片仮名表記",
        },
    ];
    let group = LexiconSynonymGroupView {
        index: 0,
        total: 2,
        label: "薔薇の類語",
        usage_notes: "1. 「薔薇」は一般的な表記。\n2. 「ローズ」は外来語表記。",
    };

    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072), (600, 800), (800, 600)] {
        let mut fonts = SwashFontEngine::empty();
        for (read_only, use_data, tab) in [
            (false, true, LexiconTab::Dictionary),
            (true, true, LexiconTab::Thesaurus),
            (false, true, LexiconTab::Thesaurus),
            (false, false, LexiconTab::Dictionary),
        ] {
            let mut canvas = GrayCanvas::new(w, h);
            let view = LexiconOverlayView {
                query_word: "薔薇",
                query_reading: if use_data { Some("ばら") } else { None },
                read_only,
                active_tab: tab,
                dict_entry_count: if use_data { entries.len() } else { 0 },
                thesaurus_candidate_count: if use_data { candidates.len() } else { 0 },
                entries: if use_data { &entries } else { &[] },
                dict_scroll_line: 0,
                active_group: if use_data { Some(group) } else { None },
                candidates: if use_data { &candidates } else { &[] },
                selected_index: 0,
                notes_scroll_line: 0,
            };
            let layout = render_lexicon_overlay(&mut canvas, &mut fonts, &view);

            // Card, close button, and tab buttons sit strictly inside screen bounds.
            assert!(layout.card.left >= 0.0 && layout.card.top >= 0.0);
            assert!(layout.card.right <= w as f32 && layout.card.bottom <= h as f32);
            assert!(layout
                .card
                .contains(layout.close_btn.center_x(), layout.close_btn.center_y()));
            assert_eq!(
                layout.hit_test(
                    layout.dict_tab_btn.center_x(),
                    layout.dict_tab_btn.center_y()
                ),
                LexiconTouchAction::SelectTab(LexiconTab::Dictionary)
            );
            assert_eq!(
                layout.hit_test(
                    layout.thesaurus_tab_btn.center_x(),
                    layout.thesaurus_tab_btn.center_y()
                ),
                LexiconTouchAction::SelectTab(LexiconTab::Thesaurus)
            );

            // Non-empty dark pixels rendered inside the card frame.
            let mut dark_pixels = 0usize;
            for y in layout.card.top as usize..(layout.card.bottom as usize).min(h) {
                for x in layout.card.left as usize..(layout.card.right as usize).min(w) {
                    if canvas.pixels[y * w + x] < 0x80 {
                        dark_pixels += 1;
                    }
                }
            }
            assert!(
                dark_pixels > 100,
                "expected rendered dark pixels in {w}x{h}"
            );

            assert_eq!(
                layout.hit_test(layout.close_btn.center_x(), layout.close_btn.center_y()),
                LexiconTouchAction::Close
            );
            assert_eq!(layout.hit_test(1.0, 1.0), LexiconTouchAction::OutsideCard);

            if use_data && tab == LexiconTab::Thesaurus {
                assert_eq!(layout.candidate_rows.len(), 2);
                for (i, row) in layout.candidate_rows.iter().enumerate() {
                    assert!(layout
                        .card
                        .contains(row.rect.center_x(), row.rect.center_y()));
                    assert_eq!(
                        layout.hit_test(row.rect.center_x(), row.rect.center_y()),
                        LexiconTouchAction::SelectCandidate(i)
                    );
                }
                let prev = layout.prev_group_btn.expect("multi-group prev button");
                let next = layout.next_group_btn.expect("multi-group next button");
                assert_eq!(
                    layout.hit_test(prev.center_x(), prev.center_y()),
                    LexiconTouchAction::PrevGroup
                );
                assert_eq!(
                    layout.hit_test(next.center_x(), next.center_y()),
                    LexiconTouchAction::NextGroup
                );
            } else {
                assert!(layout.candidate_rows.is_empty());
            }
        }
    }
}

#[test]
fn furigana_overlay_renders_portrait_landscape_states_with_valid_hit_rects() {
    use crate::kernel::{ImePhase, ImeRenderState};
    use crate::ui::writer_view::compute_candidate_bar_layout;

    let idle = ImeRenderState::idle();
    let pre_edit = ImeRenderState {
        phase: ImePhase::PreEdit,
        inline_text: "かん".into(),
        inline_cursor_byte: "かん".len(),
        clause_spans: vec![crate::kernel::InlineClauseSpan {
            start_byte: 0,
            end_byte: "かん".len(),
            is_focused: false,
        }],
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    };
    let sample_cands = vec![ImeCandidate {
        surface: "漢字".into(),
        reading: "かんじ".into(),
        note: Some("中国由来の表意文字".into()),
        is_learned: false,
    }];

    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072), (600, 800), (800, 600)] {
        let mut fonts = SwashFontEngine::empty();
        let cand_layout =
            compute_candidate_bar_layout(w, h, &sample_cands, 0, 44.0, &mut fonts).unwrap();

        for (had_existing_ruby, ime_state) in [(false, &idle), (true, &pre_edit), (true, &idle)] {
            let mut canvas = GrayCanvas::new(w, h);
            let view = FuriganaOverlayView {
                base_text: "漢字",
                reading_before_cursor: if had_existing_ruby { "か" } else { "" },
                reading_after_cursor: if had_existing_ruby { "じ" } else { "" },
                ime_state,
                ime_mode_label: "あ",
                had_existing_ruby,
            };
            let layout = render_furigana_overlay(&mut canvas, &mut fonts, &view);

            // Card and all buttons sit strictly inside screen bounds and card.
            assert!(layout.card.left >= 0.0 && layout.card.top >= 0.0);
            assert!(layout.card.right <= w as f32 && layout.card.bottom <= h as f32);
            assert!(layout
                .card
                .contains(layout.confirm_btn.center_x(), layout.confirm_btn.center_y()));
            assert!(layout
                .card
                .contains(layout.cancel_btn.center_x(), layout.cancel_btn.center_y()));
            assert_eq!(
                layout.hit_test(layout.confirm_btn.center_x(), layout.confirm_btn.center_y()),
                FuriganaTouchAction::Confirm
            );
            assert_eq!(
                layout.hit_test(layout.cancel_btn.center_x(), layout.cancel_btn.center_y()),
                FuriganaTouchAction::Cancel
            );
            assert_eq!(layout.hit_test(1.0, 1.0), FuriganaTouchAction::OutsideCard);

            if had_existing_ruby {
                let rem = layout.remove_btn.expect("remove_btn expected");
                assert!(layout.card.contains(rem.center_x(), rem.center_y()));
                assert!(layout.confirm_btn.right <= rem.left);
                assert!(rem.right <= layout.cancel_btn.left);
                assert_eq!(
                    layout.hit_test(rem.center_x(), rem.center_y()),
                    FuriganaTouchAction::Remove
                );
            } else {
                assert!(layout.remove_btn.is_none());
                assert!(layout.confirm_btn.right <= layout.cancel_btn.left);
            }

            // Card sits strictly above CandidateBar and its homophone note strip.
            assert!(layout.card.bottom < cand_layout.slots[0].rect.top);
            if let Some(note_rect) = cand_layout.note_rect {
                assert!(layout.card.bottom < note_rect.top);
            }

            // Non-empty dark pixels rendered inside the card frame.
            let mut dark_pixels = 0usize;
            for y in layout.card.top as usize..(layout.card.bottom as usize).min(h) {
                for x in layout.card.left as usize..(layout.card.right as usize).min(w) {
                    if canvas.pixels[y * w + x] < 0x80 {
                        dark_pixels += 1;
                    }
                }
            }
            assert!(
                dark_pixels > 100,
                "expected rendered dark pixels in {w}x{h}"
            );
        }
    }
}

#[test]
fn auto_ruby_menu_row_hit_test_and_status_bar_badge_render() {
    let mut state = OverlayMenuState {
        active_tab: MenuTab::Input,
        auto_ruby_mode: false,
        ..OverlayMenuState::default()
    };
    let (w, h) = (1448usize, 1072usize);
    let layout = overlay_menu::compute_menu_layout(w, h);
    let row5_y = layout.body_top + 5.0 * 102.0 + 32.0 + 27.0;
    assert!(
        row5_y + 27.0 <= layout.body_bottom,
        "row 6 bottom {} must fit inside menu body bottom {}",
        row5_y + 27.0,
        layout.body_bottom
    );
    let left_x = layout.card.left + 80.0;
    let right_x = layout.card.right - 80.0;
    assert_eq!(
        hit_test_overlay_menu(w, h, &state, left_x, row5_y),
        MenuTouchAction::SetAutoRubyMode(false)
    );
    assert_eq!(
        hit_test_overlay_menu(w, h, &state, right_x, row5_y),
        MenuTouchAction::SetAutoRubyMode(true)
    );

    let mut canvas = GrayCanvas::new(w, h);
    let mut fonts = SwashFontEngine::empty();
    state.auto_ruby_mode = true;
    render_overlay_menu(&mut canvas, &mut fonts, &state);

    let model = WriterRenderModel {
        file_name: "draft_1.txt",
        doc_dirty: false,
        committed_char_count: 10,
        committed_genko_cells: 10,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: true,
        battery_pct: 90,
        is_charging: false,
        bt_keyboard_connected: true,
        status_notice: None,
        show_candidate_bar: false,
        candidates: &[],
        selected_candidate_index: 0,
    };
    let viewport = WriterViewport::default();
    writer_view::render_status_bar(
        &mut canvas,
        &mut fonts,
        &viewport,
        WritingDirection::VerticalRl,
        crate::writer::TYPESET_PROFILE_JA.genko_cells_per_sheet(),
        &model,
    );
}

#[test]
fn overlay_menu_hides_bluetooth_tab_when_disabled() {
    let state = OverlayMenuState {
        has_bluetooth: false,
        device_name: "WriterBox",
        active_tab: MenuTab::Bluetooth,
        ..OverlayMenuState::default()
    };
    let layout = overlay_menu::compute_menu_layout_for(1448, 1072, false);
    let tabs: Vec<MenuTab> = layout.tab_btns.iter().map(|(tab, _)| *tab).collect();
    assert_eq!(
        tabs,
        vec![
            MenuTab::Basic,
            MenuTab::Text,
            MenuTab::Input,
            MenuTab::Draft
        ]
    );
    for &(tab, rect) in &layout.tab_btns {
        assert_eq!(
            hit_test_overlay_menu(1448, 1072, &state, rect.center_x(), rect.center_y()),
            MenuTouchAction::SelectTab(tab)
        );
        assert_ne!(tab, MenuTab::Bluetooth);
    }

    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    render_overlay_menu(&mut canvas, &mut fonts, &state);
}

#[test]
fn input_tab_hides_auto_ruby_row_when_ruby_features_disabled() {
    let state = OverlayMenuState {
        active_tab: MenuTab::Input,
        ruby_features_enabled: false,
        ..OverlayMenuState::default()
    };
    let (w, h) = (1448usize, 1072usize);
    let layout = overlay_menu::compute_menu_layout(w, h);
    let left_x = layout.card.left + 80.0;
    let right_x = layout.card.right - 80.0;
    let row0_y = layout.body_top + 32.0 + 27.0;
    let row5_y = layout.body_top + 5.0 * 102.0 + 32.0 + 27.0;

    assert_eq!(
        hit_test_overlay_menu(w, h, &state, left_x, row0_y),
        MenuTouchAction::SetNativeImeMode(true)
    );
    assert_eq!(
        hit_test_overlay_menu(w, h, &state, right_x, row0_y),
        MenuTouchAction::SetNativeImeMode(false)
    );
    assert_eq!(
        hit_test_overlay_menu(w, h, &state, left_x, row5_y),
        MenuTouchAction::None
    );
    assert_eq!(
        hit_test_overlay_menu(w, h, &state, right_x, row5_y),
        MenuTouchAction::None
    );

    let mut canvas = GrayCanvas::new(w, h);
    let mut fonts = SwashFontEngine::empty();
    render_overlay_menu(&mut canvas, &mut fonts, &state);
}

#[test]
fn zhuyin_overlay_render_pagination_and_hit_test() {
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    let cands: Vec<ZhuyinCandidateView<'_>> = (0..12)
        .map(|i| ZhuyinCandidateView {
            surface: if i == 0 { "脆弱" } else { "揺れる" },
            reading: if i == 0 {
                "ぜいじゃく"
            } else {
                "ゆれる"
            },
            brief_note: "もろくて弱いさま",
            has_okurigana: i != 0,
            in_lexicon: i == 0,
            tone_exact: i < 10,
        })
        .collect();
    let view = ZhuyinOverlayView {
        zhuyin_display: "ㄘㄨㄟˋ ㄖㄨㄛˋ",
        invalid_active: false,
        index_available: true,
        read_only: false,
        candidates: &cands,
        selected_index: 0,
    };
    let layout = render_zhuyin_overlay(&mut canvas, &mut fonts, &view);
    assert!(layout.visible_rows >= 4);
    assert!(layout.clear_btn.is_some());
    assert!(layout.lexicon_btn.is_some());
    assert!(layout.prev_page_btn.is_some());
    assert!(layout.next_page_btn.is_some());
    assert_eq!(
        layout.hit_test(layout.close_btn.center_x(), layout.close_btn.center_y()),
        ZhuyinTouchAction::Close
    );
    let clear = layout.clear_btn.unwrap();
    assert_eq!(
        layout.hit_test(clear.center_x(), clear.center_y()),
        ZhuyinTouchAction::ClearInput
    );
    let lex = layout.lexicon_btn.unwrap();
    assert_eq!(
        layout.hit_test(lex.center_x(), lex.center_y()),
        ZhuyinTouchAction::OpenLexicon
    );
    let next = layout.next_page_btn.unwrap();
    assert_eq!(
        layout.hit_test(next.center_x(), next.center_y()),
        ZhuyinTouchAction::NextPage
    );
    let row0 = layout.candidate_rows[0].rect;
    assert_eq!(
        layout.hit_test(row0.center_x(), row0.center_y()),
        ZhuyinTouchAction::SelectCandidate(0)
    );
    assert_eq!(layout.hit_test(2.0, 2.0), ZhuyinTouchAction::OutsideCard);
}
