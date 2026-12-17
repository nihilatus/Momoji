mod discovery;
mod evdev;
mod keyboard;
mod sysfs;
mod touch;
mod watcher;

use crate::ime::HardwareKeyStroke;

#[allow(unused_imports)] // public re-export surface for other modules and tests
pub use discovery::{
    discover_input_devices, find_existing_keyboard, find_existing_uhid_keyboard,
    print_input_probe_report, DiscoveredInput,
};
#[allow(unused_imports)] // public re-export surface for other modules and tests
pub use evdev::{parse_input_event_16, parse_input_event_24, RawEvdevEvent};
#[allow(unused_imports)] // public re-export surface for other modules and tests
pub use keyboard::{linux_keycode_to_ime, KeyboardStateMachine};
pub use sysfs::SysfsKeyboardNode;
pub(crate) use sysfs::{describe_sysfs_input_devices, has_uhid_keyboard, uhid_keyboard_nodes};
pub use touch::{TouchCalibration, TouchStateMachine};
#[allow(unused_imports)] // public re-export surface for other modules and tests
pub use watcher::{spawn_input_watchers, PowerKeyStateMachine};

pub(super) const EV_SYN: u16 = 0x00;
pub(super) const EV_KEY: u16 = 0x01;
pub(super) const EV_ABS: u16 = 0x03;

pub(super) const SYN_REPORT: u16 = 0x00;
pub(super) const KEY_ENTER: usize = 28;
pub(super) const KEY_A: usize = 30;
pub(super) const KEY_Z: usize = 44;
pub(super) const KEY_SPACE: usize = 57;
pub(super) const REQUIRED_KEYBOARD_KEYS: [usize; 4] = [KEY_A, KEY_Z, KEY_SPACE, KEY_ENTER];
pub(super) const KEY_POWER: u16 = 116;
pub(super) const KEY_SLEEP: u16 = 142;
pub(super) const BTN_TOUCH: u16 = 330;

pub(super) const ABS_X: u16 = 0x00;
pub(super) const ABS_Y: u16 = 0x01;
pub(super) const ABS_MT_SLOT: u16 = 0x2F;
pub(super) const ABS_MT_POSITION_X: u16 = 0x35;
pub(super) const ABS_MT_POSITION_Y: u16 = 0x36;
pub(super) const ABS_MT_TRACKING_ID: u16 = 0x39;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    TouchTap {
        x: u16,
        y: u16,
    },
    PowerKey,
    KeyStroke(HardwareKeyStroke),
    KeyboardLifecycleChanged {
        active_name: Option<String>,
        lifecycle: KeyboardLifecycle,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardLifecycle {
    ReaderAttached,
    InputObserved,
    Disconnected,
}
