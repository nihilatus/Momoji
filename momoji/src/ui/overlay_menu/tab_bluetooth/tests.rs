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
