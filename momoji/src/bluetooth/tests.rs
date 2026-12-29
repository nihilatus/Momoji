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

#[test]
fn null_bluetooth_backend_and_disabled_service_are_inert() {
    let mut backend = NullBluetoothBackend;
    let snap = backend.refresh_status();
    assert!(!snap.powered);
    assert!(!snap.scanning);
    assert!(snap.devices.is_empty());
    assert!(!snap.was_activated);
    assert!(backend.set_powered(true).is_err());
    assert!(backend.set_powered(false).is_ok());
    assert!(backend.set_scanning(true).is_err());
    assert!(backend.set_scanning(false).is_ok());
    assert!(backend.connect_device("AA:BB:CC:DD:EE:FF").is_err());
    assert!(matches!(
        backend.auto_reconnect_device("AA:BB:CC:DD:EE:FF", None),
        AutoReconnectOutcome::Cancelled
    ));
    assert!(backend.disconnect_device("AA:BB:CC:DD:EE:FF").is_ok());
    assert!(backend.remove_device("AA:BB:CC:DD:EE:FF").is_err());
    backend.prepare_suspend();
    backend.prepare_suspend_until(Instant::now());
    let wake = backend.on_wake_health_check();
    assert!(!wake.powered && !wake.any_connected && !wake.agent_re_registered);

    let mut svc = BluetoothService::disabled();
    svc.send(BtCommand::SetPowered(true));
    assert!(svc.poll_events().is_empty());
    assert!(!svc.latest().powered);
    assert!(svc.latest().devices.is_empty());
    assert!(!svc.was_activated());
    assert_eq!(
        svc.prepare_suspend(std::time::Duration::from_millis(10)),
        SuspendAck::Acked
    );
    svc.notify_wake(false);
    assert_eq!(
        svc.shutdown(std::time::Duration::from_millis(10)),
        SuspendAck::Acked
    );
}
