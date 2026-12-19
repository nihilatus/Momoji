use super::*;
use crate::bluetooth::reconnect::ReconnectState;
use crate::input::SysfsKeyboardNode;
use std::path::PathBuf;

#[test]
fn duplicate_name_devices_keep_raw_name_across_query_connect_outcome_rpa_and_adoption() {
    let mut backend = MtkBluedroidBackend::new();
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__paired.dbus.txt",
    );
    let devices = backend.resolve_managed_devices(&sample);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name, "Momoji JIS KB");
    assert_eq!(devices[1].name, "Momoji JIS KB");

    let outcome = build_connect_outcome(&devices, "5A:11:22:33:44:55", true);
    assert_eq!(outcome.mac, "5A:11:22:33:44:55");
    assert_eq!(outcome.name.as_deref(), Some("Momoji JIS KB"));
    assert!(outcome.paired);

    let connected_devices: Vec<(String, String)> = devices
        .iter()
        .filter(|device| device.connected)
        .map(|device| (device.mac.clone(), device.name.clone()))
        .collect();
    let nodes = [SysfsKeyboardNode {
        name: "Momoji JIS KB".to_string(),
        uniq: None,
        phys: None,
        sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
    }];
    assert!(has_keyboard_for_device(
        "5A:11:22:33:44:55",
        &connected_devices,
        &nodes
    ));

    let rpa_rotated = vec![BtDeviceRow {
        mac: "DE:AD:BE:EF:00:01".to_string(),
        name: "Momoji JIS KB".to_string(),
        paired: true,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    assert_eq!(
        find_reconnect_candidate(&rpa_rotated, "5A:11:22:33:44:55", outcome.name.as_deref())
            .map(|dev| dev.mac.as_str()),
        Some("DE:AD:BE:EF:00:01")
    );

    let mut reconnect = ReconnectState {
        want_mac: Some("OLD:MAC:00:00:00:01".to_string()),
        want_name: outcome.name.clone(),
        prefer_live_adoption: true,
        evdev_connected: true,
        ..ReconnectState::default()
    };
    let adopted = reconnect.adopt_connected_device(&devices, &nodes);
    assert_eq!(
        adopted
            .as_ref()
            .map(|dev| (dev.mac.as_str(), dev.name.as_str())),
        Some(("5A:11:22:33:44:55", "Momoji JIS KB"))
    );
    assert_eq!(reconnect.want_mac.as_deref(), Some("5A:11:22:33:44:55"));
    assert_eq!(reconnect.want_name.as_deref(), Some("Momoji JIS KB"));
}

#[test]
fn map_connect_error_auth_failed_uses_raw_reason_once_without_context_prefix() {
    // Auth marker sits on the second line / past 60 chars: classification
    // already happened on the untruncated raw_reason, so the typed
    // variant maps to BondInvalid regardless of what survives truncation.
    let raw_reason = format!(
        "Error org.bluez.Error.Failed: {}\nPin or Key Missing",
        "x".repeat(70)
    );
    let outcome = map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::AuthFailed {
            context: "接続できません",
            raw_reason: raw_reason.clone(),
        },
    );
    match outcome {
        AutoReconnectOutcome::BondInvalid { mac, reason } => {
            assert_eq!(mac, "AA:BB:CC:DD:EE:FF");
            // Exactly one short_err application on the raw reason:
            // no "接続できません: " prefix consuming the 60-char budget.
            assert_eq!(reason, short_err(&raw_reason));
            assert!(!reason.starts_with("接続できません"));
            assert_eq!(reason.chars().count(), 60);
        }
        other => panic!("expected BondInvalid, got {other:?}"),
    }

    // Manual-connect wording still goes through to_user_message with the
    // context prefix and a single short_err on the raw reason.
    let err = ConnectError::AuthFailed {
        context: "ペアリング失敗",
        raw_reason: raw_reason.clone(),
    };
    assert_eq!(
        err.to_user_message(),
        format!("ペアリング失敗: {}", short_err(&raw_reason))
    );
}

#[test]
fn map_connect_error_hid_cancelled_and_other_do_not_depend_on_japanese_text() {
    match map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::HidNotEstablished,
    ) {
        AutoReconnectOutcome::HidNotEstablished { mac } => {
            assert_eq!(mac, "AA:BB:CC:DD:EE:FF");
        }
        other => panic!("expected HidNotEstablished, got {other:?}"),
    }
    // The typed variant's outward wording is unchanged.
    assert_eq!(
        ConnectError::HidNotEstablished.to_user_message(),
        "HID未確立（対象デバイスのキーボード入力を確認できません）"
    );

    assert!(matches!(
        map_connect_error_to_auto_reconnect("AA:BB:CC:DD:EE:FF", false, ConnectError::Cancelled),
        AutoReconnectOutcome::Cancelled
    ));

    // Cancellation flag takes precedence, mirroring the legacy guard order.
    assert!(matches!(
        map_connect_error_to_auto_reconnect(
            "AA:BB:CC:DD:EE:FF",
            true,
            ConnectError::AuthFailed {
                context: "接続できません",
                raw_reason: "Pin or Key Missing".to_string(),
            }
        ),
        AutoReconnectOutcome::Cancelled
    ));

    match map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::Other("タイムアウト".to_string()),
    ) {
        AutoReconnectOutcome::NotReady(msg) => assert_eq!(msg, "タイムアウト"),
        other => panic!("expected NotReady, got {other:?}"),
    }
    assert_eq!(
        ConnectError::Cancelled.to_user_message(),
        "キャンセルされました"
    );
}
