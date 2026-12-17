use super::{EvdevCaps, EvdevPollResult};
use std::fs::File;
use std::path::Path;

pub(in crate::input) fn probe_caps(_file: &File) -> Option<EvdevCaps> {
    None
}

#[cfg(unix)]
pub(in crate::input) fn get_abs_range(_file: &File, axis: u16) -> Option<(i32, i32)> {
    Some((0, if axis == 53 || axis == 0 { 1071 } else { 1447 }))
}

#[cfg(not(unix))]
pub(in crate::input) fn get_abs_range(_file: &File, _axis: u16) -> Option<(i32, i32)> {
    None
}

pub(in crate::input) fn stat_evdev_rdev(_path: &Path) -> Option<(u32, u32)> {
    None
}

#[cfg(unix)]
pub(in crate::input) fn grab_evdev_device(_file: &File, path: &Path, name: &str) -> bool {
    eprintln!(
        "[input] Exclusive EVIOCGRAB acquired on {} ({})",
        path.display(),
        name
    );
    true
}

#[cfg(not(unix))]
pub(in crate::input) fn grab_evdev_device(_file: &File, _path: &Path, _name: &str) -> bool {
    false
}

pub(in crate::input) fn ungrab_evdev_device(_file: &File) {}

pub(in crate::input) fn poll_evdev_readable(_file: &File, _timeout_ms: i32) -> EvdevPollResult {
    EvdevPollResult::Ready
}

pub(in crate::input) fn read_power_key_pressed(_file: &File) -> Option<bool> {
    None
}
