use super::has_keyboard_for_device;
use crate::kernel::SysfsKeyboardNode;
use std::path::PathBuf;

fn keyboard_node(name: &str, uniq: Option<&str>) -> SysfsKeyboardNode {
    keyboard_node_with_identities(name, uniq, None)
}

fn keyboard_node_with_identities(
    name: &str,
    uniq: Option<&str>,
    phys: Option<&str>,
) -> SysfsKeyboardNode {
    SysfsKeyboardNode {
        name: name.to_string(),
        uniq: uniq.map(str::to_string),
        phys: phys.map(str::to_string),
        sysfs_path: PathBuf::from(
            "/sys/devices/virtual/misc/uhid/0005:1D6B:0101.0001/input/input3/event3",
        ),
    }
}

fn connected_devices(devices: &[(&str, &str)]) -> Vec<(String, String)> {
    devices
        .iter()
        .map(|(mac, name)| (mac.to_string(), name.to_string()))
        .collect()
}

#[test]
fn unrelated_keyboard_does_not_confirm_direct_ble_target() {
    let connected = connected_devices(&[("AA:AA:AA:AA:AA:AA", "Keyboard A")]);
    let nodes = [keyboard_node("Keyboard A", None)];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn connected_non_keyboard_peripheral_is_not_operational_keyboard() {
    let connected = connected_devices(&[
        ("AA:AA:AA:AA:AA:AA", "Keyboard A"),
        ("BB:BB:BB:BB:BB:BB", "Mouse B"),
    ]);
    let nodes = [keyboard_node("Keyboard A", None)];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn matching_unique_keyboard_name_confirms_target() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node("Keyboard B", None)];
    assert!(has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn target_without_input_node_fails_while_another_keyboard_is_active() {
    let connected = connected_devices(&[
        ("AA:AA:AA:AA:AA:AA", "Keyboard A"),
        ("BB:BB:BB:BB:BB:BB", "Keyboard B"),
    ]);
    let nodes = [keyboard_node("Keyboard A", None)];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn duplicate_names_fail_closed_without_mac_identity() {
    let connected = connected_devices(&[
        ("AA:AA:AA:AA:AA:AA", "Twin Keyboard"),
        ("BB:BB:BB:BB:BB:BB", "Twin Keyboard"),
    ]);
    let nodes = [keyboard_node("Twin Keyboard", None)];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn explicit_sysfs_mac_identity_resolves_duplicate_names() {
    let connected = connected_devices(&[
        ("AA:AA:AA:AA:AA:AA", "Twin Keyboard"),
        ("BB:BB:BB:BB:BB:BB", "Twin Keyboard"),
    ]);
    let nodes = [keyboard_node("Twin Keyboard", Some("bb:bb:bb:bb:bb:bb"))];
    assert!(has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn mtk_reversed_uhid_uniq_matches_classic_bt_keyboard() {
    let connected = connected_devices(&[("D1:01:0C:35:05:72", "MOBO K2TF83J")]);
    let nodes = [keyboard_node_with_identities(
        "MOBO K2TF83J",
        Some("72:05:35:0C:01:D1"),
        None,
    )];
    assert!(has_keyboard_for_device(
        "D1:01:0C:35:05:72",
        &connected,
        &nodes
    ));
}

#[test]
fn reversed_uhid_uniq_disambiguates_same_name_keyboards() {
    let connected = connected_devices(&[
        ("D1:01:0C:35:05:72", "Twin Keyboard"),
        ("11:22:33:44:55:66", "Twin Keyboard"),
    ]);
    let nodes = [keyboard_node("Twin Keyboard", Some("72:05:35:0C:01:D1"))];
    assert!(has_keyboard_for_device(
        "D1:01:0C:35:05:72",
        &connected,
        &nodes
    ));
    assert!(!has_keyboard_for_device(
        "11:22:33:44:55:66",
        &connected,
        &nodes
    ));
}

#[test]
fn reversed_uhid_uniq_does_not_depend_on_a_display_name() {
    for name in ["", "D1:01:0C:35:05:72"] {
        let connected = connected_devices(&[("D1:01:0C:35:05:72", name)]);
        let nodes = [keyboard_node(name, Some("72:05:35:0C:01:D1"))];
        assert!(has_keyboard_for_device(
            "D1:01:0C:35:05:72",
            &connected,
            &nodes
        ));
    }
}

#[test]
fn reversed_uhid_uniq_fails_closed_when_forward_mac_is_connected() {
    let connected = connected_devices(&[
        ("D1:01:0C:35:05:72", "MOBO K2TF83J"),
        ("72:05:35:0C:01:D1", "Other Keyboard"),
    ]);
    let nodes = [keyboard_node("MOBO K2TF83J", Some("72:05:35:0C:01:D1"))];
    assert!(!has_keyboard_for_device(
        "D1:01:0C:35:05:72",
        &connected,
        &nodes
    ));
    assert!(has_keyboard_for_device(
        "72:05:35:0C:01:D1",
        &connected,
        &nodes
    ));
}

#[test]
fn reversed_uhid_uniq_with_conflicting_phys_is_rejected() {
    let connected = connected_devices(&[("D1:01:0C:35:05:72", "MOBO K2TF83J")]);
    let nodes = [keyboard_node_with_identities(
        "MOBO K2TF83J",
        Some("72:05:35:0C:01:D1"),
        Some("AA:BB:CC:DD:EE:FF"),
    )];
    assert!(!has_keyboard_for_device(
        "D1:01:0C:35:05:72",
        &connected,
        &nodes
    ));
}

#[test]
fn conflicting_uniq_target_and_phys_other_reject_node() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node_with_identities(
        "Keyboard B",
        Some("BB:BB:BB:BB:BB:BB"),
        Some("AA:AA:AA:AA:AA:AA"),
    )];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn conflicting_uniq_other_and_phys_target_reject_node() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node_with_identities(
        "Keyboard B",
        Some("AA:AA:AA:AA:AA:AA"),
        Some("BB:BB:BB:BB:BB:BB"),
    )];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn consistent_identity_fields_accept_target() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node_with_identities(
        "Keyboard B",
        Some("BB:BB:BB:BB:BB:BB"),
        Some("bb-bb-bb-bb-bb-bb"),
    )];
    assert!(has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn a_single_explicit_target_identity_is_sufficient() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node("Keyboard B", Some("bb_bb_bb_bb_bb_bb"))];
    assert!(has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
    let unseparated = [keyboard_node("Keyboard B", Some("bbbbbbbbbbbb"))];
    assert!(has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &unseparated
    ));
}

#[test]
fn unrelated_node_mac_cannot_match_by_name() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node("Keyboard B", Some("AA:AA:AA:AA:AA:AA"))];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn longer_identity_with_target_mac_prefix_is_rejected() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node("Keyboard B", Some("BB:BB:BB:BB:BB:BB:00"))];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn multiple_addresses_in_one_identity_field_are_rejected() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let nodes = [keyboard_node(
        "Keyboard B",
        Some("BB:BB:BB:BB:BB:BB/AA:AA:AA:AA:AA:AA"),
    )];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}

#[test]
fn malformed_mac_like_identity_blocks_name_fallback() {
    let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
    let invalid_octet = [keyboard_node(
        "Keyboard B",
        Some("BB:BB:BB:BB:BB:BB/AA:AA:AA:AA:EE:GG"),
    )];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &invalid_octet
    ));
    let mixed_separators = [keyboard_node("Keyboard B", Some("BB:BB-BB:BB:BB:BB"))];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &mixed_separators
    ));
    for truncated in ["BB:BB:BB:BB:BB:G", "BB:BB:BB:BB:BB"] {
        let nodes = [keyboard_node("Keyboard B", Some(truncated))];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }
}

#[test]
fn auto_reconnect_is_not_suppressed_by_an_unrelated_peripheral() {
    let connected = connected_devices(&[("AA:AA:AA:AA:AA:AA", "Mouse A")]);
    let nodes = [keyboard_node("Keyboard A", None)];
    assert!(!has_keyboard_for_device(
        "BB:BB:BB:BB:BB:BB",
        &connected,
        &nodes
    ));
}
