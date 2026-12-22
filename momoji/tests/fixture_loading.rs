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
    let mut eval_cases = 0usize;
    let mut gate_cases = 0usize;
    let mut accuracy_cases = 0usize;
    for (line_idx, line) in eval_corpus.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            cols.len(),
            6,
            "eval_corpus.tsv:{} must have 6 TSV columns",
            line_idx + 1
        );
        match cols[4] {
            "gate" => gate_cases += 1,
            "accuracy" => accuracy_cases += 1,
            other => panic!("unexpected tier {other:?} at line {}", line_idx + 1),
        }
        eval_cases += 1;
    }
    assert!((80..=120).contains(&eval_cases));
    assert!(gate_cases >= 80);
    assert!(accuracy_cases >= 12);
}
