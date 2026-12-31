use super::super::compute_menu_layout;
use super::*;
use crate::kernel::{BtStatusKind, ImePrefs, ScreenOrientation, WritingDirection};
use crate::writer::DraftSummary;

fn test_state(drafts: Vec<DraftSummary>, open_in_secondary: bool) -> OverlayMenuState {
    OverlayMenuState {
        active_tab: super::super::MenuTab::Draft,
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
        orientation: ScreenOrientation::Portrait0,
        font_size_px: 44,
        font_weight: 0,
        font_family: WriterFontFamily::Mincho,
        ime: ImePrefs::default(),
        draft_focus_mode: false,
        ruby_features_enabled: true,
        auto_ruby_mode: false,
        drafts,
        current_draft_id: "draft_1.txt".to_string(),
        draft_page: 0,
        user_dict_word_count: 3,
        outline_open: false,
        split_enabled: false,
        split_diff_enabled: false,
        open_draft_in_secondary: open_in_secondary,
        bt_powered: false,
        bt_scanning: false,
        bt_status: BtStatusKind::Idle,
        bt_connecting_mac: None,
        bt_active_keyboard_name: None,
        bt_devices: Vec::new(),
        bt_page: 0,
    }
}

fn test_drafts(count: usize) -> Vec<DraftSummary> {
    (1..=count)
        .map(|i| DraftSummary {
            id: format!("draft_{i}.txt"),
            file_name: format!("draft_{i}.txt"),
            title_preview: format!("第{i}章"),
            char_count: i * 100,
            genko_cells: i * 100,
            last_modified_secs: 2000,
        })
        .collect()
}

#[test]
fn workspace_row_renders_and_hit_tests_in_both_screen_shapes() {
    let state = test_state(test_drafts(9), false);
    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
        let layout = compute_menu_layout(w, h);
        let tab = compute_layout(&layout, &state);
        let (_, _, top) = layout.body_bounds();

        // The 52px workspace row sits under the top action row and
        // above the first draft slot; the fourth slot's bottom edge
        // stays clear of the pagination row.
        assert_eq!(tab.outline_btn.bottom - tab.outline_btn.top, 52.0);
        assert!(tab.outline_btn.top >= top + 62.0);
        assert_eq!(tab.rows.len(), DRAFTS_PER_PAGE);
        let fourth_bottom = tab.rows[DRAFTS_PER_PAGE - 1].rect.bottom;
        let (prev_b, next_b) = tab.pagination.expect("9 drafts should paginate");
        assert!(
            fourth_bottom < prev_b.top,
            "4th draft bottom {fourth_bottom} overlaps pagination {} at {w}x{h}",
            prev_b.top
        );
        assert!(
            fourth_bottom <= layout.body_bottom,
            "draft list escapes body"
        );

        for (rect, expected) in [
            (tab.outline_btn, MenuTouchAction::ToggleOutline),
            (tab.split_btn, MenuTouchAction::ToggleSplitScreen),
            (
                tab.secondary_btn,
                MenuTouchAction::ToggleOpenDraftInSecondary,
            ),
            (tab.diff_btn, MenuTouchAction::ToggleSplitDiff),
        ] {
            assert_eq!(
                tab.hit_test(&state, rect.center_x(), rect.center_y()),
                expected
            );
        }

        // Draft rows select normally while the secondary flag is off...
        let slot0 = tab.rows[0].rect;
        assert_eq!(
            tab.hit_test(&state, slot0.center_x(), slot0.center_y()),
            MenuTouchAction::SelectDraft("draft_1.txt".to_string())
        );
        // ...and open in the Secondary pane while it is on.
        let secondary_state = test_state(test_drafts(9), true);
        let secondary_tab = compute_layout(&layout, &secondary_state);
        assert_eq!(
            secondary_tab.hit_test(&secondary_state, slot0.center_x(), slot0.center_y()),
            MenuTouchAction::OpenDraftInSecondary("draft_1.txt".to_string())
        );

        // Four per page: 9 drafts make 3 pages.
        assert_eq!(tab.total_pages, 3);
        assert_eq!(
            tab.hit_test(&state, next_b.center_x(), next_b.center_y()),
            MenuTouchAction::SetDraftPage(1)
        );
        assert_eq!(
            tab.hit_test(&state, prev_b.center_x(), prev_b.center_y()),
            MenuTouchAction::SetDraftPage(0)
        );

        // Rendering both flag states and the split-on label paints
        // without panic (glyph coverage proper is asserted in
        // ui::tests::ui_symbols_and_rendered_screens_are_covered_by_gothic_font).
        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        let mut split_state = test_state(test_drafts(9), true);
        split_state.split_enabled = true;
        split_state.split_diff_enabled = true;
        split_state.outline_open = true;
        let split_tab = compute_layout(&layout, &split_state);
        render_from_layout(&mut canvas, &mut fonts, &split_tab, &split_state);
        render_from_layout(&mut canvas, &mut fonts, &tab, &state);
    }
}
