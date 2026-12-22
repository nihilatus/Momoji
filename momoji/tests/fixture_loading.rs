#[test]
fn src_unit_and_integration_tests_can_share_the_fixture_loader() {
    let payload = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/writerdeck_connected__empty_alias_uuid.dbus.txt",
    );
    assert!(payload.contains("WriterDeck KB"));

    let prompt = momoji_test_support::pairing_prompt("hhkb_enter_839201");
    assert_eq!(prompt.code.as_deref(), Some("839201"));

    let cap = momoji_test_support::input_capability("full_keyboard_120013");
    assert_eq!(cap.ev, "120013");

    let sandbox = momoji_test_support::TestSandbox::new("integration_check");
    let copied = sandbox.copy_fixture("input/capabilities/samples.tsv", "samples.tsv");
    assert!(copied.exists());

    assert_eq!(momoji_test_support::lm3630a_native_matrix().len(), 37);
    assert_eq!(
        momoji_test_support::lm3630a_retained_channel("off_retained_mixed").leda,
        177
    );

    let eval_corpus = momoji_test_support::fixture_text("ime/eval_corpus.tsv");
    let eval_cases = eval_corpus
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .count();
    assert!((80..=120).contains(&eval_cases));
}
