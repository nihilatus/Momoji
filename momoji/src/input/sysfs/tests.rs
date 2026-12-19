use super::{describe_sysfs_input_devices_from_sysfs, uhid_keyboard_nodes_from_roots};
use super::{
    enumerate_event_indices, input_caps_have_keyboard, parse_event_index,
    sysfs_key_cap_has_keyboard,
};
use crate::input::{KEY_A, KEY_ENTER, KEY_SPACE, KEY_Z, REQUIRED_KEYBOARD_KEYS};
use momoji_test_support::{
    input_capabilities, input_capability, materialize_sysfs_event_entries, TestSandbox,
};

fn sysfs_bitmap_32_with_bits(bits: &[usize]) -> String {
    let last_word = bits.iter().copied().max().unwrap_or(0) / 32;
    let mut words = vec![0u32; last_word + 1];
    for &bit in bits {
        words[bit / 32] |= 1 << (bit % 32);
    }
    words
        .iter()
        .rev()
        .map(|word| format!("{word:08x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn sysfs_bitmap_64_with_bits(bits: &[usize]) -> String {
    let last_word = bits.iter().copied().max().unwrap_or(0) / 64;
    let mut words = vec![0u64; last_word + 1];
    for &bit in bits {
        words[bit / 64] |= 1u64 << (bit % 64);
    }
    words
        .iter()
        .rev()
        .map(|word| format!("{word:016x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn parses_only_exact_event_names() {
    for (name, expected) in [
        ("event0", Some(0)),
        ("event3", Some(3)),
        ("event23", Some(23)),
        ("event24", Some(24)),
        ("event31", Some(31)),
        ("event128", Some(128)),
    ] {
        assert_eq!(parse_event_index(name), expected);
    }
    for name in ["event", "eventfoo", "event2x", "mouse0", "mice", "input0"] {
        assert_eq!(parse_event_index(name), None);
    }
}

#[test]
fn enumerates_all_valid_events_numerically_without_a_fixed_maximum() {
    let sandbox = TestSandbox::new("sysfs_enum");
    materialize_sysfs_event_entries(&sandbox, "sysfs_full_enum");
    assert_eq!(
        enumerate_event_indices(sandbox.root()),
        vec![0, 3, 23, 24, 31, 128]
    );
}

#[test]
fn discovers_only_present_uhid_keyboard_nodes_including_high_indices() {
    let sandbox = TestSandbox::new("sysfs_uhid_evdev");
    momoji_test_support::materialize_sysfs_device_tree(&sandbox, "uhid_discovery_mixed");

    let nodes = uhid_keyboard_nodes_from_roots(&sandbox.path("sys"), &sandbox.path("dev/input"));
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name, "UHID Keyboard");
    assert!(nodes[0].sysfs_path.to_string_lossy().contains("uhid"));
}

#[test]
fn detects_keyboard_across_32_and_64_bit_sysfs_bitmaps() {
    for case in [
        // 32-bit ARMv7 (Kobo Clara BW): KEY_Z (44) & KEY_SPACE (57) in word 1, KEY_ENTER (28) & KEY_A (30) in word 0
        "kbd_32bit_padded",
        "kbd_32bit_compact",
        "kbd_32bit_leading_zero",
        "full_keyboard_120013",
        // 64-bit Linux: all 4 keys fall in word 0 (0x0200100050000000)
        "kbd_64bit_compact",
        "kbd_64bit_padded",
        "kbd_64bit_leading_zero",
        "kbd_64bit_high_word",
    ] {
        let cap = input_capability(case);
        assert!(
            input_caps_have_keyboard(&cap.ev, &cap.key),
            "capability case {case} should detect keyboard"
        );
    }
}

#[test]
fn requires_all_four_keys_in_both_32_and_64_bit_bitmaps() {
    assert_eq!(REQUIRED_KEYBOARD_KEYS, [KEY_A, KEY_Z, KEY_SPACE, KEY_ENTER]);
    let full_32 = sysfs_bitmap_32_with_bits(&REQUIRED_KEYBOARD_KEYS);
    let full_64 = sysfs_bitmap_64_with_bits(&REQUIRED_KEYBOARD_KEYS);
    assert_eq!(full_32, input_capability("kbd_32bit_padded").key);
    assert_eq!(full_64, input_capability("kbd_64bit_padded").key);
    assert!(input_caps_have_keyboard("2", &full_32));
    assert!(input_caps_have_keyboard("2", &full_64));

    for missing in REQUIRED_KEYBOARD_KEYS {
        let remaining: Vec<usize> = REQUIRED_KEYBOARD_KEYS
            .iter()
            .copied()
            .filter(|&key| key != missing)
            .collect();
        let partial_32 = sysfs_bitmap_32_with_bits(&remaining);
        let partial_64 = sysfs_bitmap_64_with_bits(&remaining);
        assert!(
            !input_caps_have_keyboard("2", &partial_32),
            "32-bit bitmap missing key {missing} should be rejected"
        );
        assert!(
            !input_caps_have_keyboard("2", &partial_64),
            "64-bit bitmap missing key {missing} should be rejected"
        );
    }
}

#[test]
fn rejects_legacy_three_key_mask_without_z_and_space() {
    // Legacy KEY_Q (16) + KEY_ENTER (28) + KEY_A (30) = 0x50010000
    for case in [
        "legacy_3key_single",
        "legacy_3key_32bit_2words",
        "legacy_3key_64bit_2words",
    ] {
        let cap = input_capability(case);
        assert!(
            !sysfs_key_cap_has_keyboard(&cap.key),
            "legacy case {case} should be rejected"
        );
        assert!(!input_caps_have_keyboard(&cap.ev, &cap.key));
    }
}

#[test]
fn rejects_non_keyboard_and_shifted_or_malformed_capabilities() {
    for case in [
        "mouse_btn_left_right",
        "controller_buttons",
        "power_keys",
        "zero_key",
        "zero_ev",
        "empty_ev",
        "empty_key",
        "malformed_nonhex_key",
        "malformed_multiword_ev",
    ] {
        let cap = input_capability(case);
        assert!(
            !input_caps_have_keyboard(&cap.ev, &cap.key),
            "capability case {case} should be rejected"
        );
    }

    // Shifted words (bits moved into higher words) must not match
    for case in ["shifted_32bit", "shifted_64bit"] {
        let cap = input_capability(case);
        assert!(
            !sysfs_key_cap_has_keyboard(&cap.key),
            "shifted capability case {case} should be rejected"
        );
    }

    for cap in input_capabilities() {
        assert_eq!(
            input_caps_have_keyboard(&cap.ev, &cap.key),
            cap.expect_keyboard,
            "capability fixture {} expectation mismatch",
            cap.case
        );
    }
}

#[test]
fn describe_sysfs_input_devices_checks_ev_key_and_four_keys() {
    let sandbox = TestSandbox::new("sysfs_describe");
    momoji_test_support::materialize_sysfs_device_tree(&sandbox, "describe_mixed_devices");

    let desc = describe_sysfs_input_devices_from_sysfs(&sandbox.path("sys"));
    assert_eq!(
            desc,
            "event2(NoEvKey,uhid=0,kbd=0), event3(WriterDeck KB,uhid=1,kbd=1), event4(Legacy3Key,uhid=1,kbd=0)"
        );
}
