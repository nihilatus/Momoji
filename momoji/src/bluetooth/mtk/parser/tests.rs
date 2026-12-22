use super::*;

#[test]
fn short_err_strips_dbus_prefixes() {
    assert_eq!(
        short_err("Error org.bluez.Error.AuthenticationFailed: Authentication Failed\nmore"),
        "AuthenticationFailed: Authentication Failed"
    );
}

#[test]
fn mtm_alias_falls_back_to_name_and_paired_peripheral_is_hid() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/writerdeck_connected__empty_alias_uuid.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 1);
    assert_eq!(devs[0].name, "WriterDeck KB");
    assert!(devs[0].paired);
    assert!(devs[0].connected);
    assert!(devs[0].is_hid_candidate);
    assert!(!devs[0].is_keyboard_hint);
}

#[test]
fn gaming_icon_is_candidate_not_keyboard_hint() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/gaming_icon__candidate_not_keyboard.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 1);
    assert!(devs[0].is_hid_candidate);
    assert!(!devs[0].is_keyboard_hint);
}

#[test]
fn keyboard_icon_is_candidate_and_keyboard_hint() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/keyboard_icon__candidate_and_hint.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 1);
    assert!(devs[0].is_hid_candidate);
    assert!(devs[0].is_keyboard_hint);
}

#[test]
fn classifies_hid_appearance_values_without_overstating_keyboard_hints() {
    let cases = [
        (960, true, false),
        (961, true, true),
        (962, true, false),
        (963, true, false),
        (964, true, false),
    ];

    for (appearance, expected_candidate, expected_keyboard_hint) in cases {
        let sample = format!(
            r#"
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "11:22:33:44:55:66"
                  )
                  dict entry(
                     string "Appearance"
                     variant uint16 {appearance}
                  )
               ]
            )
         ]
      )
"#
        );
        let devices = parse_managed_objects(&sample);
        assert_eq!(devices.len(), 1, "Appearance {appearance}");
        assert_eq!(
            devices[0].is_hid_candidate, expected_candidate,
            "Appearance {appearance}"
        );
        assert_eq!(
            devices[0].is_keyboard_hint, expected_keyboard_hint,
            "Appearance {appearance}"
        );
    }
}

#[test]
fn parses_mtk_bluedroid_managed_objects() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/hhkb_keychron__paired_and_unpaired.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 2);
    assert_eq!(devs[0].name, "HHKB-Hybrid_1");
    assert_eq!(devs[0].mac, "E4:17:D8:EC:04:1E");
    assert!(devs[0].connected);
    assert!(devs[0].paired);
    assert_eq!(devs[1].name, "Keychron K3");
    assert!(!devs[1].connected);
}

#[test]
fn ignores_adapter_and_gatt_children_and_prioritizes_named_devices() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/mixed_devices__adapter_and_gatt_filtered.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 2);
    // Named Android keyboard must sort before unnamed MAC-only device and not be overwritten by hci0
    assert_eq!(devs[0].name, "MyAndroidKeyboard");
    assert_eq!(devs[0].mac, "AA:BB:CC:DD:EE:FF");
    assert_eq!(devs[1].mac, "11:22:33:44:55:66");
}

#[test]
fn prioritizes_unnamed_ble_hid_devices_and_preserves_duplicate_names() {
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/unnamed_ble_hogp__sorted_before_speaker.dbus.txt",
    );
    let devs = parse_managed_objects(&sample);
    assert_eq!(devs.len(), 2);
    // Unnamed BLE HOGP (0x1812) must be detected as HID and sort before non-HID named speaker
    assert_eq!(devs[0].mac, "5A:11:22:33:44:55");
    assert!(devs[0].is_hid_candidate);
    assert_eq!(devs[1].name, "RandomSpeaker");
    assert!(!devs[1].is_hid_candidate);

    let dup_sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__parser.dbus.txt",
    );
    let dup = parse_managed_objects(&dup_sample);
    assert_eq!(dup.len(), 2);
    assert_eq!(dup[0].mac, "5A:11:22:33:44:55");
    assert_eq!(dup[0].name, "Momoji JIS KB");
    assert_eq!(dup[1].mac, "6B:11:22:33:AA:BB");
    assert_eq!(dup[1].name, "Momoji JIS KB");
}

#[test]
fn auth_failure_classification_and_rpa_fallback_matching() {
    let wrapped = format!(
        "接続できません: {}",
        short_err("Error org.bluez.Error.AuthenticationFailed: Authentication Failed")
    );
    assert!(is_auth_failure(&wrapped));
    assert!(is_auth_failure("org.bluez.Error.AuthenticationRejected"));
    assert!(is_auth_failure("Pin or Key Missing"));
    assert!(!is_auth_failure("接続できません: タイムアウト"));
    assert!(!is_auth_failure("org.bluez.Error.Failed: Host is down"));

    let devs = vec![
        BtDeviceRow {
            mac: "11:22:33:44:55:66".into(),
            name: "Momoji JIS KB".into(),
            paired: false,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "77:88:99:AA:BB:CC".into(),
            name: "Paired peripheral".into(),
            paired: true,
            connected: false,
            is_hid_candidate: false,
            is_keyboard_hint: false,
        },
        BtDeviceRow {
            mac: "DE:AD:BE:EF:00:01".into(),
            name: "Momoji JIS KB".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
    ];
    // Unpaired MAC must not match directly; RPA fallback must pick a unique paired name.
    let cand = find_reconnect_candidate(&devs, "11:22:33:44:55:66", Some("Momoji JIS KB"));
    assert_eq!(cand.map(|d| d.mac.as_str()), Some("DE:AD:BE:EF:00:01"));
    // Without fallback name, unpaired MAC yields None
    assert!(find_reconnect_candidate(&devs, "11:22:33:44:55:66", None).is_none());
    // Exact paired MAC always wins directly
    let exact = find_reconnect_candidate(&devs, "77:88:99:AA:BB:CC", Some("Other"));
    assert_eq!(exact.map(|d| d.mac.as_str()), Some("77:88:99:AA:BB:CC"));

    let class_zero_ble = [BtDeviceRow {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        name: "BLE Keyboard".into(),
        paired: true,
        connected: false,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    }];
    assert_eq!(
        find_reconnect_candidate(&class_zero_ble, "11:22:33:44:55:66", Some("BLE Keyboard"))
            .map(|device| device.mac.as_str()),
        Some("AA:BB:CC:DD:EE:FF")
    );

    let duplicate_name = BtDeviceRow {
        mac: "12:34:56:78:9A:BC".into(),
        name: "Momoji JIS KB".into(),
        paired: true,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    };
    let mut ambiguous = devs.clone();
    ambiguous.push(duplicate_name);
    assert!(
        find_reconnect_candidate(&ambiguous, "11:22:33:44:55:66", Some("Momoji JIS KB")).is_none()
    );
}

#[test]
fn newly_paired_rpa_resolution_requires_one_candidate() {
    let devices = vec![
        BtDeviceRow {
            mac: "11:22:33:44:55:66".into(),
            name: "RPA".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "AA:BB:CC:DD:EE:FF".into(),
            name: "Keyboard".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
    ];
    let before = HashSet::from(["11:22:33:44:55:66".to_string()]);
    assert_eq!(
        find_newly_paired_candidate(&devices, "11:22:33:44:55:66", &before)
            .map(|device| device.mac.as_str()),
        Some("AA:BB:CC:DD:EE:FF")
    );

    let mut ambiguous = devices.clone();
    ambiguous.push(BtDeviceRow {
        mac: "12:34:56:78:9A:BC".into(),
        name: "Other".into(),
        paired: true,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    });
    assert!(find_newly_paired_candidate(&ambiguous, "11:22:33:44:55:66", &before).is_none());
}

#[test]
fn parse_connect_info_classifies_classic_hid_vs_ble_and_unadvertised_rpa() {
    let mobo_classic = r#"
      dict entry(
         string "Appearance"
         variant uint16 0
      )
      dict entry(
         string "Class"
         variant uint32 9536
      )
      dict entry(
         string "Icon"
         variant string "input-keyboard"
      )
      dict entry(
         string "Paired"
         variant boolean false
      )
      dict entry(
         string "Trusted"
         variant boolean true
      )
      dict entry(
         string "UUIDs"
         variant array [
         ]
      )
"#;
    let mobo = parse_connect_info(mobo_classic);
    assert!(mobo.trusted);
    assert!(!mobo.paired);
    assert!(mobo.has_keyboard_icon);
    assert!(mobo.has_classic_keyboard_class);
    assert!(!mobo.is_ble_hid());
    assert!(mobo.is_classic_hid_direct_connect());

    // WriterDeck BLE snapshot has Class=1280 (0x0500 without minor keyboard bit 0x0040).
    let writerdeck_class_only = r#"
      dict entry(
         string "Class"
         variant uint32 1280
      )
      dict entry(
         string "UUIDs"
         variant array [
         ]
      )
"#;
    let writerdeck = parse_connect_info(writerdeck_class_only);
    assert!(!writerdeck.is_ble_hid());
    assert!(!writerdeck.is_classic_hid_direct_connect());

    // Unadvertised Android BLE RPA (Class=0, UUIDs=[]) must never take direct connect.
    let android_rpa = r#"
      dict entry(
         string "Class"
         variant uint32 0
      )
      dict entry(
         string "UUIDs"
         variant array [
         ]
      )
"#;
    let rpa = parse_connect_info(android_rpa);
    assert!(!rpa.is_ble_hid());
    assert!(!rpa.is_classic_hid_direct_connect());

    // Non-zero BLE Appearance excludes direct Classic connect even with input-keyboard Icon.
    let ble_appearance = r#"
      dict entry(
         string "Appearance"
         variant uint16 961
      )
      dict entry(
         string "Class"
         variant uint32 9536
      )
      dict entry(
         string "Icon"
         variant string "input-keyboard"
      )
"#;
    let ble_kbd = parse_connect_info(ble_appearance);
    assert!(!ble_kbd.is_classic_hid_direct_connect());

    // Single-line Classic HID UUID array still enables Classic direct connect.
    let single_line_uuid = r#"
      dict entry(
         string "UUIDs"
         variant array [ string "00001124-0000-1000-8000-00805f9b34fb" ]
      )
"#;
    let classic_uuid = parse_connect_info(single_line_uuid);
    assert!(classic_uuid.has_classic_hid);
    assert!(classic_uuid.is_classic_hid_direct_connect());
}
