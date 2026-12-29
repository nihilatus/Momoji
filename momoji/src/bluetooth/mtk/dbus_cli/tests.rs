use super::*;

#[test]
fn classify_detects_auth_failure_on_second_line_untruncated() {
    let stderr = "Error org.bluez.Error.Failed: something went wrong\n\
                      Error org.bluez.Error.AuthenticationFailed: Authentication Failed\n\
                      extra trailing detail";
    match classify_dbus_stderr(stderr) {
        DbusError::AuthFailed(raw) => {
            // Complete payload retained: later lines and markers intact,
            // not cut to the first line / 60 chars.
            assert!(raw.contains("AuthenticationFailed"), "raw={raw:?}");
            assert!(raw.contains("extra trailing detail"), "raw={raw:?}");
        }
        other => panic!("expected AuthFailed, got {other:?}"),
    }
}

#[test]
fn classify_detects_auth_failure_marker_beyond_60_chars() {
    let stderr = format!(
        "Error org.bluez.Error.Failed: {}{}",
        "x".repeat(70),
        " Pin or Key Missing"
    );
    assert!(stderr.find("Pin or Key Missing").unwrap() > 60);
    match classify_dbus_stderr(&stderr) {
        DbusError::AuthFailed(raw) => {
            assert_eq!(raw, stderr.trim());
            assert!(raw.len() > 60, "raw must not be truncated: {raw:?}");
        }
        other => panic!("expected AuthFailed, got {other:?}"),
    }
}

#[test]
fn classify_detects_noreply_and_timed_out_as_timeout() {
    let noreply = "Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. \
                       Possible causes include: the remote application did not send a reply";
    assert_eq!(
        classify_dbus_stderr(noreply),
        DbusError::Timeout(Some(noreply.to_string()))
    );
    let timed_out = "dbus-send: Connection timed out";
    assert_eq!(
        classify_dbus_stderr(timed_out),
        DbusError::Timeout(Some(timed_out.to_string()))
    );
}

#[test]
fn classify_detects_unknown_object_already_connected_already_exists() {
    let unknown = "Error org.freedesktop.DBus.Error.UnknownObject: \
                       No such object path '/org/bluez/hci0/dev_AA_BB'";
    assert_eq!(
        classify_dbus_stderr(unknown),
        DbusError::UnknownObject(unknown.to_string())
    );
    assert_eq!(
        classify_dbus_stderr("Error org.bluez.Error.AlreadyConnected: Already Connected"),
        DbusError::AlreadyConnected
    );
    assert_eq!(
        classify_dbus_stderr("Error org.bluez.Error.AlreadyExists: Already Exists"),
        DbusError::AlreadyExists
    );
}

#[test]
fn classify_priority_order_unknown_then_already_then_timeout_then_auth() {
    // UnknownObject wins over timed out / auth markers, keeping the raw text.
    let unknown_raw = "Error org.freedesktop.DBus.Error.UnknownObject: \
                           No such object path '/org/bluez/hci0/dev_AA_BB' \
                           (timed out, AuthenticationFailed)";
    match classify_dbus_stderr(unknown_raw) {
        DbusError::UnknownObject(raw) => assert_eq!(raw, unknown_raw),
        other => panic!("expected UnknownObject, got {other:?}"),
    }
    // AlreadyConnected wins over AlreadyExists, timeout, and auth.
    assert_eq!(
        classify_dbus_stderr("AlreadyConnected AlreadyExists NoReply AuthenticationFailed"),
        DbusError::AlreadyConnected
    );
    // AlreadyExists wins over timeout and auth.
    assert_eq!(
        classify_dbus_stderr("AlreadyExists timed out Pin or Key Missing"),
        DbusError::AlreadyExists
    );
    // Timeout (D-Bus noreply / timed out) wins over auth failure.
    let noreply_auth = "Error org.freedesktop.DBus.Error.NoReply: \
                            Did not receive a reply (AuthenticationFailed)";
    assert_eq!(
        classify_dbus_stderr(noreply_auth),
        DbusError::Timeout(Some(noreply_auth.to_string()))
    );
    let timed_out_auth = "Connection timed out: Pin or Key Missing";
    assert_eq!(
        classify_dbus_stderr(timed_out_auth),
        DbusError::Timeout(Some(timed_out_auth.to_string()))
    );
}

#[test]
fn classify_falls_back_to_other_and_preserves_message() {
    let stderr = "Error org.bluez.Error.Failed: Host is down";
    assert_eq!(
        classify_dbus_stderr(stderr),
        DbusError::Other(stderr.to_string())
    );
    assert_eq!(
        classify_dbus_stderr("something else entirely"),
        DbusError::Other("something else entirely".to_string())
    );
}

#[test]
fn display_and_to_bt_error_split_diagnostics_from_typed_errors() {
    // Display is for diagnostic logs; to_bt_error is the typed boundary for locale formatting.
    assert_eq!(DbusError::Cancelled.to_string(), "cancelled");
    assert_eq!(DbusError::Cancelled.to_bt_error(), BtErrorKind::Cancelled);

    // Local deadline/budget expiry: distinguishable in logs, same typed error.
    let local_timeout = DbusError::Timeout(None);
    assert_eq!(local_timeout.to_string(), "timeout (local deadline)");
    assert_eq!(local_timeout.to_bt_error(), BtErrorKind::Timeout);

    // D-Bus reply timeouts keep the full raw stderr in Display.
    for raw in [
        "Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply",
        "dbus-send: Connection timed out",
    ] {
        let err = DbusError::Timeout(Some(raw.to_string()));
        assert_eq!(err.to_string(), raw);
        assert_eq!(err.to_bt_error(), BtErrorKind::Timeout);
    }

    // UnknownObject keeps the full raw stderr, including the object path.
    let unknown_raw = "Error org.freedesktop.DBus.Error.UnknownObject: \
                           No such object path '/org/bluez/hci0/dev_AA_BB'";
    let unknown = DbusError::UnknownObject(unknown_raw.to_string());
    assert_eq!(unknown.to_string(), unknown_raw);
    assert!(unknown.to_string().contains("/org/bluez/hci0/dev_AA_BB"));
    assert_eq!(
        unknown.to_bt_error(),
        BtErrorKind::Raw(unknown_raw.to_string())
    );

    assert_eq!(
        DbusError::AuthFailed("raw auth reason".to_string()).to_string(),
        "raw auth reason"
    );
    assert_eq!(
        DbusError::AuthFailed("raw auth reason".to_string()).to_bt_error(),
        BtErrorKind::Raw("raw auth reason".to_string())
    );
    assert_eq!(
        DbusError::Other("raw other".to_string()).to_string(),
        "raw other"
    );
    assert_eq!(
        DbusError::Other("raw other".to_string()).to_bt_error(),
        BtErrorKind::Raw("raw other".to_string())
    );
    // Unit variants keep the recognisable D-Bus error token in both views.
    assert_eq!(DbusError::AlreadyConnected.to_string(), "AlreadyConnected");
    assert_eq!(
        DbusError::AlreadyConnected.to_bt_error(),
        BtErrorKind::AlreadyConnected
    );
    assert_eq!(DbusError::AlreadyExists.to_string(), "AlreadyExists");
    assert_eq!(
        DbusError::AlreadyExists.to_bt_error(),
        BtErrorKind::AlreadyExists
    );
}
