use super::*;

#[test]
fn dbus_call_bounded_rejects_cancelled_and_expired_deadline_without_spawning() {
    let mut backend = MtkBluedroidBackend::new(Arc::new(NoopHidProbe));
    let cancel = Arc::new(AtomicBool::new(true));
    backend.attach_cancel_flag(Arc::clone(&cancel));

    let err = backend
        .dbus_call_bounded(
            "/org/bluez/hci0",
            "org.freedesktop.DBus.Properties.Get",
            &[],
            1_500,
            Some(Instant::now() + Duration::from_secs(5)),
        )
        .unwrap_err();
    assert_eq!(err, DbusError::Cancelled);
    assert_eq!(err.to_bt_error(), BtErrorKind::Cancelled);

    cancel.store(false, Ordering::SeqCst);
    let expired = Instant::now() - Duration::from_millis(1);
    let err = backend
        .dbus_call_bounded(
            "/org/bluez/hci0",
            "org.freedesktop.DBus.Properties.Get",
            &[],
            1_500,
            Some(expired),
        )
        .unwrap_err();
    assert_eq!(err, DbusError::Timeout(None));
    assert_eq!(err.to_string(), "timeout (local deadline)");
    assert_eq!(err.to_bt_error(), BtErrorKind::Timeout);
}
