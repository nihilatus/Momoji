use super::super::sysfs::{enumerate_event_indices, sysfs_probe_keyboard_in};
use momoji_test_support::{input_capability, materialize_sysfs_event_entries, TestSandbox};

#[test]
fn uhid_mouse_with_ev_key_is_not_a_keyboard() {
    let sandbox = TestSandbox::new("discovery_mouse");
    let mouse = input_capability("uhid_mouse_discovery");
    sandbox.write_text("class/input/event128/device/capabilities/ev", &mouse.ev);
    sandbox.write_text("class/input/event128/device/capabilities/key", &mouse.key);

    assert!(!sysfs_probe_keyboard_in(&sandbox.path("class/input"), 128));
}

#[test]
fn sysfs_probe_requires_all_four_keys() {
    let sandbox = TestSandbox::new("discovery_four_keys");
    let legacy = input_capability("legacy_3key_single");
    let four_keys = input_capability("kbd_32bit_compact");
    sandbox.write_text("class/input/event128/device/capabilities/ev", &legacy.ev);
    sandbox.write_text("class/input/event128/device/capabilities/key", &legacy.key);

    let class_input = sandbox.path("class/input");
    assert!(!sysfs_probe_keyboard_in(&class_input, 128));

    sandbox.write_text(
        "class/input/event128/device/capabilities/key",
        &four_keys.key,
    );
    assert!(sysfs_probe_keyboard_in(&class_input, 128));
}

#[test]
fn discovers_high_numbered_event_nodes() {
    let sandbox = TestSandbox::new("discovery_high_event");
    materialize_sysfs_event_entries(&sandbox, "discovery_high_events");

    assert_eq!(enumerate_event_indices(sandbox.root()), vec![3, 128]);
}
