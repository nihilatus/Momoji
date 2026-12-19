use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const LOW_BATTERY_EXIT_PCT: u8 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceState {
    pub brightness: u8,
    pub warmth: u8,
    pub battery_pct: u8,
    pub has_brightness: bool,
    pub has_warmth: bool,
    pub is_charging: bool,
}

impl DeviceState {
    pub fn is_low_battery_exit(&self) -> bool {
        self.battery_pct <= LOW_BATTERY_EXIT_PCT && !self.is_charging
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryTelemetry {
    pub capacity_pct: u8,
    pub is_charging: bool,
    pub voltage_uv: Option<i64>,
    pub current_ua: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct SysfsAxis {
    pub path: PathBuf,
    pub min_val: i32,
    pub max_val: i32,
    pub inverted: bool,
}

impl SysfsAxis {
    /// Converts a UI percentage (0..=100) to the hardware register value.
    pub fn pct_to_raw(&self, pct: u8) -> i32 {
        let clamped = pct.min(100) as i32;
        let effective = if self.inverted {
            100 - clamped
        } else {
            clamped
        };
        let span = (self.max_val - self.min_val).max(0);
        self.min_val + (effective * span + 50) / 100
    }

    /// Converts a hardware register value back to a UI percentage (0..=100).
    pub fn raw_to_pct(&self, raw: i32) -> u8 {
        let span = self.max_val - self.min_val;
        if span <= 0 {
            return 0;
        }
        let clamped = raw.clamp(self.min_val, self.max_val);
        let scaled = ((clamped - self.min_val) * 100 + span / 2) / span;
        let pct = if self.inverted { 100 - scaled } else { scaled };
        pct.clamp(0, 100) as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontlightSnapshot {
    pub brightness_pct: u8,
    pub brightness_raw: Option<i32>,
    pub warmth_pct: u8,
    pub warmth_raw: Option<i32>,
    pub led_raw: Option<i32>,
    pub leda_raw: Option<i32>,
    pub ledb_raw: Option<i32>,
}

#[derive(Debug, Clone)]
pub enum FrontlightBackend {
    Lm3630aDualChannel {
        led_path: PathBuf,
        leda_path: PathBuf,
        ledb_path: PathBuf,
        max_led: i32,
        max_leda: i32,
        max_ledb: i32,
    },
    DualAxis {
        brightness: Option<SysfsAxis>,
        warmth: Option<SysfsAxis>,
    },
}

pub struct KoboHardware {
    backend: FrontlightBackend,
    battery_capacity: Option<PathBuf>,
    battery_status: Option<PathBuf>,
    cached_brightness: u8,
    cached_warmth: u8,
    initial_snapshot: FrontlightSnapshot,
    modified: bool,
    brightness_modified: bool,
    warmth_modified: bool,
    last_written_raw: Option<(i32, i32, i32)>,
    off_cached_raw: Option<(i32, i32, i32)>,
}

impl KoboHardware {
    pub fn detect() -> Self {
        let brightness_overrides = AxisOverrides::from_env(
            crate::sys_util::ENV_BRIGHTNESS_PATH,
            crate::sys_util::ENV_BRIGHTNESS_MAX,
            crate::sys_util::ENV_BRIGHTNESS_INVERTED,
        );
        let warmth_overrides = AxisOverrides::from_env(
            crate::sys_util::ENV_WARMTH_PATH,
            crate::sys_util::ENV_WARMTH_MAX,
            crate::sys_util::ENV_WARMTH_INVERTED,
        );
        let (battery_capacity, battery_status) = detect_battery_paths();
        if brightness_overrides.path.is_none() && warmth_overrides.path.is_none() {
            if let Some(backend) = detect_lm3630a_backend_at(Path::new("/sys")) {
                return Self::from_backend(backend, battery_capacity, battery_status);
            }
        }
        Self::from_axes(
            detect_brightness_axis_at(Path::new("/sys"), &brightness_overrides),
            detect_warmth_axis_at(Path::new("/sys"), &warmth_overrides),
            battery_capacity,
            battery_status,
        )
    }

    fn from_axes(
        brightness: Option<SysfsAxis>,
        warmth: Option<SysfsAxis>,
        battery_capacity: Option<PathBuf>,
        battery_status: Option<PathBuf>,
    ) -> Self {
        Self::from_backend(
            FrontlightBackend::DualAxis { brightness, warmth },
            battery_capacity,
            battery_status,
        )
    }

    fn from_backend(
        backend: FrontlightBackend,
        battery_capacity: Option<PathBuf>,
        battery_status: Option<PathBuf>,
    ) -> Self {
        let mut hw = Self {
            backend,
            battery_capacity,
            battery_status,
            cached_brightness: 0,
            cached_warmth: 0,
            initial_snapshot: FrontlightSnapshot {
                brightness_pct: 0,
                brightness_raw: None,
                warmth_pct: 0,
                warmth_raw: None,
                led_raw: None,
                leda_raw: None,
                ledb_raw: None,
            },
            modified: false,
            brightness_modified: false,
            warmth_modified: false,
            last_written_raw: None,
            off_cached_raw: None,
        };
        hw.refresh_cached_frontlight();
        hw.initial_snapshot = hw.snapshot_current();
        hw
    }

    #[expect(
        clippy::print_stdout,
        reason = "--probe-hw output intentionally uses stdout"
    )]
    pub fn print_probe_report(&self) {
        match &self.backend {
            FrontlightBackend::Lm3630aDualChannel {
                led_path,
                leda_path,
                ledb_path,
                max_led,
                max_leda,
                max_ledb,
            } => {
                let raw = self.read_lm3630a_raw();
                println!(
                    "Frontlight: LM3630A dual channel; led={} (max {}), leda={} (max {}), ledb={} (max {}); raw={:?}; brightness={}%, warmth={}%",
                    led_path.display(),
                    max_led,
                    leda_path.display(),
                    max_leda,
                    ledb_path.display(),
                    max_ledb,
                    raw,
                    self.cached_brightness,
                    self.cached_warmth
                );
            }
            FrontlightBackend::DualAxis { brightness, warmth } => {
                if let Some(b) = brightness {
                    println!(
                        "BL: {} ({}..={}, {}%)",
                        b.path.display(),
                        b.min_val,
                        b.max_val,
                        self.cached_brightness
                    );
                } else {
                    println!("BL: none");
                }
                if let Some(w) = warmth {
                    println!(
                        "WL: {} ({}..={}, inv={}, {}%)",
                        w.path.display(),
                        w.min_val,
                        w.max_val,
                        w.inverted,
                        self.cached_warmth
                    );
                } else {
                    println!("WL: none");
                }
            }
        }
        match &self.battery_capacity {
            Some(p) => {
                let (pct, charging) = self.read_battery();
                println!("BAT: {} ({}%, chg={})", p.display(), pct, charging);
            }
            None => println!("BAT: none"),
        }
    }

    fn refresh_cached_frontlight(&mut self) {
        match &self.backend {
            FrontlightBackend::Lm3630aDualChannel { .. } => {
                let Some((led, leda, ledb)) = self.read_lm3630a_raw() else {
                    return;
                };
                if self.last_written_raw == Some((led, leda, ledb)) {
                    return;
                }
                if self.off_cached_raw == Some((led, leda, ledb)) {
                    self.cached_brightness = 0;
                    return;
                }
                if (led, leda, ledb) == (0, 0, 0) {
                    self.cached_brightness = 0;
                    return;
                }
                self.cached_brightness = led.clamp(0, 100) as u8;
                self.cached_warmth = infer_warmth_pct(leda, ledb);
            }
            FrontlightBackend::DualAxis { brightness, warmth } => {
                if let Some(axis) = brightness {
                    if let Some(raw) = read_sysfs_int(&axis.path) {
                        self.cached_brightness = axis.raw_to_pct(raw);
                    }
                }
                if let Some(axis) = warmth {
                    if let Some(raw) = read_sysfs_int(&axis.path) {
                        self.cached_warmth = axis.raw_to_pct(raw);
                    }
                }
            }
        }
    }

    pub fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        if let FrontlightBackend::Lm3630aDualChannel {
            led_path,
            leda_path,
            ledb_path,
            max_led,
            max_leda,
            max_ledb,
        } = self.backend.clone()
        {
            if let Some(value) = warmth {
                self.cached_warmth = value.min(100);
            }
            if let Some(value) = brightness {
                self.cached_brightness = value.min(100);
            }

            let current = self.read_lm3630a_raw().unwrap_or((0, 0, 0));
            if brightness == Some(0) {
                let success = write_lm3630a_ordered(
                    &led_path,
                    &leda_path,
                    &ledb_path,
                    current.0,
                    0,
                    0,
                    0,
                    true,
                    write_sysfs_int,
                );
                self.modified = true;
                if success {
                    self.last_written_raw = Some((0, 0, 0));
                    self.off_cached_raw = None;
                }
            } else if brightness.is_none() && warmth.is_some() && current.0 == 0 {
                self.cached_brightness = 0;
                self.off_cached_raw = Some(current);
            } else if brightness.is_some() || warmth.is_some() {
                let target_led =
                    ((self.cached_brightness as i32 * max_led + 50) / 100).clamp(1, max_led);
                let (leda, ledb) = lm3630a_mix(
                    self.cached_brightness,
                    self.cached_warmth,
                    max_leda,
                    max_ledb,
                );
                let success = write_lm3630a_ordered(
                    &led_path,
                    &leda_path,
                    &ledb_path,
                    current.0,
                    target_led,
                    leda,
                    ledb,
                    false,
                    write_sysfs_int,
                );
                self.modified = true;
                if success {
                    self.last_written_raw = Some((target_led, leda, ledb));
                    self.off_cached_raw = None;
                }
            }
        } else if let FrontlightBackend::DualAxis {
            brightness: b_axis,
            warmth: w_axis,
        } = self.backend.clone()
        {
            if let Some(w_pct) = warmth {
                let clamped = w_pct.min(100);
                self.cached_warmth = clamped;
                if let Some(axis) = w_axis {
                    let raw = axis.pct_to_raw(clamped);
                    if let Err(e) = write_sysfs_int(&axis.path, raw) {
                        eprintln!(
                            "[hw] Failed writing warmth {} (raw={}) to {}: {}",
                            clamped,
                            raw,
                            axis.path.display(),
                            e
                        );
                    } else {
                        self.modified = true;
                        self.warmth_modified = true;
                    }
                }
            }
            if let Some(b_pct) = brightness {
                let clamped = b_pct.min(100);
                self.cached_brightness = clamped;
                if let Some(axis) = b_axis {
                    let raw = axis.pct_to_raw(clamped);
                    if let Err(e) = write_sysfs_int(&axis.path, raw) {
                        eprintln!(
                            "[hw] Failed writing brightness {} (raw={}) to {}: {}",
                            clamped,
                            raw,
                            axis.path.display(),
                            e
                        );
                    } else {
                        self.modified = true;
                        self.brightness_modified = true;
                    }
                }
            }
        }
        self.refresh_cached_frontlight();
    }

    /// Turns off the frontlight for Momoji sleep and returns an exact snapshot
    /// (percentage + raw register values) to restore on wake, without overwriting
    /// Nickel's initial startup snapshot.
    pub fn suspend_frontlight(&mut self) -> FrontlightSnapshot {
        self.refresh_cached_frontlight();
        let snap = self.snapshot_current();
        eprintln!(
            "[hw] suspend_frontlight: saved b={}% (raw={:?}), w={}% (raw={:?}), channels=({:?}, {:?}, {:?})",
            snap.brightness_pct,
            snap.brightness_raw,
            snap.warmth_pct,
            snap.warmth_raw,
            snap.led_raw,
            snap.leda_raw,
            snap.ledb_raw
        );
        match &self.backend {
            FrontlightBackend::Lm3630aDualChannel {
                led_path,
                leda_path,
                ledb_path,
                ..
            } => {
                let current_led = snap.led_raw.unwrap_or(0);
                let success = write_lm3630a_ordered(
                    led_path,
                    leda_path,
                    ledb_path,
                    current_led,
                    0,
                    0,
                    0,
                    true,
                    write_sysfs_int,
                );
                self.modified = true;
                if success {
                    self.last_written_raw = Some((0, 0, 0));
                    self.off_cached_raw = None;
                }
                self.cached_brightness = 0;
            }
            FrontlightBackend::DualAxis { brightness, .. } => {
                if let Some(axis) = brightness {
                    let raw_off = axis.pct_to_raw(0);
                    if let Err(e) = write_sysfs_int(&axis.path, raw_off) {
                        eprintln!("[hw] Failed turning off frontlight for sleep: {}", e);
                    } else {
                        self.modified = true;
                        self.brightness_modified = true;
                    }
                }
            }
        }
        snap
    }

    fn snapshot_current(&self) -> FrontlightSnapshot {
        match &self.backend {
            FrontlightBackend::Lm3630aDualChannel { .. } => {
                let raw = self.read_lm3630a_raw();
                FrontlightSnapshot {
                    brightness_pct: self.cached_brightness,
                    brightness_raw: raw.map(|values| values.0),
                    warmth_pct: self.cached_warmth,
                    warmth_raw: None,
                    led_raw: raw.map(|values| values.0),
                    leda_raw: raw.map(|values| values.1),
                    ledb_raw: raw.map(|values| values.2),
                }
            }
            FrontlightBackend::DualAxis { brightness, warmth } => FrontlightSnapshot {
                brightness_pct: self.cached_brightness,
                brightness_raw: brightness
                    .as_ref()
                    .and_then(|axis| read_sysfs_int(&axis.path)),
                warmth_pct: self.cached_warmth,
                warmth_raw: warmth.as_ref().and_then(|axis| read_sysfs_int(&axis.path)),
                led_raw: None,
                leda_raw: None,
                ledb_raw: None,
            },
        }
    }

    fn read_lm3630a_raw(&self) -> Option<(i32, i32, i32)> {
        let FrontlightBackend::Lm3630aDualChannel {
            led_path,
            leda_path,
            ledb_path,
            ..
        } = &self.backend
        else {
            return None;
        };
        Some((
            read_sysfs_int(led_path)?,
            read_sysfs_int(leda_path)?,
            read_sysfs_int(ledb_path)?,
        ))
    }

    /// Restores Momoji's frontlight brightness and warmth after waking from sleep.
    /// Waits for MTK I2C LED driver PM resume and retries a failed raw readback once.
    pub fn resume_frontlight(&mut self, snap: FrontlightSnapshot) {
        let has_frontlight = match &self.backend {
            FrontlightBackend::Lm3630aDualChannel { .. } => true,
            FrontlightBackend::DualAxis { brightness, warmth } => {
                brightness.is_some() || warmth.is_some()
            }
        };
        if has_frontlight {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        if let FrontlightBackend::Lm3630aDualChannel {
            max_leda, max_ledb, ..
        } = self.backend.clone()
        {
            self.cached_brightness = snap.brightness_pct;
            self.cached_warmth = snap.warmth_pct;
            let target = snapshot_lm3630a_raw(snap, max_leda, max_ledb);
            self.write_lm3630a_snapshot(target, true);
            if self.read_lm3630a_raw() != Some(target) {
                eprintln!(
                    "[hw] resume_frontlight readback mismatch (got={:?}, expected={:?}); retrying after 150ms",
                    self.read_lm3630a_raw(), target
                );
                std::thread::sleep(std::time::Duration::from_millis(150));
                self.write_lm3630a_snapshot(target, true);
            }
        } else {
            self.apply_axis_snapshot(snap);
        }
        self.refresh_cached_frontlight();
        eprintln!(
            "[hw] resume_frontlight: target=(b={}%, w={}%) -> actual=(b={}%, w={}%)",
            snap.brightness_pct, snap.warmth_pct, self.cached_brightness, self.cached_warmth
        );
    }

    fn write_lm3630a_snapshot(&mut self, target: (i32, i32, i32), force_led: bool) {
        if let FrontlightBackend::Lm3630aDualChannel {
            led_path,
            leda_path,
            ledb_path,
            ..
        } = &self.backend
        {
            let current_led = read_sysfs_int(led_path).unwrap_or(0);
            let success = write_lm3630a_ordered(
                led_path,
                leda_path,
                ledb_path,
                current_led,
                target.0,
                target.1,
                target.2,
                force_led,
                write_sysfs_int,
            );
            self.modified = true;
            if success {
                self.last_written_raw = Some(target);
                self.off_cached_raw = None;
            }
        }
    }

    fn apply_axis_snapshot(&mut self, snap: FrontlightSnapshot) {
        if let FrontlightBackend::DualAxis { brightness, warmth } = self.backend.clone() {
            if self.warmth_modified {
                if let Some(axis) = warmth {
                    if let Some(raw) = snap.warmth_raw {
                        if let Err(e) = write_sysfs_int(&axis.path, raw) {
                            eprintln!(
                                "[hw] Failed restoring warmth raw={} to {}: {}",
                                raw,
                                axis.path.display(),
                                e
                            );
                        } else {
                            self.modified = true;
                        }
                    }
                }
            }
            if self.brightness_modified {
                if let Some(axis) = brightness {
                    let raw = snap
                        .brightness_raw
                        .unwrap_or_else(|| axis.pct_to_raw(snap.brightness_pct));
                    if let Err(e) = write_sysfs_int(&axis.path, raw) {
                        eprintln!(
                            "[hw] Failed restoring brightness raw={} to {}: {}",
                            raw,
                            axis.path.display(),
                            e
                        );
                    } else {
                        self.modified = true;
                    }
                }
            }
        }
    }

    /// Restores Nickel's original frontlight register values snapshotted at daemon startup
    /// so Momoji's brightness/warmth memory remains independent from native reading.
    pub fn restore_initial_frontlight(&mut self) {
        if !self.modified {
            return;
        }
        if matches!(self.backend, FrontlightBackend::Lm3630aDualChannel { .. }) {
            let target = if self.initial_snapshot.led_raw == Some(0) {
                (0, 0, 0)
            } else {
                snapshot_lm3630a_raw(
                    self.initial_snapshot,
                    match &self.backend {
                        FrontlightBackend::Lm3630aDualChannel { max_leda, .. } => *max_leda,
                        _ => 251,
                    },
                    match &self.backend {
                        FrontlightBackend::Lm3630aDualChannel { max_ledb, .. } => *max_ledb,
                        _ => 254,
                    },
                )
            };
            self.cached_brightness = if target.0 == 0 {
                0
            } else {
                self.initial_snapshot.brightness_pct
            };
            self.cached_warmth = self.initial_snapshot.warmth_pct;
            self.write_lm3630a_snapshot(target, true);
        } else if let FrontlightBackend::DualAxis { brightness, warmth } = self.backend.clone() {
            if self.warmth_modified {
                if let (Some(axis), Some(raw)) = (warmth, self.initial_snapshot.warmth_raw) {
                    if let Err(e) = write_sysfs_int(&axis.path, raw) {
                        eprintln!(
                            "[hw] Failed restoring native warmth raw={} to {}: {}",
                            raw,
                            axis.path.display(),
                            e
                        );
                    }
                }
            }
            if self.brightness_modified {
                if let (Some(axis), Some(raw)) = (brightness, self.initial_snapshot.brightness_raw)
                {
                    if let Err(e) = write_sysfs_int(&axis.path, raw) {
                        eprintln!(
                            "[hw] Failed restoring native brightness raw={} to {}: {}",
                            raw,
                            axis.path.display(),
                            e
                        );
                    }
                }
            }
        }
        self.modified = false;
        self.brightness_modified = false;
        self.warmth_modified = false;
        self.refresh_cached_frontlight();
    }

    fn read_battery(&self) -> (u8, bool) {
        let pct = self
            .battery_capacity
            .as_ref()
            .and_then(|p| read_sysfs_int(p))
            .map(|v| v.clamp(0, 100) as u8)
            .unwrap_or(0xFF);
        let charging = self
            .battery_status
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|s| s.trim().eq_ignore_ascii_case("Charging"))
            .unwrap_or(false);
        (pct, charging)
    }

    pub fn read_battery_telemetry(&self) -> BatteryTelemetry {
        let (capacity_pct, is_charging) = self.read_battery();
        let supply_dir = self.battery_capacity.as_deref().and_then(Path::parent);
        let voltage_uv = supply_dir.and_then(|dir| read_sysfs_i64(&dir.join("voltage_now")));
        let current_ua = supply_dir.and_then(|dir| read_sysfs_i64(&dir.join("current_now")));
        BatteryTelemetry {
            capacity_pct,
            is_charging,
            voltage_uv,
            current_ua,
        }
    }

    pub fn read_state(&mut self) -> DeviceState {
        self.refresh_cached_frontlight();
        let (battery_pct, is_charging) = self.read_battery();
        let (has_brightness, has_warmth) = match &self.backend {
            FrontlightBackend::Lm3630aDualChannel { .. } => (true, true),
            FrontlightBackend::DualAxis { brightness, warmth } => {
                (brightness.is_some(), warmth.is_some())
            }
        };
        DeviceState {
            brightness: self.cached_brightness,
            warmth: self.cached_warmth,
            battery_pct,
            has_brightness,
            has_warmth,
            is_charging,
        }
    }
}

pub trait HardwareBackend {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>);
    fn read_state(&mut self) -> DeviceState;
}

impl HardwareBackend for KoboHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        KoboHardware::set_frontlight(self, brightness, warmth);
    }

    fn read_state(&mut self) -> DeviceState {
        KoboHardware::read_state(self)
    }
}

const LM3630A_ANCHORS: [(u8, f64, f64); 6] = [
    (1, 48.0, 54.0),
    (10, 130.0, 131.0),
    (30, 178.0, 180.0),
    (50, 202.0, 205.0),
    (70, 221.0, 224.0),
    (100, 251.0, 254.0),
];

pub fn relative_total_current(leda: i32, ledb: i32) -> f64 {
    let ia = if leda > 0 {
        ((leda as f64 - 251.0) / 36.0).exp()
    } else {
        0.0
    };
    let ib = if ledb > 0 {
        ((ledb as f64 - 254.0) / 36.0).exp()
    } else {
        0.0
    };
    ia + ib
}

fn lm3630a_mix(brightness_pct: u8, warmth_pct: u8, max_leda: i32, max_ledb: i32) -> (i32, i32) {
    if brightness_pct == 0 {
        return (0, 0);
    }

    let x = (brightness_pct.min(100) as f64).ln();
    let (a0, b0) = if brightness_pct <= LM3630A_ANCHORS[0].0 {
        (LM3630A_ANCHORS[0].1, LM3630A_ANCHORS[0].2)
    } else if brightness_pct >= LM3630A_ANCHORS[LM3630A_ANCHORS.len() - 1].0 {
        let last = LM3630A_ANCHORS[LM3630A_ANCHORS.len() - 1];
        (last.1, last.2)
    } else {
        let pair = LM3630A_ANCHORS
            .windows(2)
            .find(|pair| brightness_pct >= pair[0].0 && brightness_pct <= pair[1].0)
            .expect("brightness lies between empirical anchors");
        let x0 = (pair[0].0 as f64).ln();
        let x1 = (pair[1].0 as f64).ln();
        let fraction = (x - x0) / (x1 - x0);
        (
            pair[0].1 + (pair[1].1 - pair[0].1) * fraction,
            pair[0].2 + (pair[1].2 - pair[0].2) * fraction,
        )
    };

    let t = warmth_pct.min(100) as f64 / 100.0;
    let mut leda = if warmth_pct >= 100 {
        0
    } else {
        (a0 + 36.0 * (1.0 - t).ln()).round().clamp(0.0, a0) as i32
    }
    .clamp(0, 251.min(max_leda));
    let mut ledb = if warmth_pct == 0 {
        0
    } else {
        (b0 + 36.0 * t.ln()).round().clamp(0.0, b0) as i32
    }
    .clamp(0, 254.min(max_ledb));
    while relative_total_current(leda, ledb) > 1.08 {
        let current_a = if leda > 0 {
            ((leda as f64 - 251.0) / 36.0).exp()
        } else {
            0.0
        };
        let current_b = if ledb > 0 {
            ((ledb as f64 - 254.0) / 36.0).exp()
        } else {
            0.0
        };
        if leda > 0 && (ledb == 0 || current_a >= current_b) {
            leda -= 1;
        } else if ledb > 0 {
            ledb -= 1;
        } else {
            break;
        }
    }
    (leda, ledb)
}

fn infer_warmth_pct(leda: i32, ledb: i32) -> u8 {
    if ledb <= 0 {
        return 0;
    }
    if leda <= 0 {
        return 100;
    }
    let ia = ((leda as f64 - 251.0) / 36.0).exp();
    let ib = ((ledb as f64 - 254.0) / 36.0).exp();
    (100.0 * ib / (ia + ib)).round().clamp(0.0, 100.0) as u8
}

fn snapshot_lm3630a_raw(snap: FrontlightSnapshot, max_leda: i32, max_ledb: i32) -> (i32, i32, i32) {
    let led = snap
        .led_raw
        .or(snap.brightness_raw)
        .unwrap_or(snap.brightness_pct as i32);
    if led <= 0 {
        return (0, 0, 0);
    }
    let (mix_a, mix_b) = lm3630a_mix(snap.brightness_pct, snap.warmth_pct, max_leda, max_ledb);
    (
        led,
        snap.leda_raw.unwrap_or(mix_a).clamp(0, 251.min(max_leda)),
        snap.ledb_raw.unwrap_or(mix_b).clamp(0, 254.min(max_ledb)),
    )
}

// The three sysfs paths and the current/target register values are
// written in a fixed hardware order; grouping them would not simplify
// the single ordered-write call site.
#[allow(clippy::too_many_arguments)]
fn write_lm3630a_ordered<F>(
    led_path: &Path,
    leda_path: &Path,
    ledb_path: &Path,
    current_led: i32,
    target_led: i32,
    target_leda: i32,
    target_ledb: i32,
    force_led: bool,
    mut write: F,
) -> bool
where
    F: FnMut(&Path, i32) -> std::io::Result<()>,
{
    let mut success = true;
    let mut apply = |path: &Path, value: i32| {
        if let Err(error) = write(path, value) {
            eprintln!(
                "[hw] Failed writing raw={} to {}: {}",
                value,
                path.display(),
                error
            );
            success = false;
        }
    };

    if target_led == 0 {
        apply(leda_path, 0);
        apply(ledb_path, 0);
        apply(led_path, 0);
    } else {
        if force_led || current_led != target_led {
            apply(led_path, target_led);
        }
        apply(leda_path, target_leda.clamp(0, 251));
        apply(ledb_path, target_ledb.clamp(0, 254));
    }
    success
}

fn read_sysfs_int(path: &Path) -> Option<i32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i32>().ok()
}

fn read_sysfs_i64(path: &Path) -> Option<i64> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i64>().ok()
}

fn write_sysfs_int(path: &Path, val: i32) -> std::io::Result<()> {
    fs::write(path, format!("{}\n", val))
}

fn detect_lm3630a_backend_at(root: &Path) -> Option<FrontlightBackend> {
    let read_channel = |name: &str| -> Option<(PathBuf, i32, i32)> {
        let directory = root.join("class/backlight").join(name);
        let brightness = directory.join("brightness");
        let raw = read_sysfs_int(&brightness)?;
        let max = fs::read_to_string(directory.join("max_brightness"))
            .ok()?
            .trim()
            .parse::<i32>()
            .ok()?;
        (max > 0 && raw >= 0 && raw <= max).then_some((brightness, max, raw))
    };
    let (led_path, max_led, _) = read_channel("lm3630a_led")?;
    let (leda_path, max_leda, _) = read_channel("lm3630a_leda")?;
    let (ledb_path, max_ledb, _) = read_channel("lm3630a_ledb")?;
    Some(FrontlightBackend::Lm3630aDualChannel {
        led_path,
        leda_path,
        ledb_path,
        max_led,
        max_leda,
        max_ledb,
    })
}

#[derive(Default)]
struct AxisOverrides {
    path: Option<PathBuf>,
    max: Option<String>,
    inverted: Option<bool>,
}

impl AxisOverrides {
    fn from_env(path_key: &str, max_key: &str, inverted_key: &str) -> Self {
        let path = env::var_os(path_key).map(PathBuf::from);
        let max = match env::var(max_key) {
            Ok(value) => Some(value),
            Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => {
                eprintln!("[hw] {max_key} must be valid UTF-8; the axis override will be rejected");
                Some(String::new())
            }
        };
        if let Some(configured) = max.as_deref() {
            if !matches!(configured.parse::<i32>(), Ok(value) if value > 0) {
                eprintln!(
                    "[hw] Invalid {max_key}={configured:?}; expected a positive integer, so an axis using this override will be disabled"
                );
            }
            if path.is_none() {
                eprintln!("[hw] {max_key} has no effect without {path_key}; using automatic axis detection");
            }
        }
        Self {
            path,
            max,
            inverted: crate::sys_util::env_bool(inverted_key),
        }
    }
}

fn detect_brightness_axis_at(root: &Path, overrides: &AxisOverrides) -> Option<SysfsAxis> {
    if let Some(path) = &overrides.path {
        let inverted = overrides.inverted.unwrap_or(false);
        let axis = validated_axis(path.clone(), overrides.max.as_deref(), 100, inverted);
        match &axis {
            Some(valid) => eprintln!(
                "[hw] Brightness override active: path={} max={} inverted={}",
                valid.path.display(),
                valid.max_val,
                valid.inverted
            ),
            None => eprintln!(
                "[hw] Brightness override rejected; axis disabled without automatic fallback: path={} configured_max={:?} inverted={}",
                path.display(),
                overrides.max,
                inverted
            ),
        }
        return axis;
    }

    // This is the documented Clara BW master; do not let model fallbacks preempt it.
    let candidates = [
        root.join("class/backlight/lm3630a_led/brightness"),
        root.join("class/leds/aw99703-bl_FL1/brightness"),
    ];
    for path in candidates {
        if let Some(axis) = validated_axis(path, None, 100, false) {
            return Some(axis);
        }
    }

    let backlights = root.join("class/backlight");
    let mut candidates: Vec<PathBuf> = fs::read_dir(backlights)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("brightness"))
        .filter(|path| !is_excluded_brightness_path(path, root))
        .collect();
    candidates.sort();

    candidates
        .into_iter()
        .find_map(|path| validated_axis(path, None, 100, false))
}

fn is_excluded_brightness_path(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let components: Vec<_> = relative.components().collect();
    components.len() >= 4
        && components[0].as_os_str() == "class"
        && (components[1].as_os_str() == "backlight" && components[2].as_os_str() == "mxc_msp430.0"
            || components[1].as_os_str() == "backlight"
                && matches!(
                    components[2].as_os_str().to_str(),
                    Some("lm3630a_leda" | "lm3630a_ledb")
                ))
}

fn detect_warmth_axis_at(_root: &Path, overrides: &AxisOverrides) -> Option<SysfsAxis> {
    if let Some(path) = &overrides.path {
        let inverted = overrides.inverted.unwrap_or(true);
        let axis = match overrides.max.as_deref() {
            Some(configured) => configured
                .parse::<i32>()
                .ok()
                .filter(|max| *max > 0)
                .and_then(|max_val| validated_axis_with_max(path.clone(), max_val, inverted)),
            None => validated_axis_with_max(path.clone(), 10, inverted),
        };
        match &axis {
            Some(valid) => eprintln!(
                "[hw] Warmth override active: path={} max={} inverted={}",
                valid.path.display(),
                valid.max_val,
                valid.inverted
            ),
            None => eprintln!(
                "[hw] Warmth override rejected; axis disabled without automatic fallback: path={} configured_max={:?} inverted={}",
                path.display(),
                overrides.max,
                inverted
            ),
        }
        return axis;
    }

    // No color attribute is automatically selected without verified hardware semantics.
    // In particular, the Clara BW spec does not establish a warmth control path.
    None
}

fn validated_axis(
    path: PathBuf,
    max_override: Option<&str>,
    default_max: i32,
    inverted: bool,
) -> Option<SysfsAxis> {
    let max_val = if let Some(configured) = max_override {
        configured.parse::<i32>().ok().filter(|max| *max > 0)?
    } else {
        read_sibling_max(&path)?.unwrap_or(default_max)
    };
    validated_axis_with_max(path, max_val, inverted)
}

fn validated_axis_with_max(path: PathBuf, max_val: i32, inverted: bool) -> Option<SysfsAxis> {
    let raw = read_sysfs_int(&path)?;
    if raw < 0 {
        return None;
    }
    if max_val <= 0 || raw > max_val {
        return None;
    }

    Some(SysfsAxis {
        path,
        min_val: 0,
        max_val,
        inverted,
    })
}

fn read_sibling_max(path: &Path) -> Option<Option<i32>> {
    let max_path = path.parent()?.join("max_brightness");
    match fs::read_to_string(max_path) {
        Ok(text) => {
            let value = text.trim().parse::<i32>().ok()?;
            (value > 0).then_some(Some(value))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

fn detect_battery_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let preferred = [
        "/sys/class/power_supply/battery",
        "/sys/class/power_supply/bd71827_bat",
        "/sys/class/power_supply/mc13892_bat",
    ];
    for dir in preferred {
        let cap = PathBuf::from(dir).join("capacity");
        if cap.exists() {
            let status = PathBuf::from(dir).join("status");
            return (Some(cap), if status.exists() { Some(status) } else { None });
        }
    }

    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let cap = entry.path().join("capacity");
            if cap.exists() {
                let status = entry.path().join("status");
                return (Some(cap), if status.exists() { Some(status) } else { None });
            }
        }
    }
    (None, None)
}

/// Puts the Kobo into Linux Suspend-to-RAM ("mem"). Blocks until woken by power button / hardware IRQ.
/// Retries briefly if the kernel temporarily rejects suspend (e.g. EBUSY while EPDC/Wi-Fi settles).
pub fn suspend_to_ram() -> std::io::Result<()> {
    let ext_path = Path::new("/sys/power/state-extended");
    let has_ext = ext_path.exists();
    if has_ext {
        let _ = fs::write(ext_path, "1\n");
    }
    let mut last_err = None;
    for attempt in 0..3 {
        match fs::write("/sys/power/state", "mem\n") {
            Ok(()) => {
                if has_ext {
                    let _ = fs::write(ext_path, "0\n");
                }
                return Ok(());
            }
            Err(e) => {
                eprintln!(
                    "[sleep] /sys/power/state attempt {} failed: {}",
                    attempt + 1,
                    e
                );
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
            }
        }
    }
    if has_ext {
        let _ = fs::write(ext_path, "0\n");
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("suspend failed")))
}

#[cfg(test)]
mod tests;
