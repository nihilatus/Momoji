use super::super::discovery::{discover_input_devices, DiscoveredInput};
use super::super::evdev::{
    grab_evdev_device, poll_evdev_readable, read_next_evdev_event, ungrab_evdev_device,
    EvdevPollResult,
};
use super::super::sysfs::read_sysfs_target;
use super::super::{
    linux_keycode_to_ime, InputEvent, KeyboardLifecycle, KeyboardStateMachine, EV_KEY,
};
use super::registry::{log_sysfs_changes, ActiveKeyboardRegistry, HotplugScanPolicy};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// Keep strictly < 800ms: `run_sleep_cycle` in `runtime/sleep.rs` sleeps 300ms + 500ms
// after wake to let one bounded hotplug pass run before draining stale events.
const HOTPLUG_POLL_INTERVAL: Duration = Duration::from_millis(600);
const HOTPLUG_FALLBACK_SCAN_INTERVAL: Duration = Duration::from_secs(60);
const KEYBOARD_POLL_TIMEOUT_MS: i32 = 1000;

/// Modifier evdev codes tracked by `KeyboardStateMachine`
/// (L/R Shift/Ctrl/Alt + CapsLock). These map to no `KeyCode` by
/// design and must never be reported as unmapped keys.
pub(super) fn is_modifier_keycode(code: u16) -> bool {
    matches!(code, 29 | 42 | 54 | 56 | 58 | 97 | 100)
}

/// Per-reader-session dedup for unmapped-keycode diagnostics: in
/// resident mode each distinct unknown code is reported once (with a
/// hard cap so a noisy device cannot flood the 1000-line log);
/// `MOMOJI_INPUT_DEBUG=1` reports every press.
pub(super) struct UnmappedKeycodeReporter {
    reported: HashSet<u16>,
    debug: bool,
}

impl UnmappedKeycodeReporter {
    const MAX_REPORTED: usize = 64;

    pub(super) fn new(debug: bool) -> Self {
        Self {
            reported: HashSet::new(),
            debug,
        }
    }

    pub(super) fn should_report(&mut self, code: u16) -> bool {
        if self.debug {
            return true;
        }
        if self.reported.len() >= Self::MAX_REPORTED {
            return false;
        }
        self.reported.insert(code)
    }
}

struct KeyboardReaderArgs {
    dev: DiscoveredInput,
    file: File,
    generation: u64,
    cancel_flag: Arc<AtomicBool>,
    tx_k: mpsc::Sender<InputEvent>,
    run_k: Arc<AtomicBool>,
    reg_c: Arc<Mutex<ActiveKeyboardRegistry>>,
    rescan_requested: Arc<AtomicBool>,
}

pub(super) fn spawn_keyboard_hotplug_watcher(
    tx_hotplug: mpsc::Sender<InputEvent>,
    running_hotplug: Arc<AtomicBool>,
    screen_w: u16,
    screen_h: u16,
) {
    let registry: Arc<Mutex<ActiveKeyboardRegistry>> =
        Arc::new(Mutex::new(ActiveKeyboardRegistry::default()));
    let rescan_requested = Arc::new(AtomicBool::new(false));

    thread::spawn(move || {
        let mut logged_sysfs: HashMap<usize, String> = HashMap::new();
        let mut scan_policy = HotplugScanPolicy::new(HOTPLUG_FALLBACK_SCAN_INTERVAL);
        while running_hotplug.load(Ordering::Relaxed) {
            let topology_changed = log_sysfs_changes(&mut logged_sysfs);
            let reader_exited = rescan_requested.swap(false, Ordering::AcqRel);
            let now = Instant::now();

            if scan_policy.should_scan(topology_changed, reader_exited, now) {
                let found = discover_input_devices(screen_w, screen_h);
                let mut open_failed = false;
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

                    let file = match File::open(&dev.path) {
                        Ok(f) => f,
                        Err(e) => {
                            eprintln!(
                                "[input] Failed opening keyboard {} ({}): {}",
                                dev.path.display(),
                                dev.name,
                                e
                            );
                            open_failed = true;
                            continue;
                        }
                    };
                    let grabbed = grab_evdev_device(&file, &dev.path, &dev.name);
                    let cancel_flag = Arc::new(AtomicBool::new(false));
                    let generation = if let Ok(mut reg) = registry.lock() {
                        reg.register_and_notify(
                            dev.path.clone(),
                            dev.name.clone(),
                            dev.sysfs_target.clone(),
                            Arc::clone(&cancel_flag),
                            &tx_hotplug,
                        )
                    } else {
                        ungrab_evdev_device(&file);
                        continue;
                    };
                    eprintln!(
                        "[input] Attached keyboard {} ({}, uhid={}, grabbed={}, gen={}, uniq={:?} phys={:?} target={})",
                        dev.path.display(),
                        dev.name,
                        dev.is_uhid,
                        grabbed,
                        generation,
                        dev.uniq,
                        dev.phys,
                        dev.sysfs_target
                    );

                    spawn_keyboard_reader_thread(KeyboardReaderArgs {
                        dev,
                        file,
                        generation,
                        cancel_flag,
                        tx_k: tx_hotplug.clone(),
                        run_k: Arc::clone(&running_hotplug),
                        reg_c: Arc::clone(&registry),
                        rescan_requested: Arc::clone(&rescan_requested),
                    });
                }
                scan_policy.record_scan(now, open_failed);
            }
            thread::sleep(HOTPLUG_POLL_INTERVAL);
        }
    });
}

fn spawn_keyboard_reader_thread(args: KeyboardReaderArgs) {
    let KeyboardReaderArgs {
        dev,
        mut file,
        generation,
        cancel_flag,
        tx_k,
        run_k,
        reg_c,
        rescan_requested,
    } = args;
    let idx_c = dev.idx;
    let path_c = dev.path;
    let name_c = dev.name;
    let target_c = dev.sysfs_target;

    thread::spawn(move || {
        let mut ksm = KeyboardStateMachine::new();
        let input_debug = crate::sys_util::env_flag_enabled(crate::sys_util::ENV_INPUT_DEBUG);
        let mut unmapped_reporter = UnmappedKeycodeReporter::new(input_debug);
        let mut logged_first_key = false;
        let mut input_observed_sent = false;
        let mut detach_reason = String::from("shutdown");

        while run_k.load(Ordering::Relaxed) && !cancel_flag.load(Ordering::Relaxed) {
            match poll_evdev_readable(&file, KEYBOARD_POLL_TIMEOUT_MS) {
                EvdevPollResult::Ready => match read_next_evdev_event(&mut file) {
                    Ok(ev) => {
                        let stroke = ksm.feed(ev);
                        // Modifier state is logged on press *and*
                        // release (val 0/1, not repeat val 2) under
                        // MOMOJI_INPUT_DEBUG so stuck/released keys
                        // are visible on device; unmapped codes stay
                        // press-only below.
                        if ev.ev_type == EV_KEY
                            && (ev.value == 0 || ev.value == 1)
                            && is_modifier_keycode(ev.code)
                        {
                            if input_debug {
                                let (shift, ctrl, alt, caps) = ksm.modifiers();
                                eprintln!(
                                    "[input] Modifier state on {} ({}, gen={}): shift={shift} ctrl={ctrl} alt={alt} caps={caps} code={} val={}",
                                    path_c.display(),
                                    name_c,
                                    generation,
                                    ev.code,
                                    ev.value,
                                );
                            }
                        } else if ev.ev_type == EV_KEY
                            && ev.value == 1
                            && linux_keycode_to_ime(ev.code).is_none()
                            && unmapped_reporter.should_report(ev.code)
                        {
                            eprintln!(
                                "[input] Unmapped keycode on {} ({}, gen={}): code={} (val=1)",
                                path_c.display(),
                                name_c,
                                generation,
                                ev.code,
                            );
                        }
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
                            if !input_observed_sent {
                                input_observed_sent = true;
                                let _ = tx_k.send(InputEvent::KeyboardLifecycleChanged {
                                    active_name: Some(name_c.clone()),
                                    lifecycle: KeyboardLifecycle::InputObserved,
                                });
                            }
                        }
                        if let Some(stroke) = stroke {
                            let _ = tx_k.send(InputEvent::KeyStroke(stroke));
                        }
                    }
                    Err(e) => {
                        detach_reason =
                            format!("read error: {} (os_err={:?})", e, e.raw_os_error());
                        break;
                    }
                },
                EvdevPollResult::Timeout => match read_sysfs_target(idx_c) {
                    Some(ref cur) if cur == &target_c => {}
                    Some(_) => {
                        detach_reason = String::from("sysfs target replaced");
                        break;
                    }
                    None => {
                        detach_reason = String::from("sysfs vanished");
                        break;
                    }
                },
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
            reg.unregister_if_gen_and_notify(&path_c, generation, &tx_k);
        }
        if run_k.load(Ordering::Relaxed) && !cancel_flag.load(Ordering::Relaxed) {
            rescan_requested.store(true, Ordering::Release);
        }
    });
}
