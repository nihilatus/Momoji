use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

pub(crate) fn sysfs_key_cap_has_keyboard(cap: &str) -> bool {
    let Some(last) = cap.split_whitespace().last() else {
        return false;
    };
    let Ok(low) = u64::from_str_radix(last, 16) else {
        return false;
    };
    // KEY_Q (16), KEY_ENTER (28), KEY_A (30): 皆 < 32，相容 32/64-bit 核心
    const MASK: u64 = (1 << 16) | (1 << 28) | (1 << 30);
    (low & MASK) == MASK
}

pub(crate) fn has_evdev_keyboard() -> bool {
    for idx in 3..24 {
        let dev_path = format!("/dev/input/event{}", idx);
        if !Path::new(&dev_path).exists() {
            continue;
        }
        let base = format!("/sys/class/input/event{}", idx);
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        if !uhid {
            continue;
        }
        let ev_path = format!("{}/device/capabilities/ev", base);
        let ev_cap = fs::read_to_string(&ev_path).unwrap_or_default();
        if let Some(last) = ev_cap.split_whitespace().last() {
            if let Ok(mask) = u64::from_str_radix(last, 16) {
                if (mask & (1 << 1)) != 0 {
                    return true;
                }
            }
        }
        let cap_path = format!("/sys/class/input/event{}/device/capabilities/key", idx);
        if let Ok(cap) = fs::read_to_string(&cap_path) {
            if sysfs_key_cap_has_keyboard(&cap) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn wait_evdev_keyboard(total: Duration, cancel: Option<&AtomicBool>) -> bool {
    let step = Duration::from_millis(300);
    let mut waited = Duration::ZERO;
    loop {
        if has_evdev_keyboard() {
            return true;
        }
        if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            return false;
        }
        if waited >= total {
            return false;
        }
        thread::sleep(step);
        waited += step;
    }
}

pub(crate) fn log_input_devices(tag: &str) {
    let mut items = Vec::new();
    for idx in 0..24 {
        let base = format!("/sys/class/input/event{}", idx);
        if !Path::new(&base).exists() {
            continue;
        }
        let name = fs::read_to_string(format!("{}/device/name", base))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "?".to_string());
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        let key_cap =
            fs::read_to_string(format!("{}/device/capabilities/key", base)).unwrap_or_default();
        let is_kbd = sysfs_key_cap_has_keyboard(&key_cap);
        items.push(format!(
            "event{}({},uhid={},kbd={})",
            idx, name, uhid as u8, is_kbd as u8
        ));
    }
    eprintln!("[bt-mtk] {} inputs: [{}]", tag, items.join(", "));
}
