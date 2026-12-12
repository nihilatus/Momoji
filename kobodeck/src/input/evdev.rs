#[cfg(unix)]
use std::ffi::CString;
use std::fs::File;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::Path;
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
extern "C" {
    fn kdp_evdev_probe_caps(
        fd: i32,
        has_mt_touch: *mut i32,
        has_power_key: *mut i32,
        has_keyboard: *mut i32,
    ) -> i32;
    fn kdp_evdev_get_abs_range(fd: i32, axis: i32, out_min: *mut i32, out_max: *mut i32) -> i32;
    fn kdp_evdev_grab(fd: i32, grab: i32) -> i32;
    fn kdp_evdev_read_power_key_state(fd: i32) -> i32;
    fn kdp_evdev_stat_rdev(
        path: *const std::ffi::c_char,
        out_major: *mut u32,
        out_minor: *mut u32,
    ) -> i32;
    fn kdp_evdev_poll_read(fd: i32, timeout_ms: i32, out_revents: *mut i32) -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvdevEvent {
    pub ev_type: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EvdevCaps {
    pub has_touch: bool,
    pub has_power: bool,
    pub has_keyboard: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EvdevPollResult {
    Ready,
    Timeout,
    Hangup(i32),
}

pub fn parse_input_event_16(buf: &[u8; 16]) -> RawEvdevEvent {
    RawEvdevEvent {
        ev_type: u16::from_le_bytes([buf[8], buf[9]]),
        code: u16::from_le_bytes([buf[10], buf[11]]),
        value: i32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
    }
}

pub fn parse_input_event_24(buf: &[u8; 24]) -> RawEvdevEvent {
    RawEvdevEvent {
        ev_type: u16::from_le_bytes([buf[16], buf[17]]),
        code: u16::from_le_bytes([buf[18], buf[19]]),
        value: i32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
    }
}

pub(super) fn read_next_evdev_event(file: &mut File) -> std::io::Result<RawEvdevEvent> {
    if cfg!(target_pointer_width = "32") {
        let mut buf = [0u8; 16];
        file.read_exact(&mut buf)?;
        Ok(parse_input_event_16(&buf))
    } else {
        let mut buf = [0u8; 24];
        file.read_exact(&mut buf)?;
        Ok(parse_input_event_24(&buf))
    }
}

#[cfg(unix)]
pub(super) fn probe_caps(file: &File) -> Option<EvdevCaps> {
    let mut mt = 0i32;
    let mut pwr = 0i32;
    let mut kbd = 0i32;
    let rc = unsafe { kdp_evdev_probe_caps(file.as_raw_fd(), &mut mt, &mut pwr, &mut kbd) };
    if rc < 0 {
        return None;
    }
    Some(EvdevCaps {
        has_touch: mt != 0,
        has_power: pwr != 0,
        has_keyboard: kbd != 0,
    })
}

#[cfg(not(unix))]
pub(super) fn probe_caps(_file: &File) -> Option<EvdevCaps> {
    None
}

#[cfg(unix)]
pub(super) fn get_abs_range(file: &File, axis: u16) -> Option<(i32, i32)> {
    let mut min_v = 0i32;
    let mut max_v = 0i32;
    let rc = unsafe { kdp_evdev_get_abs_range(file.as_raw_fd(), axis as i32, &mut min_v, &mut max_v) };
    if rc < 0 {
        None
    } else {
        Some((min_v, max_v))
    }
}

#[cfg(not(unix))]
pub(super) fn get_abs_range(_file: &File, _axis: u16) -> Option<(i32, i32)> {
    None
}

#[cfg(unix)]
pub(super) fn stat_evdev_rdev(path: &Path) -> Option<(u32, u32)> {
    let c_path = CString::new(path.to_str()?).ok()?;
    let mut major = 0u32;
    let mut minor = 0u32;
    let rc = unsafe { kdp_evdev_stat_rdev(c_path.as_ptr(), &mut major, &mut minor) };
    if rc == 0 {
        Some((major, minor))
    } else {
        None
    }
}

#[cfg(not(unix))]
pub(super) fn stat_evdev_rdev(_path: &Path) -> Option<(u32, u32)> {
    None
}

#[cfg(unix)]
pub(super) fn grab_evdev_device(file: &File, path: &Path, name: &str) -> bool {
    let rc = unsafe { kdp_evdev_grab(file.as_raw_fd(), 1) };
    if rc == 0 {
        eprintln!(
            "[input] Exclusive EVIOCGRAB acquired on {} ({})",
            path.display(),
            name
        );
        return true;
    }
    let err = std::io::Error::last_os_error();
    // On fast hotplug replacement, the previous reader may still be releasing its fd; retry once on EBUSY (16).
    if err.raw_os_error() == Some(16) {
        thread::sleep(Duration::from_millis(100));
        if unsafe { kdp_evdev_grab(file.as_raw_fd(), 1) } == 0 {
            eprintln!(
                "[input] Exclusive EVIOCGRAB acquired on retry for {} ({})",
                path.display(),
                name
            );
            return true;
        }
    }
    let final_err = std::io::Error::last_os_error();
    eprintln!(
        "[input] Warning: EVIOCGRAB failed (rc={}, err={:?}) on {} ({})",
        rc,
        final_err.raw_os_error(),
        path.display(),
        name
    );
    false
}

#[cfg(not(unix))]
pub(super) fn grab_evdev_device(_file: &File, _path: &Path, _name: &str) -> bool {
    false
}

#[cfg(unix)]
pub(super) fn ungrab_evdev_device(file: &File) {
    let _ = unsafe { kdp_evdev_grab(file.as_raw_fd(), 0) };
}

#[cfg(not(unix))]
pub(super) fn ungrab_evdev_device(_file: &File) {}

#[cfg(unix)]
pub(super) fn poll_evdev_readable(file: &File, timeout_ms: i32) -> EvdevPollResult {
    let mut revents = 0i32;
    let rc = unsafe { kdp_evdev_poll_read(file.as_raw_fd(), timeout_ms, &mut revents) };
    match rc {
        1 => EvdevPollResult::Ready,
        0 => EvdevPollResult::Timeout,
        _ => EvdevPollResult::Hangup(revents),
    }
}

#[cfg(not(unix))]
pub(super) fn poll_evdev_readable(_file: &File, _timeout_ms: i32) -> EvdevPollResult {
    EvdevPollResult::Ready
}

#[cfg(unix)]
pub(super) fn read_power_key_pressed(file: &File) -> Option<bool> {
    let state = unsafe { kdp_evdev_read_power_key_state(file.as_raw_fd()) };
    if state < 0 {
        None
    } else {
        Some(state != 0)
    }
}

#[cfg(not(unix))]
pub(super) fn read_power_key_pressed(_file: &File) -> Option<bool> {
    None
}
