use super::*;
use crate::kernel::{ImePrefs, ScreenOrientation, WriterFontFamily, WritingDirection};
use crate::ui::MenuTab;

#[test]
fn duplicate_device_names_add_mac_tail_in_ui_labels_without_mutating_rows() {
    let state = OverlayMenuState {
        active_tab: MenuTab::Bluetooth,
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
        bt_powered: true,
        bt_scanning: false,
        bt_status: BtStatusKind::Custom("Bluetooth ON".into()),
        bt_connecting_mac: None,
        bt_active_keyboard_name: Some("Momoji JIS KB".into()),
        bt_devices: vec![
            BtDeviceRow {
                mac: "5A:11:22:33:44:55".into(),
                name: "Momoji JIS KB".into(),
                paired: true,
                connected: true,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "E4:17:D8:EC:04:1E".into(),
                name: "HHKB-Hybrid_1".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "11-22-33-44-55-66".into(),
                paired: false,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: false,
            },
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "11-22-33-44-55-66".into(),
                paired: false,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: false,
            },
            BtDeviceRow {
                mac: "6B:11:22:33:AA:BB".into(),
                name: "momoji jis kb".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
        ],
        bt_page: 0,
    };

    let counts = duplicate_name_counts(&state.bt_devices);
    assert!(device_row_label(&state, &state.bt_devices[0], &counts)
        .starts_with("Momoji JIS KB (44:55)  ["));
    assert!(device_row_label(&state, &state.bt_devices[1], &counts).starts_with("HHKB-Hybrid_1  ["));
    assert!(
        device_row_label(&state, &state.bt_devices[2], &counts).starts_with("11-22-33-44-55-66  [")
    );
    assert!(device_row_label(&state, &state.bt_devices[4], &counts)
        .starts_with("momoji jis kb (AA:BB)  ["));

    assert_eq!(state.bt_devices[0].name, "Momoji JIS KB");
    assert_eq!(state.bt_devices[4].name, "momoji jis kb");
}

#[test]
fn bluetooth_tab_layout_renders_and_hit_tests_in_both_screen_shapes() {
    let devices = vec![
        BtDeviceRow {
            mac: "11:11:11:11:11:01".into(),
            name: "Unpaired KB".into(),
            paired: false,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "11:11:11:11:11:02".into(),
            name: "Paired KB".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "11:11:11:11:11:03".into(),
            name: "Connected KB".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "11:11:11:11:11:04".into(),
            name: "Connecting KB".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "11:11:11:11:11:05".into(),
            name: "Page2 KB".into(),
            paired: false,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
    ];
    let state = OverlayMenuState {
        active_tab: MenuTab::Bluetooth,
        bt_powered: true,
        bt_scanning: false,
        bt_connecting_mac: Some("11:11:11:11:11:04".into()),
        bt_devices: devices,
        bt_page: 0,
        ..OverlayMenuState::default()
    };

    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
        let menu_layout = super::super::compute_menu_layout(w, h);
        let tab = compute_layout(&menu_layout, &state);
        assert_eq!(tab.rows.len(), DEVICES_PER_PAGE);
        assert_eq!(tab.total_pages, 2);

        let (prev_b, next_b) = tab.pagination.expect("5 devices should paginate");
        assert!(
            tab.rows[DEVICES_PER_PAGE - 1].main_rect.bottom < prev_b.top,
            "4th device row overlaps pagination at {w}x{h}"
        );

        assert_eq!(
            tab.hit_test(&state, tab.power_btn.center_x(), tab.power_btn.center_y()),
            MenuTouchAction::BtTogglePower(false)
        );
        assert_eq!(
            tab.hit_test(&state, tab.scan_btn.center_x(), tab.scan_btn.center_y()),
            MenuTouchAction::BtToggleScan
        );

        // Slot 0: unpaired (no remove button) -> connect
        assert!(tab.rows[0].remove_rect.is_none());
        assert_eq!(
            tab.hit_test(
                &state,
                tab.rows[0].main_rect.center_x(),
                tab.rows[0].main_rect.center_y(),
            ),
            MenuTouchAction::BtConnectDevice("11:11:11:11:11:01".into())
        );

        // Slot 1: paired (with remove button) -> connect / remove
        let rm1 = tab.rows[1].remove_rect.expect("paired remove button");
        assert_eq!(
            tab.hit_test(
                &state,
                tab.rows[1].main_rect.center_x(),
                tab.rows[1].main_rect.center_y(),
            ),
            MenuTouchAction::BtConnectDevice("11:11:11:11:11:02".into())
        );
        assert_eq!(
            tab.hit_test(&state, rm1.center_x(), rm1.center_y()),
            MenuTouchAction::BtRemoveDevice("11:11:11:11:11:02".into())
        );

        // Slot 2: connected (with remove button) -> disconnect / remove
        let rm2 = tab.rows[2].remove_rect.expect("connected remove button");
        assert_eq!(
            tab.hit_test(
                &state,
                tab.rows[2].main_rect.center_x(),
                tab.rows[2].main_rect.center_y(),
            ),
            MenuTouchAction::BtDisconnectDevice("11:11:11:11:11:03".into())
        );
        assert_eq!(
            tab.hit_test(&state, rm2.center_x(), rm2.center_y()),
            MenuTouchAction::BtRemoveDevice("11:11:11:11:11:03".into())
        );

        // Slot 3: connecting (no remove button) -> cancel
        assert!(tab.rows[3].remove_rect.is_none());
        assert_eq!(
            tab.hit_test(
                &state,
                tab.rows[3].main_rect.center_x(),
                tab.rows[3].main_rect.center_y(),
            ),
            MenuTouchAction::BtCancelConnect
        );

        // Pagination
        assert_eq!(
            tab.hit_test(&state, next_b.center_x(), next_b.center_y()),
            MenuTouchAction::BtSetPage(1)
        );
        assert_eq!(
            tab.hit_test(&state, prev_b.center_x(), prev_b.center_y()),
            MenuTouchAction::BtSetPage(0)
        );

        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        render_from_layout(&mut canvas, &mut fonts, &tab, &state);
    }
}
