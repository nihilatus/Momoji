use super::discovery::{discover_input_devices, DiscoveredInput};
use super::evdev::{
    grab_evdev_device, poll_evdev_readable, read_next_evdev_event, read_power_key_pressed,
    ungrab_evdev_device, EvdevPollResult, RawEvdevEvent,
};
use super::sysfs::{enumerate_event_indices, read_sysfs_attribute, read_sysfs_target};
use super::{
    InputEvent, KeyboardLifecycle, KeyboardStateMachine, TouchCalibration, TouchStateMachine,
    EV_KEY, KEY_POWER, KEY_SLEEP,
};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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

    fn register_and_notify(
        &mut self,
        path: PathBuf,
        name: String,
        sysfs_target: String,
        cancel: Arc<AtomicBool>,
        tx: &mpsc::Sender<InputEvent>,
    ) -> u64 {
        let (generation, primary) = self.register(path, name, sysfs_target, cancel);
        let _ = tx.send(InputEvent::KeyboardLifecycleChanged {
            active_name: primary,
            lifecycle: KeyboardLifecycle::ReaderAttached,
        });
        generation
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

    fn unregister_if_gen_and_notify(
        &mut self,
        path: &Path,
        generation: u64,
        tx: &mpsc::Sender<InputEvent>,
    ) {
        if let Some(primary) = self.unregister_if_gen(path, generation) {
            let _ = tx.send(InputEvent::KeyboardLifecycleChanged {
                active_name: primary,
                lifecycle: KeyboardLifecycle::Disconnected,
            });
        }
    }

    fn primary_name(&self) -> Option<String> {
        self.entries.first().map(|e| e.name.clone())
    }
}

pub fn spawn_input_watchers(
    running: Arc<AtomicBool>,
    screen_w: u16,
    screen_h: u16,
) -> mpsc::Receiver<InputEvent> {
    let (tx, rx) = mpsc::channel();
    let devices = discover_input_devices(screen_w, screen_h);

    // 1. Built-in touchscreen & power button watchers (grabbed synchronously before main loop)
    spawn_builtin_watchers(devices, &tx, &running, screen_w, screen_h);

    // 2. Dynamic hotplug watcher for Bluetooth (uhid) and USB HID keyboards
    spawn_keyboard_hotplug_watcher(tx, running, screen_w, screen_h);

    rx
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
                        let _ = tx_dev.send(InputEvent::PowerKey);
                    }
                }
            }
            ungrab_evdev_device(&file);
        });
    }
}

const HOTPLUG_POLL_INTERVAL: Duration = Duration::from_millis(400);
const HOTPLUG_FALLBACK_SCAN_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct HotplugScanPolicy {
    fallback_interval: Duration,
    initial_scan_done: bool,
    retry_open_pending: bool,
    last_scan_at: Option<Instant>,
}

impl HotplugScanPolicy {
    fn new(fallback_interval: Duration) -> Self {
        Self {
            fallback_interval,
            initial_scan_done: false,
            retry_open_pending: false,
            last_scan_at: None,
        }
    }

    fn should_scan(&self, topology_changed: bool, reader_exited: bool, now: Instant) -> bool {
        if !self.initial_scan_done || topology_changed || self.retry_open_pending || reader_exited {
            return true;
        }
        self.last_scan_at
            .map(|last| now.saturating_duration_since(last) >= self.fallback_interval)
            .unwrap_or(true)
    }

    fn record_scan(&mut self, scanned_at: Instant, open_failed: bool) {
        self.initial_scan_done = true;
        self.retry_open_pending = open_failed;
        self.last_scan_at = Some(scanned_at);
    }
}

fn spawn_keyboard_hotplug_watcher(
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
                        "[input] Attached keyboard {} ({}, uhid={}, grabbed={}, gen={})",
                        dev.path.display(),
                        dev.name,
                        dev.is_uhid,
                        grabbed,
                        generation
                    );

                    spawn_keyboard_reader_thread(
                        dev,
                        file,
                        generation,
                        cancel_flag,
                        tx_hotplug.clone(),
                        Arc::clone(&running_hotplug),
                        Arc::clone(&registry),
                        Arc::clone(&rescan_requested),
                    );
                }
                scan_policy.record_scan(now, open_failed);
            }
            thread::sleep(HOTPLUG_POLL_INTERVAL);
        }
    });
}

fn diff_sysfs_snapshot<F>(
    logged_sysfs: &mut HashMap<usize, String>,
    current_events: &[(usize, Option<String>)],
    mut on_appeared: F,
) -> bool
where
    F: FnMut(usize, &str),
{
    let mut topology_changed = false;
    for &(idx, ref maybe_target) in current_events {
        match maybe_target {
            Some(target) => {
                let changed = logged_sysfs
                    .get(&idx)
                    .map(|prev| prev != target)
                    .unwrap_or(true);
                if changed {
                    topology_changed = true;
                    on_appeared(idx, target);
                    logged_sysfs.insert(idx, target.clone());
                }
            }
            None => {
                if let Some(prev_target) = logged_sysfs.remove(&idx) {
                    topology_changed = true;
                    eprintln!("[input] Sysfs event{} vanished (was {})", idx, prev_target);
                }
            }
        }
    }
    let vanished = logged_sysfs
        .keys()
        .copied()
        .filter(|idx| !current_events.iter().any(|(cur_idx, _)| cur_idx == idx))
        .collect::<Vec<_>>();
    for idx in vanished {
        if let Some(prev_target) = logged_sysfs.remove(&idx) {
            topology_changed = true;
            eprintln!("[input] Sysfs event{} vanished (was {})", idx, prev_target);
        }
    }
    topology_changed
}

fn log_sysfs_changes(logged_sysfs: &mut HashMap<usize, String>) -> bool {
    let current_events = enumerate_event_indices(Path::new("/sys"))
        .into_iter()
        .map(|idx| (idx, read_sysfs_target(idx)))
        .collect::<Vec<_>>();
    diff_sysfs_snapshot(logged_sysfs, &current_events, |idx, target| {
        let name = read_sysfs_attribute(Path::new(&format!(
            "/sys/class/input/event{}/device/name",
            idx
        )))
        .unwrap_or_else(|| "?".to_string());
        let is_uhid = target.contains("uhid");
        let dev_exists = Path::new(&format!("/dev/input/event{}", idx)).exists();
        eprintln!(
            "[input] Sysfs event{} appeared: name=\"{}\" uhid={} dev_exists={} target={}",
            idx, name, is_uhid as u8, dev_exists as u8, target
        );
    })
}

#[allow(clippy::too_many_arguments)]
fn spawn_keyboard_reader_thread(
    dev: DiscoveredInput,
    mut file: File,
    generation: u64,
    cancel_flag: Arc<AtomicBool>,
    tx_k: mpsc::Sender<InputEvent>,
    run_k: Arc<AtomicBool>,
    reg_c: Arc<Mutex<ActiveKeyboardRegistry>>,
    rescan_requested: Arc<AtomicBool>,
) {
    let idx_c = dev.idx;
    let path_c = dev.path;
    let name_c = dev.name;
    let target_c = dev.sysfs_target;

    thread::spawn(move || {
        let mut ksm = KeyboardStateMachine::new();
        let mut logged_first_key = false;
        let mut input_observed_sent = false;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_keyboard_registry_handles_same_path_replacement_without_race() {
        let mut reg = ActiveKeyboardRegistry::default();
        let path = PathBuf::from("/dev/input/event3");

        assert!(reg.prepare_attach(&path, "uhid/0001/input3/event3"));
        let cancel1 = Arc::new(AtomicBool::new(false));
        let (gen1, primary1) = reg.register(
            path.clone(),
            "Momoji JIS KB".into(),
            "uhid/0001/input3/event3".into(),
            Arc::clone(&cancel1),
        );
        assert_eq!(gen1, 1);
        assert_eq!(primary1.as_deref(), Some("Momoji JIS KB"));

        // Same sysfs_target -> already watching
        assert!(!reg.prepare_attach(&path, "uhid/0001/input3/event3"));
        assert!(!cancel1.load(Ordering::Relaxed));

        // Same /dev/input/event3 replaced by new uhid instance -> cancels gen1 and allows gen2
        assert!(reg.prepare_attach(&path, "uhid/0002/input4/event3"));
        assert!(cancel1.load(Ordering::Relaxed));
        let cancel2 = Arc::new(AtomicBool::new(false));
        let (gen2, primary2) = reg.register(
            path.clone(),
            "Momoji JIS KB".into(),
            "uhid/0002/input4/event3".into(),
            Arc::clone(&cancel2),
        );
        assert_eq!(gen2, 2);
        assert_eq!(primary2.as_deref(), Some("Momoji JIS KB"));

        // Late exit of gen1 must NOT remove gen2 or emit None
        assert_eq!(reg.unregister_if_gen(&path, gen1), None);
        assert_eq!(reg.primary_name().as_deref(), Some("Momoji JIS KB"));

        // Clean exit of gen2 removes it and emits None
        assert_eq!(reg.unregister_if_gen(&path, gen2), Some(None));
        assert_eq!(reg.primary_name(), None);
    }

    #[test]
    fn keyboard_hotplug_registry_emits_single_lifecycle_event_per_transition() {
        let mut reg = ActiveKeyboardRegistry::default();
        let (tx, rx) = mpsc::channel::<InputEvent>();
        let drain_events = |rx: &mpsc::Receiver<InputEvent>| -> Vec<InputEvent> {
            let mut events = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
            events
        };

        let event3 = PathBuf::from("/dev/input/event3");
        let event4 = PathBuf::from("/dev/input/event4");

        // 1. First attach emits exactly one ReaderAttached event
        assert!(reg.prepare_attach(&event3, "uhid/0001/input3/event3"));
        let cancel1 = Arc::new(AtomicBool::new(false));
        let gen1 = reg.register_and_notify(
            event3.clone(),
            "KB1".into(),
            "uhid/0001/input3/event3".into(),
            Arc::clone(&cancel1),
            &tx,
        );
        assert_eq!(
            drain_events(&rx),
            vec![InputEvent::KeyboardLifecycleChanged {
                active_name: Some("KB1".into()),
                lifecycle: KeyboardLifecycle::ReaderAttached,
            }]
        );

        // 2. Second attach emits exactly one ReaderAttached event with primary remaining KB1
        assert!(reg.prepare_attach(&event4, "uhid/0002/input4/event4"));
        let cancel2 = Arc::new(AtomicBool::new(false));
        let gen2 = reg.register_and_notify(
            event4.clone(),
            "KB2".into(),
            "uhid/0002/input4/event4".into(),
            Arc::clone(&cancel2),
            &tx,
        );
        assert_eq!(
            drain_events(&rx),
            vec![InputEvent::KeyboardLifecycleChanged {
                active_name: Some("KB1".into()),
                lifecycle: KeyboardLifecycle::ReaderAttached,
            }]
        );

        // 3. Disconnecting event3 promotes KB2 and emits exactly one Disconnected event
        reg.unregister_if_gen_and_notify(&event3, gen1, &tx);
        assert_eq!(
            drain_events(&rx),
            vec![InputEvent::KeyboardLifecycleChanged {
                active_name: Some("KB2".into()),
                lifecycle: KeyboardLifecycle::Disconnected,
            }]
        );

        // 4. Replacing event4 with a new sysfs_target cancels gen2 and emits one ReaderAttached
        assert!(reg.prepare_attach(&event4, "uhid/0003/input5/event4"));
        assert!(cancel2.load(Ordering::Relaxed));
        let cancel3 = Arc::new(AtomicBool::new(false));
        let gen3 = reg.register_and_notify(
            event4.clone(),
            "KB2".into(),
            "uhid/0003/input5/event4".into(),
            Arc::clone(&cancel3),
            &tx,
        );
        assert_eq!(
            drain_events(&rx),
            vec![InputEvent::KeyboardLifecycleChanged {
                active_name: Some("KB2".into()),
                lifecycle: KeyboardLifecycle::ReaderAttached,
            }]
        );

        // 5. Late exit of stale gen2 emits 0 events
        reg.unregister_if_gen_and_notify(&event4, gen2, &tx);
        assert!(drain_events(&rx).is_empty());

        // 6. Clean exit of gen3 emits exactly one Disconnected event with None
        reg.unregister_if_gen_and_notify(&event4, gen3, &tx);
        assert_eq!(
            drain_events(&rx),
            vec![InputEvent::KeyboardLifecycleChanged {
                active_name: None,
                lifecycle: KeyboardLifecycle::Disconnected,
            }]
        );
    }

    #[test]
    fn diff_sysfs_snapshot_detects_appear_vanish_target_change_and_steady_state() {
        let mut logged = HashMap::new();
        let mut appeared = Vec::new();

        // 1. Initial discovery of built-in nodes triggers rescan
        let builtin = vec![
            (0, Some("platform/ntx/event0".to_string())),
            (1, Some("platform/touch/event1".to_string())),
            (2, Some("platform/pwrkey/event2".to_string())),
        ];
        assert!(diff_sysfs_snapshot(&mut logged, &builtin, |idx, target| {
            appeared.push((idx, target.to_string()));
        }));
        assert_eq!(appeared.len(), 3);
        appeared.clear();

        // 2. Steady state with no event changes returns false
        assert!(!diff_sysfs_snapshot(
            &mut logged,
            &builtin,
            |idx, target| {
                appeared.push((idx, target.to_string()));
            }
        ));
        assert!(appeared.is_empty());

        // 3. New uhid keyboard appearing at event3 returns true
        let with_kbd = vec![
            (0, Some("platform/ntx/event0".to_string())),
            (1, Some("platform/touch/event1".to_string())),
            (2, Some("platform/pwrkey/event2".to_string())),
            (3, Some("virtual/misc/uhid/0001/event3".to_string())),
        ];
        assert!(diff_sysfs_snapshot(
            &mut logged,
            &with_kbd,
            |idx, target| {
                appeared.push((idx, target.to_string()));
            }
        ));
        assert_eq!(
            appeared,
            vec![(3, "virtual/misc/uhid/0001/event3".to_string())]
        );
        appeared.clear();

        // 4. Steady state with keyboard attached returns false
        assert!(!diff_sysfs_snapshot(
            &mut logged,
            &with_kbd,
            |idx, target| {
                appeared.push((idx, target.to_string()));
            }
        ));
        assert!(appeared.is_empty());

        // 5. Target replacement on event3 returns true
        let replaced = vec![
            (0, Some("platform/ntx/event0".to_string())),
            (1, Some("platform/touch/event1".to_string())),
            (2, Some("platform/pwrkey/event2".to_string())),
            (3, Some("virtual/misc/uhid/0002/event3".to_string())),
        ];
        assert!(diff_sysfs_snapshot(
            &mut logged,
            &replaced,
            |idx, target| {
                appeared.push((idx, target.to_string()));
            }
        ));
        assert_eq!(
            appeared,
            vec![(3, "virtual/misc/uhid/0002/event3".to_string())]
        );
        appeared.clear();

        // 6. Vanished via None target returns true, and unknown None stays false
        let vanished_none = vec![
            (0, Some("platform/ntx/event0".to_string())),
            (1, Some("platform/touch/event1".to_string())),
            (2, Some("platform/pwrkey/event2".to_string())),
            (3, None),
            (9, None),
        ];
        assert!(diff_sysfs_snapshot(&mut logged, &vanished_none, |_, _| {}));
        assert!(!logged.contains_key(&3));
        assert!(!diff_sysfs_snapshot(&mut logged, &vanished_none, |_, _| {}));

        // 7. Re-appearing and vanishing by omission from enumeration both return true
        assert!(diff_sysfs_snapshot(&mut logged, &with_kbd, |_, _| {}));
        assert!(diff_sysfs_snapshot(&mut logged, &builtin, |_, _| {}));
        assert!(!logged.contains_key(&3));
    }

    #[test]
    fn hotplug_scan_policy_rescans_only_on_startup_topology_retry_reader_exit_or_fallback() {
        let mut policy = HotplugScanPolicy::new(Duration::from_secs(10));
        let t0 = Instant::now();

        // 1. Initial startup scan always triggers even without topology delta
        assert!(policy.should_scan(false, false, t0));
        policy.record_scan(t0, false);

        // Idle ticks before fallback interval do not trigger scan
        assert!(!policy.should_scan(false, false, t0 + Duration::from_millis(400)));
        assert!(!policy.should_scan(false, false, t0 + Duration::from_secs(9)));

        // 2. Topology change immediately triggers rescan
        let t1 = t0 + Duration::from_millis(800);
        assert!(policy.should_scan(true, false, t1));
        // Simulate File::open failure requiring retry on next tick
        policy.record_scan(t1, true);

        // 3a. Pending open retry triggers rescan even without topology change
        let t2 = t1 + Duration::from_millis(400);
        assert!(policy.should_scan(false, false, t2));
        policy.record_scan(t2, false);
        assert!(!policy.should_scan(false, false, t2 + Duration::from_millis(400)));

        // 3b. Abnormal reader thread exit flag triggers rescan even without topology change
        let t3 = t2 + Duration::from_millis(800);
        assert!(policy.should_scan(false, true, t3));
        policy.record_scan(t3, false);

        // 4. 10-second fallback patrol triggers rescan after interval elapses
        assert!(!policy.should_scan(false, false, t3 + Duration::from_millis(9999)));
        assert!(policy.should_scan(false, false, t3 + Duration::from_secs(10)));
    }
}
