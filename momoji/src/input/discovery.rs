use super::evdev::{get_abs_range, probe_caps, stat_evdev_rdev};
use super::{TouchCalibration, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_X, ABS_Y};
use crate::bluetooth::evdev_probe::{enumerate_event_indices, input_caps_have_keyboard};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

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

pub(super) fn read_sysfs_target(idx: usize) -> Option<String> {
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

fn sysfs_probe_keyboard(idx: usize) -> bool {
    sysfs_probe_keyboard_in(Path::new("/sys/class/input"), idx)
}

fn sysfs_probe_keyboard_in(class_input: &Path, idx: usize) -> bool {
    let capabilities = class_input
        .join(format!("event{idx}"))
        .join("device/capabilities");
    let ev_cap = fs::read_to_string(capabilities.join("ev")).unwrap_or_default();
    let key_cap = fs::read_to_string(capabilities.join("key")).unwrap_or_default();
    input_caps_have_keyboard(&ev_cap, &key_cap)
}

pub fn discover_input_devices(screen_w: u16, screen_h: u16) -> Vec<DiscoveredInput> {
    let mut results = Vec::new();
    let custom_touch = env::var("MOMOJI_TOUCH_DEV").ok().map(PathBuf::from);

    for idx in enumerate_event_indices(Path::new("/sys")) {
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
        if !has_keyboard && !has_touch && (!has_power || is_uhid) && sysfs_probe_keyboard(idx) {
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
#[allow(dead_code)]
pub fn find_existing_uhid_keyboard(screen_w: u16, screen_h: u16) -> Option<String> {
    discover_input_devices(screen_w, screen_h)
        .into_iter()
        .find(|d| d.is_uhid && d.has_keyboard)
        .map(|d| d.name)
}

pub fn find_existing_keyboard(screen_w: u16, screen_h: u16) -> Option<(String, bool)> {
    let devices = discover_input_devices(screen_w, screen_h);
    devices
        .iter()
        .find(|device| device.is_uhid && device.has_keyboard)
        .or_else(|| devices.iter().find(|device| device.has_keyboard))
        .map(|device| (device.name.clone(), device.is_uhid))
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

fn probe_device(
    path: &Path,
    screen_w: u16,
    screen_h: u16,
) -> (bool, bool, bool, Option<TouchCalibration>) {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return (false, false, false, None),
    };
    let Some(caps) = probe_caps(&file) else {
        return (false, false, false, None);
    };

    let cal = if caps.has_touch {
        let default_x = (0i32, screen_w.saturating_sub(1) as i32);
        let default_y = (0i32, screen_h.saturating_sub(1) as i32);
        let (min_x, max_x) = get_abs_range(&file, ABS_MT_POSITION_X)
            .or_else(|| get_abs_range(&file, ABS_X))
            .unwrap_or(default_x);
        let (min_y, max_y) = get_abs_range(&file, ABS_MT_POSITION_Y)
            .or_else(|| get_abs_range(&file, ABS_Y))
            .unwrap_or(default_y);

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
            swap_xy: env_bool("MOMOJI_TOUCH_SWAP_XY").unwrap_or(auto_swap),
            mirror_x: env_bool("MOMOJI_TOUCH_MIRROR_X").unwrap_or(default_mirror_x),
            mirror_y: env_bool("MOMOJI_TOUCH_MIRROR_Y").unwrap_or(false),
        })
    } else {
        None
    };

    (caps.has_touch, caps.has_power, caps.has_keyboard, cal)
}

fn env_bool(key: &str) -> Option<bool> {
    let val = env::var(key).ok()?;
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::sysfs_probe_keyboard_in;
    use crate::bluetooth::evdev_probe::enumerate_event_indices;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_input_class(label: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("momoji-input-{label}-{nonce}/class/input"))
    }

    #[test]
    fn uhid_mouse_with_ev_key_is_not_a_keyboard() {
        let class_input = temp_input_class("mouse");
        let capabilities = class_input.join("event128/device/capabilities");
        fs::create_dir_all(&capabilities).unwrap();
        fs::write(capabilities.join("ev"), "2").unwrap();
        fs::write(
            capabilities.join("key"),
            "00180000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000",
        )
        .unwrap();

        assert!(!sysfs_probe_keyboard_in(&class_input, 128));
        let _ = fs::remove_dir_all(class_input.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn discovers_high_numbered_event_nodes() {
        let class_input = temp_input_class("high-event");
        fs::create_dir_all(class_input.join("event128")).unwrap();
        fs::create_dir_all(class_input.join("event3")).unwrap();
        fs::create_dir_all(class_input.join("eventfoo")).unwrap();

        assert_eq!(
            enumerate_event_indices(class_input.parent().unwrap().parent().unwrap()),
            vec![3, 128]
        );
        let _ = fs::remove_dir_all(class_input.parent().unwrap().parent().unwrap());
    }
}
