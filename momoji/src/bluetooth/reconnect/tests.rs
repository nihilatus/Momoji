use super::*;
use std::path::PathBuf;

fn keyboard_node(name: &str, uniq: Option<&str>) -> SysfsKeyboardNode {
    SysfsKeyboardNode {
        name: name.to_string(),
        uniq: uniq.map(str::to_string),
        phys: None,
        sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
    }
}

fn target_state(schedule: RetrySchedule) -> ReconnectState {
    ReconnectState {
        want_mac: Some("AA:BB:CC:DD:EE:FF".into()),
        want_name: Some("Momoji JIS KB".into()),
        retry_schedule: schedule,
        ..ReconnectState::default()
    }
}

#[test]
fn wake_schedule_has_two_finite_retries() {
    let mut st = target_state(RetrySchedule::Wake);
    let now = Instant::now();
    assert_eq!(st.schedule_next(now), Some(Duration::from_secs(2)));
    assert_eq!(st.schedule_next(now), Some(Duration::from_secs(6)));
    assert_eq!(st.schedule_next(now), None);
    assert!(st.next_retry_at.is_none());
    assert_eq!(st.retry_step, 2);
}

#[test]
fn unexpected_disconnect_schedule_has_one_finite_retry() {
    let mut st = target_state(RetrySchedule::Disconnect);
    let now = Instant::now();
    assert_eq!(st.schedule_next(now), Some(Duration::from_secs(5)));
    assert_eq!(st.schedule_next(now), None);
    assert!(st.next_retry_at.is_none());
    assert_eq!(st.retry_step, 1);
}

#[test]
fn live_hid_adoption_overrides_a_stale_saved_mac() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let live = BtDeviceRow {
        mac: "11:22:33:44:55:66".into(),
        name: "Current Keyboard".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    };
    let nodes = [keyboard_node("Current Keyboard", Some("11:22:33:44:55:66"))];
    let adopted = st.adopt_connected_device(std::slice::from_ref(&live), &nodes);

    assert_eq!(adopted, Some(live));
    assert_eq!(st.want_mac.as_deref(), Some("11:22:33:44:55:66"));
    assert_eq!(st.want_name.as_deref(), Some("Current Keyboard"));
    assert!(!st.prefer_live_adoption);
}

#[test]
fn live_hid_adoption_accepts_mtk_reversed_uhid_uniq() {
    let mut st = target_state(RetrySchedule::Wake);
    st.want_name = Some("Stale KB".into());
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let live = BtDeviceRow {
        mac: "D1:01:0C:35:05:72".into(),
        name: "MOBO K2TF83J".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    };
    let nodes = [keyboard_node("MOBO K2TF83J", Some("72:05:35:0C:01:D1"))];

    assert_eq!(
        st.adopt_connected_device(std::slice::from_ref(&live), &nodes),
        Some(live)
    );
    assert_eq!(st.want_mac.as_deref(), Some("D1:01:0C:35:05:72"));
    assert_eq!(st.want_name.as_deref(), Some("MOBO K2TF83J"));
}

#[test]
fn adopts_connected_ble_keyboard_without_hid_candidate_metadata() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let keyboard = BtDeviceRow {
        mac: "11:22:33:44:55:66".into(),
        name: "Pure BLE Keyboard".into(),
        paired: true,
        connected: true,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    };
    let nodes = [keyboard_node(
        "Pure BLE Keyboard",
        Some("11:22:33:44:55:66"),
    )];

    assert_eq!(
        st.adopt_connected_device(std::slice::from_ref(&keyboard), &nodes),
        Some(keyboard)
    );
}

#[test]
fn unconnected_same_name_device_does_not_block_live_keyboard_adoption() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let live = BtDeviceRow {
        mac: "11:22:33:44:55:66".into(),
        name: "Reused BLE Name".into(),
        paired: true,
        connected: true,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    };
    let stale = BtDeviceRow {
        mac: "22:33:44:55:66:77".into(),
        name: "Reused BLE Name".into(),
        paired: true,
        connected: false,
        is_hid_candidate: false,
        is_keyboard_hint: false,
    };
    let nodes = [keyboard_node("Reused BLE Name", None)];

    assert_eq!(
        st.adopt_connected_device(&[live.clone(), stale], &nodes),
        Some(live)
    );
}

#[test]
fn adoption_requires_a_unique_live_paired_hid_if_name_does_not_match() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let devices = ["11:22:33:44:55:66", "22:33:44:55:66:77"]
        .iter()
        .map(|mac| BtDeviceRow {
            mac: (*mac).into(),
            name: "Other Keyboard".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: false,
        })
        .collect::<Vec<_>>();
    let nodes = [keyboard_node("Other Keyboard", None)];

    assert!(st.adopt_connected_device(&devices, &nodes).is_none());
    assert_eq!(st.want_mac.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
    assert!(st.prefer_live_adoption);
}

#[test]
fn generic_hid_peripheral_is_not_adopted_when_keyboard_node_belongs_elsewhere() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let mouse = BtDeviceRow {
        mac: "22:33:44:55:66:77".into(),
        name: "Bluetooth Mouse".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: false,
    };
    let nodes = [keyboard_node("Other Keyboard", Some("11:22:33:44:55:66"))];
    assert!(st.adopt_connected_device(&[mouse], &nodes).is_none());
}

#[test]
fn unique_name_fallback_adopts_when_node_has_no_mac_identity() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let keyboard = BtDeviceRow {
        mac: "11:22:33:44:55:66".into(),
        name: "Fallback Keyboard".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    };
    let nodes = [keyboard_node("Fallback Keyboard", None)];
    let adopted = st.adopt_connected_device(std::slice::from_ref(&keyboard), &nodes);
    assert_eq!(adopted, Some(keyboard));
}

#[test]
fn duplicate_names_and_unrelated_peripherals_do_not_permit_arbitrary_adoption() {
    let mut st = target_state(RetrySchedule::Wake);
    st.prefer_live_adoption = true;
    st.evdev_connected = true;
    let devices = [
        BtDeviceRow {
            mac: "11:22:33:44:55:66".into(),
            name: "Twin Keyboard".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "22:33:44:55:66:77".into(),
            name: "Twin Keyboard".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: false,
        },
        BtDeviceRow {
            mac: "33:44:55:66:77:88".into(),
            name: "Bluetooth Mouse".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: false,
        },
    ];
    let nodes = [keyboard_node("Twin Keyboard", None)];
    assert!(st.adopt_connected_device(&devices, &nodes).is_none());
}

#[test]
fn connected_mouse_cannot_be_adopted_as_keyboard() {
    let mut st = target_state(RetrySchedule::Wake);
    st.allow_adopt = true;
    st.evdev_connected = true;
    let mouse = BtDeviceRow {
        mac: "22:33:44:55:66:77".into(),
        name: "Bluetooth Mouse".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: false,
    };
    let nodes = [];
    assert!(st.adopt_connected_device(&[mouse], &nodes).is_none());
}

#[test]
fn clearing_target_stops_future_retries() {
    let mut st = target_state(RetrySchedule::Wake);
    st.clear_target();
    assert!(st.want_mac.is_none());
    assert!(st.want_name.is_none());
    assert!(!st.allow_adopt);
    assert!(!st.prefer_live_adoption);
    assert!(st.next_retry_at.is_none());
    assert_eq!(st.retry_step, 0);
    assert_eq!(st.schedule_next(Instant::now()), None);
}
