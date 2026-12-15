#[test]
fn src_unit_and_integration_tests_can_share_the_fixture_loader() {
    let payload = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/writerdeck_connected__empty_alias_uuid.dbus.txt",
    );
    assert!(payload.contains("WriterDeck KB"));

    let prompt = momoji_test_support::pairing_prompt("hhkb_enter_839201");
    assert_eq!(prompt.code.as_deref(), Some("839201"));
}
