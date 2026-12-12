use crate::ime::{HardwareKeyStroke, KeyCode};
use std::collections::HashMap;
use std::env;
#[cfg(unix)]
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::io::AsRawFd;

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

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;

const SYN_REPORT: u16 = 0x00;
const KEY_POWER: u16 = 116;
const KEY_SLEEP: u16 = 142;
const BTN_TOUCH: u16 = 330;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2F;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

const TAP_DEBOUNCE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    TouchTap { x: u16, y: u16 },
    PowerKey,
    KeyStroke(HardwareKeyStroke),
    KeyboardStateChanged { active_name: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvdevEvent {
    pub ev_type: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchCalibration {
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub screen_w: u16,
    pub screen_h: u16,
    pub swap_xy: bool,
    pub mirror_x: bool,
    pub mirror_y: bool,
}

impl TouchCalibration {
    pub fn map_to_screen(&self, raw_x: i32, raw_y: i32) -> (u16, u16) {
        let (sx_raw, sx_min, sx_max, sy_raw, sy_min, sy_max) = if self.swap_xy {
            (raw_y, self.min_y, self.max_y, raw_x, self.min_x, self.max_x)
        } else {
            (raw_x, self.min_x, self.max_x, raw_y, self.min_y, self.max_y)
        };

        let mut nx = scale_axis(sx_raw, sx_min, sx_max, self.screen_w);
        let mut ny = scale_axis(sy_raw, sy_min, sy_max, self.screen_h);

        if self.mirror_x {
            nx = self.screen_w.saturating_sub(1).saturating_sub(nx);
        }
        if self.mirror_y {
            ny = self.screen_h.saturating_sub(1).saturating_sub(ny);
        }
        (nx, ny)
    }
}

fn scale_axis(val: i32, min_v: i32, max_v: i32, target_size: u16) -> u16 {
    if target_size <= 1 {
        return 0;
    }
    let span = (max_v - min_v) as i64;
    if span <= 0 {
        return (val.clamp(0, (target_size - 1) as i32)) as u16;
    }
    let clamped = (val.clamp(min_v, max_v) - min_v) as i64;
    let max_out = (target_size - 1) as i64;
    ((clamped * max_out + span / 2) / span).clamp(0, max_out) as u16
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

/// Stateful Linux evdev Multi-Touch (Protocol A & B) tap recognizer.
pub struct TouchStateMachine {
    cal: TouchCalibration,
    active_slot: i32,
    touching: bool,
    has_coords: bool,
    raw_x: i32,
    raw_y: i32,
    saw_release_in_frame: bool,
    last_tap_at: Option<Instant>,
}

impl TouchStateMachine {
    pub fn new(cal: TouchCalibration) -> Self {
        Self {
            cal,
            active_slot: 0,
            touching: false,
            has_coords: false,
            raw_x: 0,
            raw_y: 0,
            saw_release_in_frame: false,
            last_tap_at: None,
        }
    }

    pub fn feed(&mut self, ev: RawEvdevEvent, now: Instant) -> Option<(u16, u16)> {
        match ev.ev_type {
            EV_ABS => match ev.code {
                ABS_MT_SLOT => self.active_slot = ev.value,
                ABS_MT_TRACKING_ID => {
                    if self.active_slot == 0 {
                        if ev.value < 0 {
                            if self.touching {
                                self.touching = false;
                                self.saw_release_in_frame = true;
                            }
                        } else {
                            self.touching = true;
                        }
                    }
                }
                ABS_MT_POSITION_X | ABS_X => {
                    if self.active_slot == 0 {
                        self.raw_x = ev.value;
                        self.has_coords = true;
                        self.touching = true;
                    }
                }
                ABS_MT_POSITION_Y | ABS_Y => {
                    if self.active_slot == 0 {
                        self.raw_y = ev.value;
                        self.has_coords = true;
                        self.touching = true;
                    }
                }
                _ => {}
            },
            EV_KEY if ev.code == BTN_TOUCH => {
                if ev.value == 1 {
                    self.touching = true;
                } else if ev.value == 0 && self.touching {
                    self.touching = false;
                    self.saw_release_in_frame = true;
                }
            }
            EV_SYN if ev.code == SYN_REPORT => {
                if self.saw_release_in_frame && self.has_coords {
                    self.saw_release_in_frame = false;
                    let debounced = self
                        .last_tap_at
                        .map(|t| now.duration_since(t) < TAP_DEBOUNCE)
                        .unwrap_or(false);
                    if !debounced {
                        self.last_tap_at = Some(now);
                        return Some(self.cal.map_to_screen(self.raw_x, self.raw_y));
                    }
                }
            }
            _ => {}
        }
        None
    }
}

pub struct PowerKeyStateMachine {
    pressed: bool,
}

impl PowerKeyStateMachine {
    pub fn new() -> Self {
        Self { pressed: false }
    }

    pub fn feed(&mut self, ev: RawEvdevEvent) -> bool {
        if ev.ev_type == EV_KEY && (ev.code == KEY_POWER || ev.code == KEY_SLEEP) {
            if ev.value == 1 {
                self.pressed = true;
            } else if ev.value == 0 && self.pressed {
                self.pressed = false;
                return true;
            }
        }
        false
    }
}

/// Stateful Linux evdev keyboard decoder tracking Shift/Ctrl/Alt/CapsLock modifiers
/// and mapping standard ANSI/JIS/Mac-JIS Linux keycodes to `HardwareKeyStroke`.
#[derive(Default)]
pub struct KeyboardStateMachine {
    left_shift: bool,
    right_shift: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    caps_lock: bool,
}

impl KeyboardStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, ev: RawEvdevEvent) -> Option<HardwareKeyStroke> {
        if ev.ev_type != EV_KEY {
            return None;
        }
        let pressed = ev.value != 0; // 1 = down, 2 = repeat, 0 = up
        match ev.code {
            42 => {
                self.left_shift = pressed;
                return None;
            }
            54 => {
                self.right_shift = pressed;
                return None;
            }
            29 => {
                self.left_ctrl = pressed;
                return None;
            }
            97 => {
                self.right_ctrl = pressed;
                return None;
            }
            56 => {
                self.left_alt = pressed;
                return None;
            }
            100 => {
                self.right_alt = pressed;
                return None;
            }
            58 => {
                if ev.value == 1 {
                    self.caps_lock = !self.caps_lock;
                }
                return None;
            }
            _ => {}
        }

        if !pressed {
            return None;
        }

        let key = linux_keycode_to_ime(ev.code)?;
        let is_letter = matches!(
            key,
            KeyCode::A
                | KeyCode::B
                | KeyCode::C
                | KeyCode::D
                | KeyCode::E
                | KeyCode::F
                | KeyCode::G
                | KeyCode::H
                | KeyCode::I
                | KeyCode::J
                | KeyCode::K
                | KeyCode::L
                | KeyCode::M
                | KeyCode::N
                | KeyCode::O
                | KeyCode::P
                | KeyCode::Q
                | KeyCode::R
                | KeyCode::S
                | KeyCode::T
                | KeyCode::U
                | KeyCode::V
                | KeyCode::W
                | KeyCode::X
                | KeyCode::Y
                | KeyCode::Z
        );
        let base_shift = self.left_shift || self.right_shift;
        let shift = if is_letter {
            base_shift ^ self.caps_lock
        } else {
            base_shift
        };
        Some(HardwareKeyStroke::with_mods(
            key,
            shift,
            self.left_ctrl || self.right_ctrl,
            self.left_alt || self.right_alt,
        ))
    }
}

/// Maps Linux `<linux/input-event-codes.h>` keycodes to `KeyCode`.
pub fn linux_keycode_to_ime(code: u16) -> Option<KeyCode> {
    Some(match code {
        1 => KeyCode::Escape,
        2 => KeyCode::Num1,
        3 => KeyCode::Num2,
        4 => KeyCode::Num3,
        5 => KeyCode::Num4,
        6 => KeyCode::Num5,
        7 => KeyCode::Num6,
        8 => KeyCode::Num7,
        9 => KeyCode::Num8,
        10 => KeyCode::Num9,
        11 => KeyCode::Num0,
        12 => KeyCode::Minus,
        13 => KeyCode::Equals,
        14 => KeyCode::Backspace,
        15 => KeyCode::Tab,
        16 => KeyCode::Q,
        17 => KeyCode::W,
        18 => KeyCode::E,
        19 => KeyCode::R,
        20 => KeyCode::T,
        21 => KeyCode::Y,
        22 => KeyCode::U,
        23 => KeyCode::I,
        24 => KeyCode::O,
        25 => KeyCode::P,
        26 => KeyCode::LeftBracket,
        27 => KeyCode::RightBracket,
        28 | 96 => KeyCode::Enter, // KEY_ENTER | KEY_KPENTER
        30 => KeyCode::A,
        31 => KeyCode::S,
        32 => KeyCode::D,
        33 => KeyCode::F,
        34 => KeyCode::G,
        35 => KeyCode::H,
        36 => KeyCode::J,
        37 => KeyCode::K,
        38 => KeyCode::L,
        39 => KeyCode::Semicolon,
        40 => KeyCode::Apostrophe,
        41 => KeyCode::Grave,
        43 => KeyCode::Backslash,
        44 => KeyCode::Z,
        45 => KeyCode::X,
        46 => KeyCode::C,
        47 => KeyCode::V,
        48 => KeyCode::B,
        49 => KeyCode::N,
        50 => KeyCode::M,
        51 => KeyCode::Comma,
        52 => KeyCode::Period,
        53 => KeyCode::Slash,
        57 => KeyCode::Space,
        64 => KeyCode::F6,
        65 => KeyCode::F7,
        66 => KeyCode::F8,
        67 => KeyCode::F9,
        68 => KeyCode::F10,
        85 => KeyCode::ZenkakuHankaku,   // KEY_ZENKAKUHANKAKU
        89 => KeyCode::Ro,               // KEY_RO
        92 => KeyCode::Henkan,           // KEY_HENKAN
        93 => KeyCode::KatakanaHiragana, // KEY_KATAKANAHIRAGANA
        94 => KeyCode::Muhenkan,         // KEY_MUHENKAN
        102 => KeyCode::Home,
        103 => KeyCode::Up,
        104 => KeyCode::PageUp,
        105 => KeyCode::Left,
        106 => KeyCode::Right,
        107 => KeyCode::End,
        108 => KeyCode::Down,
        109 => KeyCode::PageDown,
        111 => KeyCode::ForwardDelete,
        122 => KeyCode::Kana, // KEY_HANGEUL (Mac JIS かな)
        123 => KeyCode::Eisu, // KEY_HANJA (Mac JIS 英数)
        124 => KeyCode::Yen,  // KEY_YEN
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct DiscoveredInput {
    pub idx: usize,
    pub path: PathBuf,
    pub name: String,
    pub sysfs_target: String,
    pub is_uhid: bool,
    pub has_touch: bool,
    pub has_power: bool,
    pub has_keyboard: bool,
    pub calibration: Option<TouchCalibration>,
}

#[cfg(unix)]
fn stat_evdev_rdev(path: &Path) -> Option<(u32, u32)> {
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
fn stat_evdev_rdev(_path: &Path) -> Option<(u32, u32)> {
    None
}

fn read_sysfs_target(idx: usize) -> Option<String> {
    let sys_link = format!("/sys/class/input/event{}", idx);
    if !Path::new(&sys_link).exists() {
        return None;
    }
    Some(
        fs::read_link(&sys_link)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| format!("event{}", idx)),
    )
}

fn ensure_event_dev_node(idx: usize, dev_path: &Path) {
    let dev_num_path = format!("/sys/class/input/event{}/dev", idx);
    let Ok(dev_str) = fs::read_to_string(&dev_num_path) else {
        return;
    };
    let mut parts = dev_str.trim().split(':');
    let (Some(major_str), Some(minor_str)) = (parts.next(), parts.next()) else {
        return;
    };
    let (Ok(exp_major), Ok(exp_minor)) = (major_str.parse::<u32>(), minor_str.parse::<u32>())
    else {
        return;
    };

    if dev_path.exists() {
        if let Some((cur_major, cur_minor)) = stat_evdev_rdev(dev_path) {
            if cur_major == exp_major && cur_minor == exp_minor {
                return;
            }
            eprintln!(
                "[input] Stale node {} ({}:{} != {}:{}), recreating via mknod",
                dev_path.display(),
                cur_major,
                cur_minor,
                exp_major,
                exp_minor
            );
        } else {
            eprintln!(
                "[input] Invalid node {} (not char dev for {}:{}), recreating via mknod",
                dev_path.display(),
                exp_major,
                exp_minor
            );
        }
        let _ = fs::remove_file(dev_path);
    }

    let Some(path_str) = dev_path.to_str() else {
        return;
    };
    let _ = fs::create_dir_all("/dev/input");
    let status = Command::new("mknod")
        .args([path_str, "c", major_str, minor_str])
        .status();
    eprintln!(
        "[input] Auto-mknod {} ({}:{}) -> {:?}",
        path_str,
        major_str,
        minor_str,
        status.map(|s| s.success())
    );
}

fn sysfs_probe_keyboard(idx: usize, is_uhid: bool) -> bool {
    let ev_path = format!("/sys/class/input/event{}/device/capabilities/ev", idx);
    let has_ev_key = fs::read_to_string(&ev_path)
        .ok()
        .and_then(|s| s.split_whitespace().last().map(|w| w.to_string()))
        .and_then(|w| u64::from_str_radix(&w, 16).ok())
        .map(|v| (v & (1 << EV_KEY)) != 0)
        .unwrap_or(false);
    if is_uhid && has_ev_key {
        return true;
    }
    let cap_path = format!("/sys/class/input/event{}/device/capabilities/key", idx);
    let Ok(cap) = fs::read_to_string(&cap_path) else {
        return false;
    };
    let Some(last) = cap.split_whitespace().last() else {
        return false;
    };
    let Ok(low) = u64::from_str_radix(last, 16) else {
        return false;
    };
    const MASK: u64 = (1 << 16) | (1 << 28) | (1 << 30);
    (low & MASK) == MASK
}

pub fn discover_input_devices(screen_w: u16, screen_h: u16) -> Vec<DiscoveredInput> {
    let mut results = Vec::new();
    let custom_touch = env::var("KOBODECK_TOUCH_DEV").ok().map(PathBuf::from);

    for idx in 0..24 {
        let Some(sysfs_target) = read_sysfs_target(idx) else {
            continue;
        };
        let dev_path = PathBuf::from(format!("/dev/input/event{}", idx));
        ensure_event_dev_node(idx, &dev_path);
        if !dev_path.exists() {
            continue;
        }
        let is_uhid = sysfs_target.contains("uhid");
        let name = fs::read_to_string(format!("/sys/class/input/event{}/device/name", idx))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| format!("event{}", idx));

        let (mut has_touch, has_power, mut has_keyboard, calibration) =
            probe_device(&dev_path, screen_w, screen_h);
        if let Some(ref forced) = custom_touch {
            if forced == &dev_path {
                has_touch = true;
            }
        }
        if !has_keyboard
            && !has_touch
            && (!has_power || is_uhid)
            && sysfs_probe_keyboard(idx, is_uhid)
        {
            eprintln!(
                "[input] sysfs keyboard fallback matched {} ({}, uhid={})",
                dev_path.display(),
                name,
                is_uhid
            );
            has_keyboard = true;
        }

        if has_touch || has_power || has_keyboard {
            results.push(DiscoveredInput {
                idx,
                path: dev_path,
                name,
                sysfs_target,
                is_uhid,
                has_touch,
                has_power,
                has_keyboard,
                calibration,
            });
        }
    }

    results
}

/// Checks whether a Bluetooth (`uhid`) keyboard is already attached in sysfs/evdev.
/// Used at startup and wake-from-sleep to take over an existing connection without
/// disrupting the MTK Bluetooth stack via `AutoReconnect`.
pub fn find_existing_uhid_keyboard(screen_w: u16, screen_h: u16) -> Option<String> {
    discover_input_devices(screen_w, screen_h)
        .into_iter()
        .find(|d| d.is_uhid && d.has_keyboard)
        .map(|d| d.name)
}


pub fn print_input_probe_report(screen_w: u16, screen_h: u16) {
    let devices = discover_input_devices(screen_w, screen_h);
    if devices.is_empty() {
        println!("IN: none");
        return;
    }
    for d in devices {
        if let Some(c) = d.calibration {
            println!(
                "{} ({}) T={} P={} K={} uhid={} x={}..{} y={}..{} sw={} mx={}",
                d.path.display(),
                d.name,
                d.has_touch as u8,
                d.has_power as u8,
                d.has_keyboard as u8,
                d.is_uhid as u8,
                c.min_x,
                c.max_x,
                c.min_y,
                c.max_y,
                c.swap_xy as u8,
                c.mirror_x as u8
            );
        } else {
            println!(
                "{} ({}) T={} P={} K={} uhid={}",
                d.path.display(),
                d.name,
                d.has_touch as u8,
                d.has_power as u8,
                d.has_keyboard as u8,
                d.is_uhid as u8
            );
        }
    }
}

#[cfg(unix)]
fn probe_device(
    path: &Path,
    screen_w: u16,
    screen_h: u16,
) -> (bool, bool, bool, Option<TouchCalibration>) {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return (false, false, false, None),
    };
    let fd = file.as_raw_fd();
    let mut mt = 0i32;
    let mut pwr = 0i32;
    let mut kbd = 0i32;
    let rc = unsafe { kdp_evdev_probe_caps(fd, &mut mt, &mut pwr, &mut kbd) };
    if rc < 0 {
        return (false, false, false, None);
    }

    let cal = if mt != 0 {
        let mut min_x = 0i32;
        let mut max_x = (screen_w.saturating_sub(1)) as i32;
        let mut min_y = 0i32;
        let mut max_y = (screen_h.saturating_sub(1)) as i32;

        unsafe {
            if kdp_evdev_get_abs_range(fd, ABS_MT_POSITION_X as i32, &mut min_x, &mut max_x) < 0 {
                let _ = kdp_evdev_get_abs_range(fd, ABS_X as i32, &mut min_x, &mut max_x);
            }
            if kdp_evdev_get_abs_range(fd, ABS_MT_POSITION_Y as i32, &mut min_y, &mut max_y) < 0 {
                let _ = kdp_evdev_get_abs_range(fd, ABS_Y as i32, &mut min_y, &mut max_y);
            }
        }

        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        let auto_swap = span_x > 0 && span_y > 0 && ((span_x > span_y) != (screen_w > screen_h));
        let default_mirror_x = auto_swap;

        Some(TouchCalibration {
            min_x,
            max_x,
            min_y,
            max_y,
            screen_w,
            screen_h,
            swap_xy: env_bool("KOBODECK_TOUCH_SWAP_XY").unwrap_or(auto_swap),
            mirror_x: env_bool("KOBODECK_TOUCH_MIRROR_X").unwrap_or(default_mirror_x),
            mirror_y: env_bool("KOBODECK_TOUCH_MIRROR_Y").unwrap_or(false),
        })
    } else {
        None
    };

    (mt != 0, pwr != 0, kbd != 0, cal)
}

#[cfg(not(unix))]
fn probe_device(
    _path: &Path,
    _screen_w: u16,
    _screen_h: u16,
) -> (bool, bool, bool, Option<TouchCalibration>) {
    (false, false, false, None)
}

fn env_bool(key: &str) -> Option<bool> {
    let val = env::var(key).ok()?;
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn read_next_evdev_event(file: &mut File) -> std::io::Result<RawEvdevEvent> {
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
fn grab_evdev_device(file: &File, path: &Path, name: &str) -> bool {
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
fn grab_evdev_device(_file: &File, _path: &Path, _name: &str) -> bool {
    false
}

#[cfg(unix)]
fn ungrab_evdev_device(file: &File) {
    let _ = unsafe { kdp_evdev_grab(file.as_raw_fd(), 0) };
}

#[cfg(not(unix))]
fn ungrab_evdev_device(_file: &File) {}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvdevPollResult {
    Ready,
    Timeout,
    Hangup(i32),
}

#[cfg(unix)]
fn poll_evdev_readable(file: &File, timeout_ms: i32) -> EvdevPollResult {
    let mut revents = 0i32;
    let rc = unsafe { kdp_evdev_poll_read(file.as_raw_fd(), timeout_ms, &mut revents) };
    match rc {
        1 => EvdevPollResult::Ready,
        0 => EvdevPollResult::Timeout,
        _ => EvdevPollResult::Hangup(revents),
    }
}

#[cfg(not(unix))]
fn poll_evdev_readable(_file: &File, _timeout_ms: i32) -> EvdevPollResult {
    EvdevPollResult::Ready
}

struct ActiveKeyboardEntry {
    path: PathBuf,
    name: String,
    sysfs_target: String,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct ActiveKeyboardRegistry {
    next_gen: u64,
    entries: Vec<ActiveKeyboardEntry>,
}

impl ActiveKeyboardRegistry {
    /// Returns `true` if `path` should be attached now.
    /// If `path` is already watched with the same `sysfs_target`, returns `false`.
    /// If `path` was replaced by a new kernel instance (`sysfs_target` changed),
    /// cancels and evicts the old watcher so the new one can take over immediately.
    fn prepare_attach(&mut self, path: &Path, sysfs_target: &str) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.path == path) {
            if self.entries[pos].sysfs_target == sysfs_target {
                return false;
            }
            let old = self.entries.remove(pos);
            old.cancel.store(true, Ordering::SeqCst);
            eprintln!(
                "[input] Replacing stale watcher on {} (gen={}, old_target={}, new_target={})",
                path.display(),
                old.generation,
                old.sysfs_target,
                sysfs_target
            );
        }
        true
    }

    fn register(
        &mut self,
        path: PathBuf,
        name: String,
        sysfs_target: String,
        cancel: Arc<AtomicBool>,
    ) -> (u64, Option<String>) {
        self.next_gen = self.next_gen.saturating_add(1);
        let generation = self.next_gen;
        self.entries.push(ActiveKeyboardEntry {
            path,
            name,
            sysfs_target,
            generation,
            cancel,
        });
        (generation, self.primary_name())
    }

    /// Removes the entry only if its generation matches, preventing a late-exiting
    /// old reader thread from clobbering a newly attached keyboard at the same path.
    fn unregister_if_gen(&mut self, path: &Path, generation: u64) -> Option<Option<String>> {
        let before = self.entries.len();
        self.entries
            .retain(|e| !(e.path == path && e.generation == generation));
        if self.entries.len() != before {
            Some(self.primary_name())
        } else {
            None
        }
    }

    fn primary_name(&self) -> Option<String> {
        self.entries.first().map(|e| e.name.clone())
    }
}

#[cfg(unix)]
fn read_power_key_pressed(file: &File) -> Option<bool> {
    let state = unsafe { kdp_evdev_read_power_key_state(file.as_raw_fd()) };
    if state < 0 {
        None
    } else {
        Some(state != 0)
    }
}

#[cfg(not(unix))]
fn read_power_key_pressed(_file: &File) -> Option<bool> {
    None
}

pub fn spawn_input_watchers(
    running: Arc<AtomicBool>,
    screen_w: u16,
    screen_h: u16,
) -> mpsc::Receiver<InputEvent> {
    let (tx, rx) = mpsc::channel();
    let devices = discover_input_devices(screen_w, screen_h);

    // 1. Built-in touchscreen & power button watchers (grabbed synchronously before main loop)
    for dev in devices {
        if dev.is_uhid || dev.has_keyboard || (!dev.has_touch && !dev.has_power) {
            continue;
        }

        let mut file = match File::open(&dev.path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("[input] Failed opening {}: {}", dev.path.display(), e);
                continue;
            }
        };
        let grabbed = grab_evdev_device(&file, &dev.path, &dev.name);

        if !grabbed && dev.has_power && !dev.has_touch {
            eprintln!(
                "[input] Using EVIOCGKEY polling fallback for power key {} ({})",
                dev.path.display(),
                dev.name
            );
            let tx_dev = tx.clone();
            let running_dev = Arc::clone(&running);
            let path = dev.path.clone();
            thread::spawn(move || {
                let mut psm = PowerKeyStateMachine::new();
                let mut prev_pressed = false;
                while running_dev.load(Ordering::Relaxed) {
                    if let Some(pressed) = read_power_key_pressed(&file) {
                        if pressed != prev_pressed {
                            prev_pressed = pressed;
                            let ev = RawEvdevEvent {
                                ev_type: EV_KEY,
                                code: KEY_POWER,
                                value: if pressed { 1 } else { 0 },
                            };
                            if psm.feed(ev) {
                                eprintln!("[input] Power key released on {} (EVIOCGKEY)", path.display());
                                let _ = tx_dev.send(InputEvent::PowerKey);
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(30));
                }
            });
            continue;
        }

        let touch_sm = if dev.has_touch {
            let cal = dev.calibration.unwrap_or(TouchCalibration {
                min_x: 0,
                max_x: (screen_w.saturating_sub(1)) as i32,
                min_y: 0,
                max_y: (screen_h.saturating_sub(1)) as i32,
                screen_w,
                screen_h,
                swap_xy: false,
                mirror_x: false,
                mirror_y: false,
            });
            Some(TouchStateMachine::new(cal))
        } else {
            None
        };

        let power_sm = if dev.has_power {
            Some(PowerKeyStateMachine::new())
        } else {
            None
        };

        let tx_dev = tx.clone();
        let running_dev = Arc::clone(&running);
        thread::spawn(move || {
            let mut touch_sm = touch_sm;
            let mut power_sm = power_sm;
            while let Ok(ev) = read_next_evdev_event(&mut file) {
                if !running_dev.load(Ordering::Relaxed) {
                    continue;
                }
                if let Some(ref mut sm) = touch_sm {
                    if let Some((x, y)) = sm.feed(ev, Instant::now()) {
                        let _ = tx_dev.send(InputEvent::TouchTap { x, y });
                    }
                }
                if let Some(ref mut psm) = power_sm {
                    if psm.feed(ev) {
                        let _ = tx_dev.send(InputEvent::PowerKey);
                    }
                }
            }
        });
    }

    // 2. Dynamic hotplug watcher for Bluetooth (uhid) and USB HID keyboards
    let registry: Arc<Mutex<ActiveKeyboardRegistry>> =
        Arc::new(Mutex::new(ActiveKeyboardRegistry::default()));
    let tx_hotplug = tx.clone();
    let running_hotplug = Arc::clone(&running);
    thread::spawn(move || {
        let mut logged_sysfs: HashMap<usize, String> = HashMap::new();
        while running_hotplug.load(Ordering::Relaxed) {
            for idx in 0..24 {
                match read_sysfs_target(idx) {
                    Some(target) => {
                        let changed = logged_sysfs
                            .get(&idx)
                            .map(|prev| prev != &target)
                            .unwrap_or(true);
                        if changed {
                            let name = fs::read_to_string(format!(
                                "/sys/class/input/event{}/device/name",
                                idx
                            ))
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|_| "?".to_string());
                            let is_uhid = target.contains("uhid");
                            let dev_exists = Path::new(&format!("/dev/input/event{}", idx)).exists();
                            eprintln!(
                                "[input] Sysfs event{} appeared: name=\"{}\" uhid={} dev_exists={} target={}",
                                idx, name, is_uhid as u8, dev_exists as u8, target
                            );
                            logged_sysfs.insert(idx, target);
                        }
                    }
                    None => {
                        if let Some(prev_target) = logged_sysfs.remove(&idx) {
                            eprintln!(
                                "[input] Sysfs event{} vanished (was {})",
                                idx, prev_target
                            );
                        }
                    }
                }
            }

            let found = discover_input_devices(screen_w, screen_h);
            for dev in found {
                if !dev.has_keyboard {
                    continue;
                }
                let should_attach = registry
                    .lock()
                    .map(|mut reg| reg.prepare_attach(&dev.path, &dev.sysfs_target))
                    .unwrap_or(false);
                if !should_attach {
                    continue;
                }

                let mut file = match File::open(&dev.path) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!(
                            "[input] Failed opening keyboard {} ({}): {}",
                            dev.path.display(),
                            dev.name,
                            e
                        );
                        continue;
                    }
                };
                let grabbed = grab_evdev_device(&file, &dev.path, &dev.name);
                let cancel_flag = Arc::new(AtomicBool::new(false));
                let generation = if let Ok(mut reg) = registry.lock() {
                    let (kbd_gen, primary) = reg.register(
                        dev.path.clone(),
                        dev.name.clone(),
                        dev.sysfs_target.clone(),
                        Arc::clone(&cancel_flag),
                    );
                    let _ = tx_hotplug.send(InputEvent::KeyboardStateChanged {
                        active_name: primary,
                    });
                    kbd_gen
                } else {
                    continue;
                };
                eprintln!(
                    "[input] Attached keyboard {} ({}, uhid={}, grabbed={}, gen={})",
                    dev.path.display(),
                    dev.name,
                    dev.is_uhid,
                    grabbed,
                    generation
                );

                let idx_c = dev.idx;
                let path_c = dev.path.clone();
                let name_c = dev.name.clone();
                let target_c = dev.sysfs_target.clone();
                let tx_k = tx_hotplug.clone();
                let run_k = Arc::clone(&running_hotplug);
                let reg_c = Arc::clone(&registry);
                thread::spawn(move || {
                    let mut ksm = KeyboardStateMachine::new();
                    let mut logged_first_key = false;
                    let mut detach_reason = String::from("shutdown");

                    while run_k.load(Ordering::Relaxed) && !cancel_flag.load(Ordering::Relaxed) {
                        match poll_evdev_readable(&file, 350) {
                            EvdevPollResult::Ready => match read_next_evdev_event(&mut file) {
                                Ok(ev) => {
                                    let stroke = ksm.feed(ev);
                                    if !logged_first_key && ev.ev_type == EV_KEY {
                                        logged_first_key = true;
                                        eprintln!(
                                            "[input] First key event on {} ({}, gen={}): code={} val={} mapped={:?}",
                                            path_c.display(),
                                            name_c,
                                            generation,
                                            ev.code,
                                            ev.value,
                                            stroke.as_ref().map(|s| s.key)
                                        );
                                    }
                                    if let Some(stroke) = stroke {
                                        let _ = tx_k.send(InputEvent::KeyStroke(stroke));
                                    }
                                }
                                Err(e) => {
                                    detach_reason = format!(
                                        "read error: {} (os_err={:?})",
                                        e,
                                        e.raw_os_error()
                                    );
                                    break;
                                }
                            },
                            EvdevPollResult::Timeout => {
                                match read_sysfs_target(idx_c) {
                                    Some(ref cur) if cur == &target_c => {}
                                    Some(_) => {
                                        detach_reason = String::from("sysfs target replaced");
                                        break;
                                    }
                                    None => {
                                        detach_reason = String::from("sysfs vanished");
                                        break;
                                    }
                                }
                            }
                            EvdevPollResult::Hangup(revents) => {
                                detach_reason = format!("poll hangup/err (revents=0x{:x})", revents);
                                break;
                            }
                        }
                    }

                    if cancel_flag.load(Ordering::Relaxed) && detach_reason == "shutdown" {
                        detach_reason = String::from("replaced by hotplug");
                    }

                    // Release EVIOCGRAB and close fd BEFORE removing from registry
                    ungrab_evdev_device(&file);
                    drop(file);

                    eprintln!(
                        "[input] Detached keyboard {} ({}, gen={}) reason={}",
                        path_c.display(),
                        name_c,
                        generation,
                        detach_reason
                    );
                    if let Ok(mut reg) = reg_c.lock() {
                        if let Some(primary) = reg.unregister_if_gen(&path_c, generation) {
                            let _ = tx_k.send(InputEvent::KeyboardStateChanged {
                                active_name: primary,
                            });
                        }
                    }
                });
            }
            thread::sleep(Duration::from_millis(400));
        }
    });

    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_state_machine_tracks_modifiers_and_jis_keys() {
        let mut ksm = KeyboardStateMachine::new();
        // Press Left Shift (42) + A (30)
        assert!(ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: 42,
                value: 1,
            })
            .is_none());
        let s = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: 30,
                value: 1,
            })
            .unwrap();
        assert_eq!(s.key, KeyCode::A);
        assert!(s.shift);
        assert!(!s.ctrl);

        // Release Shift, press Henkan (92)
        ksm.feed(RawEvdevEvent {
            ev_type: EV_KEY,
            code: 42,
            value: 0,
        });
        let h = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: 92,
                value: 1,
            })
            .unwrap();
        assert_eq!(h.key, KeyCode::Henkan);
        assert!(!h.shift);
    }

    #[test]
    fn maps_and_scales_touch_coordinates() {
        let swapped_mirrored = TouchCalibration {
            min_x: 0,
            max_x: 1447,
            min_y: 0,
            max_y: 1071,
            screen_w: 1072,
            screen_h: 1448,
            swap_xy: true,
            mirror_x: true,
            mirror_y: false,
        };
        assert_eq!(swapped_mirrored.map_to_screen(0, 0), (1071, 0));
        assert_eq!(swapped_mirrored.map_to_screen(1404, 78), (993, 1404));
    }

    #[test]
    fn active_keyboard_registry_handles_same_path_replacement_without_race() {
        let mut reg = ActiveKeyboardRegistry::default();
        let path = PathBuf::from("/dev/input/event3");

        assert!(reg.prepare_attach(&path, "uhid/0001/input3/event3"));
        let cancel1 = Arc::new(AtomicBool::new(false));
        let (gen1, primary1) = reg.register(
            path.clone(),
            "KoboDeck JIS KB".into(),
            "uhid/0001/input3/event3".into(),
            Arc::clone(&cancel1),
        );
        assert_eq!(gen1, 1);
        assert_eq!(primary1.as_deref(), Some("KoboDeck JIS KB"));

        // Same sysfs_target -> already watching
        assert!(!reg.prepare_attach(&path, "uhid/0001/input3/event3"));
        assert!(!cancel1.load(Ordering::Relaxed));

        // Same /dev/input/event3 replaced by new uhid instance -> cancels gen1 and allows gen2
        assert!(reg.prepare_attach(&path, "uhid/0002/input4/event3"));
        assert!(cancel1.load(Ordering::Relaxed));
        let cancel2 = Arc::new(AtomicBool::new(false));
        let (gen2, primary2) = reg.register(
            path.clone(),
            "KoboDeck JIS KB".into(),
            "uhid/0002/input4/event3".into(),
            Arc::clone(&cancel2),
        );
        assert_eq!(gen2, 2);
        assert_eq!(primary2.as_deref(), Some("KoboDeck JIS KB"));

        // Late exit of gen1 must NOT remove gen2 or emit None
        assert_eq!(reg.unregister_if_gen(&path, gen1), None);
        assert_eq!(reg.primary_name().as_deref(), Some("KoboDeck JIS KB"));

        // Clean exit of gen2 removes it and emits None
        assert_eq!(reg.unregister_if_gen(&path, gen2), Some(None));
        assert_eq!(reg.primary_name(), None);
    }
}
