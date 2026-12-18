pub mod outline_view;
pub mod overlay_menu;
pub mod pairing_dialog;
pub mod recovery_dialog;
pub mod sleep_screen;
pub mod split_view;
pub mod writer_view;

pub use outline_view::{
    compute_outline_geometry, hit_test_outline, render_outline_panel, OutlineGeometry,
    OutlineTouchAction, OUTLINE_DIVIDER_THICKNESS, OUTLINE_PAGINATION_HEIGHT, OUTLINE_ROW_HEIGHT,
    OUTLINE_TITLE_HEIGHT,
};
pub use overlay_menu::{
    compute_menu_layout, hit_test_overlay_menu, render_overlay_menu, MenuLayout, MenuTab,
    MenuTouchAction, OverlayMenuState,
};
pub use pairing_dialog::{
    compute_pairing_dialog_layout, hit_test_pairing_dialog, render_pairing_dialog,
    PairingDialogAction, PairingDialogLayout,
};
pub use recovery_dialog::{
    compute_recovery_dialog_layout, hit_test_recovery_dialog, render_recovery_dialog,
    RecoveryDialogAction, RecoveryDialogLayout,
};
pub use sleep_screen::render_sleep_screen_native;
pub use split_view::{
    compute_split_geometry, render_split_title_bar, SplitGeometry, SPLIT_DIVIDER_THICKNESS,
    SPLIT_TITLE_HEIGHT,
};
pub use writer_view::{
    bt_badge_rect, menu_trigger_rect, render_writer_body_cached, render_writer_screen_cached,
    CandidateBarLayout, CandidateTapAction, DiffRenderContext, WriterBodyInput, WriterFrameInput,
    WriterRenderModel, WriterTypography, WriterViewport, STATUS_BAR_HEIGHT,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::BtDeviceRow;
    use crate::config::{ScreenOrientation, WriterFontFamily};
    use crate::ime::{ImePrefs, KkcCandidate, WritingDirection};
    use crate::render::{GrayCanvas, SwashFontEngine};
    use crate::ui::overlay_menu::compute_menu_layout;
    use crate::writer::{DraftSummary, RecoveryCandidate, RecoveryKind};
    use std::path::PathBuf;

    #[test]
    fn overlay_menu_state_default_aligns_with_app_config_defaults() {
        use crate::config::AppConfig;

        let state = OverlayMenuState::default();
        let config = AppConfig::default();
        assert_eq!(state.active_tab, MenuTab::Basic);
        assert_eq!(state.direction, config.direction);
        assert_eq!(state.orientation, config.orientation);
        assert_eq!(state.font_family, config.font_family);
        assert_eq!(state.font_size_px, config.font_size_px);
        assert_eq!(state.font_weight, config.font_weight);
        assert_eq!(state.ime, config.ime);
        assert_eq!(state.draft_focus_mode, config.draft_focus_mode);
        assert_eq!(state.brightness, 0);
        assert_eq!(state.warmth, 0);
        assert!(!state.has_brightness && !state.has_warmth);
        assert!(state.drafts.is_empty() && state.current_draft_id.is_empty());
        assert!(state.bt_devices.is_empty() && state.bt_status_text.is_empty());
    }

    #[test]
    fn five_tab_menu_hit_tests_bluetooth_tab_and_buttons() {
        let mut state = OverlayMenuState {
            active_tab: MenuTab::Basic,
            exit_confirm_armed: false,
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
            bt_status_text: "待機中".into(),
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
            KkcCandidate {
                surface: "測る".into(),
                yomi: "はかる".into(),
                note: Some("長さ・高さ・深さ・面積".into()),
                is_learned: false,
            },
            KkcCandidate {
                surface: "計る".into(),
                yomi: "はかる".into(),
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
            battery_pct: 90,
            is_charging: false,
            bt_keyboard_connected: true,
            status_notice: None,
            show_candidate_bar: true,
            candidates: &cands,
            selected_candidate_index: 0,
        };
        let mut buf = crate::writer::WriterDocumentBuffer::new("吾輩は猫である。");
        buf.move_cursor("吾輩は猫である。".len(), false);
        let idle = crate::ime::ImeRenderState {
            phase: crate::ime::ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let mut cache = crate::writer::PaneLayoutCache::new();
        let bar = render_writer_screen_cached(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            &mut cache,
            &WriterFrameInput {
                typography: WriterTypography {
                    direction: WritingDirection::VerticalRl,
                    family: WriterFontFamily::Mincho,
                    font_size_px: 44.0,
                    weight_level: 0,
                },
                model: &model,
                buf: &buf,
                ime: &idle,
                phantom_gap: None,
                diff: None,
            },
        )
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
    }

    #[test]
    fn ui_symbols_and_rendered_screens_are_covered_by_gothic_font() {
        use crate::bluetooth::{PairingPrompt, PairingPromptKind};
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
        let font_ref =
            swash::FontRef::from_index(&gothic_bytes, 0).expect("valid NotoSansJP-VF.ttf");
        let charmap = font_ref.charmap();

        for ch in [
            '▶', '◀', '−', '＋', '°', '・', '、', '。', '「', '」', '！', '（', '）', '／', '：',
            '？', '\u{3000}', // Phase 4A review: read-only notice/tag glyphs
            '読', '専', '取', '編', '集', '同', '稿', '割',
            // Phase 4B outline panel: 見出しなし（行頭に # を入力）,
            // （無題）, ◀ 前へ / 次へ ▶, ×, … and the "{}字" counter.
            '見', '出', '行', '頭', '入', '力', '無', '題', '前', '次', '字', '×', '…',
            // Phase 4C: アウトライン / 分割表示・分割終了 / 副画面で開く /
            // 差分比較・[差分]・差分なし / バックアップ(.bak)がありません.
            'ア', 'ウ', 'ト', 'ラ', 'イ', 'ン', '表', '示', '終', '了', '副', '画', '面', 'で',
            '開', 'く', '差', '分', '比', '較', 'バ', 'ッ', 'ク', 'プ', 'が', 'な', 'い', 'ま',
            'せ', 'ん', 'し', 'あ', 'り',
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
            KkcCandidate {
                surface: "測る".into(),
                yomi: "はかる".into(),
                note: Some("長さ・高さ・深さ・面積".into()),
                is_learned: false,
            },
            KkcCandidate {
                surface: "計る".into(),
                yomi: "はかる".into(),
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
            battery_pct: 90,
            is_charging: true,
            bt_keyboard_connected: true,
            status_notice: None,
            show_candidate_bar: true,
            candidates: &cands,
            selected_candidate_index: 0,
        };
        let mut symbol_buf = crate::writer::WriterDocumentBuffer::new("吾輩は猫である。");
        symbol_buf.move_cursor("吾輩は猫である。".len(), false);
        let idle_symbol = crate::ime::ImeRenderState {
            phase: crate::ime::ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let mut symbol_cache = crate::writer::PaneLayoutCache::new();
        render_writer_screen_cached(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            &mut symbol_cache,
            &WriterFrameInput {
                typography: WriterTypography {
                    direction: WritingDirection::Horizontal,
                    family: WriterFontFamily::Gothic,
                    font_size_px: 44.0,
                    weight_level: 0,
                },
                model: &model_cand,
                buf: &symbol_buf,
                ime: &idle_symbol,
                phantom_gap: None,
                diff: None,
            },
        );

        let model_status = WriterRenderModel {
            show_candidate_bar: false,
            is_charging: false,
            bt_keyboard_connected: false,
            status_notice: Some("保存しました: draft_1.txt"),
            ..model_cand
        };
        render_writer_screen_cached(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            &mut symbol_cache,
            &WriterFrameInput {
                typography: WriterTypography {
                    direction: WritingDirection::Horizontal,
                    family: WriterFontFamily::Gothic,
                    font_size_px: 44.0,
                    weight_level: 0,
                },
                model: &model_status,
                buf: &symbol_buf,
                ime: &idle_symbol,
                phantom_gap: None,
                diff: None,
            },
        );

        let model_bat = WriterRenderModel {
            status_notice: None,
            is_charging: true,
            ..model_cand
        };
        render_writer_screen_cached(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            &mut symbol_cache,
            &WriterFrameInput {
                typography: WriterTypography {
                    direction: WritingDirection::VerticalRl,
                    family: WriterFontFamily::Gothic,
                    font_size_px: 44.0,
                    weight_level: 0,
                },
                model: &model_bat,
                buf: &symbol_buf,
                ime: &idle_symbol,
                phantom_gap: None,
                diff: None,
            },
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
            bt_status_text: "待機中".into(),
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
                summary: fixture.summary,
                confirmed_by_user: false,
            };
            render_pairing_dialog(&mut canvas, &mut fonts, &prompt);
        }

        // Phase 4B outline panels: focused/unfocused title bars,
        // selected inversion, an untitled heading, the empty state,
        // and a paginated long-title list in both screen shapes.
        {
            use crate::writer::OutlineEntry;
            let make_entry = |para_idx: usize, level: u8, title: &str, chars: usize| OutlineEntry {
                para_idx,
                start_byte: para_idx * 16,
                level,
                title: title.to_string(),
                section_end_para: para_idx + 1,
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
            use crate::ime::{ImePhase, ImeRenderState};
            use crate::render::RectF;
            use crate::writer::{diff_paragraph_trees, ParagraphTree, WriterDocumentBuffer};

            let left_text = "共通行\n旧行\n変更前の文です\n末尾行";
            let right_text = "共通行\n変更後の文です\n新行\n末尾行";
            let left_tree = ParagraphTree::from_str(left_text);
            let right_tree = ParagraphTree::from_str(right_text);
            let hunks = diff_paragraph_trees(&left_tree, &right_tree);
            let idle = ImeRenderState {
                phase: ImePhase::Idle,
                inline_text: String::new(),
                inline_cursor_byte: 0,
                clause_spans: Vec::new(),
                active_candidates: Vec::new(),
                selected_candidate_index: 0,
            };
            for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
                for (text, from_left, other_tree) in [
                    (left_text, true, &right_tree),
                    (right_text, false, &left_tree),
                ] {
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
                        battery_pct: 90,
                        is_charging: false,
                        bt_keyboard_connected: false,
                        status_notice: Some("差分なし"),
                        show_candidate_bar: false,
                        candidates: &[],
                        selected_candidate_index: 0,
                    };
                    let mut pane_viewport = WriterViewport::default();
                    let mut pane_cache = crate::writer::PaneLayoutCache::new();
                    render_writer_screen_cached(
                        &mut canvas,
                        &mut fonts,
                        &mut pane_viewport,
                        &mut pane_cache,
                        &WriterFrameInput {
                            typography: WriterTypography {
                                direction,
                                family: WriterFontFamily::Gothic,
                                font_size_px: 44.0,
                                weight_level: 0,
                            },
                            model: &model,
                            buf: &buf,
                            ime: &idle,
                            phantom_gap: None,
                            diff: Some(DiffRenderContext {
                                hunks: &hunks,
                                from_left,
                                other_tree,
                                inline_cache: None,
                            }),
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
}
