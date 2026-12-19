use super::*;

#[test]
fn resolve_managed_devices_preserves_duplicate_raw_names_and_restores_known_names() {
    let mut backend = MtkBluedroidBackend::new();
    let initial_sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__paired.dbus.txt",
    );
    let first = backend.resolve_managed_devices(&initial_sample);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].mac, "5A:11:22:33:44:55");
    assert_eq!(first[0].name, "Momoji JIS KB");
    assert_eq!(first[1].mac, "6B:11:22:33:AA:BB");
    assert_eq!(first[1].name, "Momoji JIS KB");

    let cleared_name_sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__name_cleared.dbus.txt",
    );
    let restored = backend.resolve_managed_devices(&cleared_name_sample);
    assert_eq!(restored.len(), 2);
    assert_eq!(restored[0].mac, "5A:11:22:33:44:55");
    assert_eq!(restored[0].name, "Momoji JIS KB");
    assert_eq!(restored[1].mac, "6B:11:22:33:AA:BB");
    assert_eq!(restored[1].name, "Momoji JIS KB");
}
