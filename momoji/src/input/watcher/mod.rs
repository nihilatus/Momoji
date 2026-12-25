mod keyboard_reader;
mod registry;

use super::discovery::{discover_input_devices, DiscoveredInput};
use super::evdev::{
    grab_evdev_device, read_next_evdev_event, read_power_key_pressed, ungrab_evdev_device,
    RawEvdevEvent,
};
use super::{InputEvent, TouchCalibration, TouchStateMachine, EV_KEY, KEY_POWER, KEY_SLEEP};
use keyboard_reader::spawn_keyboard_hotplug_watcher;
#[cfg(test)]
use keyboard_reader::{is_modifier_keycode, UnmappedKeycodeReporter};
#[cfg(test)]
use registry::{diff_sysfs_snapshot, ActiveKeyboardRegistry, HotplugScanPolicy};
#[cfg(test)]
use std::collections::HashMap;
use std::fs::File;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct PowerKeyStateMachine {
    pressed: bool,
}

impl PowerKeyStateMachine {
    pub fn new() -> Self {
        Self::default()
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

pub fn spawn_input_watchers(
    running: Arc<AtomicBool>,
    screen_w: u16,
    screen_h: u16,
) -> (mpsc::Receiver<InputEvent>, Option<(String, bool)>) {
    let (tx, rx) = mpsc::channel();
    let devices = discover_input_devices(screen_w, screen_h);

    // Existing keyboard from this same synchronous scan (uhid keyboards
    // first, then any keyboard), so callers need no second scan before
    // the first frame.
    let existing_keyboard = devices
        .iter()
        .find(|device| device.is_uhid && device.has_keyboard)
        .or_else(|| devices.iter().find(|device| device.has_keyboard))
        .map(|device| (device.name.clone(), device.is_uhid));

    // 1. Built-in touchscreen & power button watchers (grabbed synchronously before main loop)
    spawn_builtin_watchers(devices, &tx, &running, screen_w, screen_h);

    // 2. Dynamic hotplug watcher for Bluetooth (uhid) and USB HID keyboards
    spawn_keyboard_hotplug_watcher(tx, running, screen_w, screen_h);

    (rx, existing_keyboard)
}

fn spawn_builtin_watchers(
    devices: Vec<DiscoveredInput>,
    tx: &mpsc::Sender<InputEvent>,
    running: &Arc<AtomicBool>,
    screen_w: u16,
    screen_h: u16,
) {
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
        if dev.has_power {
            eprintln!(
                "[input] Power key Exclusive EVIOCGRAB {} on {} ({})",
                if grabbed { "acquired" } else { "not acquired" },
                dev.path.display(),
                dev.name
            );
        }
        if dev.has_touch {
            eprintln!(
                "[input] Touchscreen Exclusive EVIOCGRAB {} on {} ({})",
                if grabbed { "acquired" } else { "not acquired" },
                dev.path.display(),
                dev.name
            );
        }

        if !grabbed && dev.has_power && !dev.has_touch {
            eprintln!(
                "[input] Using EVIOCGKEY polling fallback for power key {} ({})",
                dev.path.display(),
                dev.name
            );
            let tx_dev = tx.clone();
            let running_dev = Arc::clone(running);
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
                                eprintln!(
                                    "[input] Power key released on {} (EVIOCGKEY)",
                                    path.display()
                                );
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
        let running_dev = Arc::clone(running);
        let power_path = dev.path.clone();
        thread::spawn(move || {
            let mut touch_sm = touch_sm;
            let mut power_sm = power_sm;
            while let Ok(ev) = read_next_evdev_event(&mut file) {
                if !running_dev.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(ref mut sm) = touch_sm {
                    if let Some((x, y)) = sm.feed(ev, Instant::now()) {
                        let _ = tx_dev.send(InputEvent::TouchTap { x, y });
                    }
                }
                if let Some(ref mut psm) = power_sm {
                    if psm.feed(ev) {
                        eprintln!(
                            "[input] Power key released on {} (EVIOCGRAB)",
                            power_path.display()
                        );
                        let _ = tx_dev.send(InputEvent::PowerKey);
                    }
                }
            }
            ungrab_evdev_device(&file);
        });
    }
}

#[cfg(test)]
use super::{linux_keycode_to_ime, KeyboardLifecycle};

#[cfg(test)]
mod tests;
