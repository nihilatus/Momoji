use super::{pair_completion, PairCompletion};
use crate::bluetooth::BtDeviceRow;
use std::collections::HashSet;

fn device(mac: &str, paired: bool) -> BtDeviceRow {
    BtDeviceRow {
        mac: mac.to_string(),
        name: mac.to_string(),
        paired,
        connected: false,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    }
}

#[test]
fn resolves_new_identity_after_timeout_or_already_exists() {
    let before = HashSet::new();
    let managed = vec![device("A1:B2:C3:D4:E5:F6", true)];

    for pair_result in ["timeout", "AlreadyExists"] {
        let completion = pair_completion(false, "53:43:4E:1F:39:49", &managed, &before);
        assert_eq!(
            completion,
            PairCompletion::Resolved("A1:B2:C3:D4:E5:F6".to_string()),
            "pair result: {pair_result}"
        );
    }
}

#[test]
fn leaves_pairing_pending_when_no_new_bond_exists() {
    let before = HashSet::new();
    let managed = vec![device("53:43:4E:1F:39:49", false)];

    assert_eq!(
        pair_completion(false, "53:43:4E:1F:39:49", &managed, &before),
        PairCompletion::Pending
    );
}

#[test]
fn fails_closed_when_multiple_new_bonds_are_present() {
    let before = HashSet::new();
    let managed = vec![
        device("A1:B2:C3:D4:E5:F6", true),
        device("A1:B2:C3:D4:E5:F7", true),
    ];

    assert_eq!(
        pair_completion(false, "53:43:4E:1F:39:49", &managed, &before),
        PairCompletion::Pending
    );
}
