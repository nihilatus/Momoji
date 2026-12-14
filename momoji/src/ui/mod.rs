pub mod overlay_menu;
pub mod pairing_dialog;
pub mod writer_view;

pub use overlay_menu::{
    hit_test_overlay_menu, render_overlay_menu, BtDeviceRow, MenuTab, MenuTouchAction,
    OverlayMenuState,
};
pub use pairing_dialog::{hit_test_pairing_dialog, render_pairing_dialog, PairingDialogAction};
pub use writer_view::{
    bt_badge_rect, hit_test_recovery_dialog, menu_trigger_rect, render_recovery_dialog,
    render_sleep_screen_native, render_writer_screen, CandidateBarLayout, CandidateTapAction,
    RecoveryDialogAction, WriterRenderModel, WriterViewport, STATUS_BAR_HEIGHT,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ScreenOrientation, WriterFontFamily};
    use crate::ime::{
        KkcCandidate, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
        WritingDirection,
    };
    use crate::render::{GrayCanvas, SwashFontEngine};
    use crate::ui::overlay_menu::compute_menu_layout;
    use crate::writer::{DraftSummary, RecoveryCandidate, RecoveryKind};
    use std::path::PathBuf;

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
            japanese_mode: true,
            keyboard_layout: PhysicalKeyboardLayout::Us,
            space_width_mode: SpaceWidthMode::GenkoFullWidth,
            vertical_arrow_mode: VerticalImeArrowMode::StandardIme,
            draft_focus_mode: false,
            drafts: Vec::new(),
            current_draft_id: String::new(),
            draft_page: 0,
            user_dict_word_count: 0,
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
            content: "吾輩は猫である。",
            cursor_byte: "吾輩は猫である。".len(),
            clause_spans: &[],
            selection_start_byte: None,
            selection_end_byte: None,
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
            phantom_gap: None,
            show_candidate_bar: true,
            candidates: &cands,
            selected_candidate_index: 0,
        };
        let bar = render_writer_screen(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            WritingDirection::VerticalRl,
            WriterFontFamily::Mincho,
            44.0,
            0,
            &model,
        )
        .expect("candidate bar layout should be produced");
        assert_eq!(bar.slots.len(), 2);
        assert!(bar.note_rect.is_some());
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
}
