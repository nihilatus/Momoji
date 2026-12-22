use super::*;

fn row(mac: &str, name: &str) -> BtDeviceRow {
    BtDeviceRow {
        mac: mac.to_string(),
        name: name.to_string(),
        paired: false,
        connected: false,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    }
}

#[test]
fn has_mac_like_name_matches_mac_with_colon_or_dash_separators() {
    assert!(row("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
    assert!(row("AA:BB:CC:DD:EE:FF", "AA-BB-CC-DD-EE-FF").has_mac_like_name());
    assert!(row("AA-BB-CC-DD-EE-FF", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
    assert!(row("AA-BB-CC-DD-EE-FF", "AA-BB-CC-DD-EE-FF").has_mac_like_name());
}

#[test]
fn has_mac_like_name_is_case_insensitive_and_trims_whitespace() {
    assert!(row("aa:bb:cc:dd:ee:ff", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
    assert!(row("AA:BB:CC:DD:EE:FF", "aa-bb-cc-dd-ee-ff").has_mac_like_name());
    assert!(row("  AA:BB:CC:DD:EE:FF  ", "  AA:BB:CC:DD:EE:FF  ").has_mac_like_name());
    assert!(row("AA:BB:CC:DD:EE:FF", "  aa-bb-cc-dd-ee-ff ").has_mac_like_name());
}

#[test]
fn has_mac_like_name_rejects_normal_device_names() {
    assert!(!row("AA:BB:CC:DD:EE:FF", "HHKB-Hybrid_1").has_mac_like_name());
    assert!(!row("AA:BB:CC:DD:EE:FF", "My Keyboard").has_mac_like_name());
    assert!(!row("AA:BB:CC:DD:EE:FF", "").has_mac_like_name());
    assert!(!row("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FE").has_mac_like_name());
}

#[test]
fn bt_power_off_on_suspend_defaults_to_true_and_honors_explicit_override() {
    assert!(bt_power_off_on_suspend_from_env(None));
    assert!(bt_power_off_on_suspend_from_env(Some(true)));
    assert!(!bt_power_off_on_suspend_from_env(Some(false)));
}
