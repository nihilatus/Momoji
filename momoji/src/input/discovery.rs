use super::evdev::{get_abs_range, probe_caps, stat_evdev_rdev};
use super::sysfs::{
    enumerate_event_indices, read_sysfs_attribute, read_sysfs_target, sysfs_probe_keyboard,
};
use super::{TouchCalibration, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_X, ABS_Y};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct DiscoveredInput {
    pub idx: usize,
    pub path: PathBuf,
    pub name: String,
    pub uniq: Option<String>,
    pub phys: Option<String>,
    pub sysfs_target: String,
    pub is_uhid: bool,
    pub has_touch: bool,
    pub has_power: bool,
    pub has_keyboard: bool,
    pub calibration: Option<TouchCalibration>,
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

fn discover_input_device_name(idx: usize) -> String {
    read_sysfs_attribute(Path::new(&format!(
        "/sys/class/input/event{}/device/name",
        idx
    )))
    .unwrap_or_else(|| format!("event{}", idx))
}

pub fn discover_input_devices(screen_w: u16, screen_h: u16) -> Vec<DiscoveredInput> {
    let mut results = Vec::new();
    let custom_touch = env::var_os(crate::sys_util::ENV_TOUCH_DEV).map(PathBuf::from);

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
        let name = discover_input_device_name(idx);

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
            let device_dir = PathBuf::from(format!("/sys/class/input/event{idx}/device"));
            let uniq = read_sysfs_attribute(&device_dir.join("uniq"));
            let phys = read_sysfs_attribute(&device_dir.join("phys"));
            results.push(DiscoveredInput {
                idx,
                path: dev_path,
                name,
                uniq,
                phys,
                sysfs_target,
                is_uhid,
                has_touch,
                has_power,
                has_keyboard,
                calibration,
            });
        }
    }

    if let Some(forced) = custom_touch {
        if results
            .iter()
            .any(|device| device.has_touch && device.path.as_path() == forced.as_path())
        {
            eprintln!("[input] Touch device override active: {}", forced.display());
        } else {
            eprintln!(
                "[input] Touch device override did not match a discovered device: {}",
                forced.display()
            );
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

#[expect(
    clippy::print_stdout,
    reason = "--probe-hw output intentionally uses stdout"
)]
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

        let swap_xy = crate::sys_util::env_bool_or(crate::sys_util::ENV_TOUCH_SWAP_XY, auto_swap);
        let mirror_x =
            crate::sys_util::env_bool_or(crate::sys_util::ENV_TOUCH_MIRROR_X, default_mirror_x);
        let mirror_y = crate::sys_util::env_bool_or(crate::sys_util::ENV_TOUCH_MIRROR_Y, false);
        let has_calibration_override = [
            crate::sys_util::ENV_TOUCH_SWAP_XY,
            crate::sys_util::ENV_TOUCH_MIRROR_X,
            crate::sys_util::ENV_TOUCH_MIRROR_Y,
        ]
        .into_iter()
        .any(|key| env::var_os(key).is_some());
        if has_calibration_override {
            eprintln!(
                "[input] Touch calibration overrides effective: swap_xy={swap_xy} mirror_x={mirror_x} mirror_y={mirror_y}"
            );
        }

        Some(TouchCalibration {
            min_x,
            max_x,
            min_y,
            max_y,
            screen_w,
            screen_h,
            swap_xy,
            mirror_x,
            mirror_y,
        })
    } else {
        None
    };

    (caps.has_touch, caps.has_power, caps.has_keyboard, cal)
}

#[cfg(test)]
mod tests {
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
}
