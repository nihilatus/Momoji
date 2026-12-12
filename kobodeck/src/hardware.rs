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
        let effective = if self.inverted { 100 - clamped } else { clamped };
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
}

pub struct KoboHardware {
    brightness: Option<SysfsAxis>,
    warmth: Option<SysfsAxis>,
    battery_capacity: Option<PathBuf>,
    battery_status: Option<PathBuf>,
    cached_brightness: u8,
    cached_warmth: u8,
    initial_brightness_raw: Option<i32>,
    initial_warmth_raw: Option<i32>,
    brightness_modified: bool,
    warmth_modified: bool,
}

impl KoboHardware {
    pub fn detect() -> Self {
        let brightness = detect_brightness_axis();
        let warmth = detect_warmth_axis();
        let (battery_capacity, battery_status) = detect_battery_paths();
        Self::from_axes(brightness, warmth, battery_capacity, battery_status)
    }

    fn from_axes(
        brightness: Option<SysfsAxis>,
        warmth: Option<SysfsAxis>,
        battery_capacity: Option<PathBuf>,
        battery_status: Option<PathBuf>,
    ) -> Self {
        let initial_brightness_raw = brightness.as_ref().and_then(|a| read_sysfs_int(&a.path));
        let initial_warmth_raw = warmth.as_ref().and_then(|a| read_sysfs_int(&a.path));

        let mut hw = Self {
            brightness,
            warmth,
            battery_capacity,
            battery_status,
            cached_brightness: 0,
            cached_warmth: 0,
            initial_brightness_raw,
            initial_warmth_raw,
            brightness_modified: false,
            warmth_modified: false,
        };
        hw.refresh_cached_frontlight();
        hw
    }

    pub fn print_probe_report(&self) {
        match &self.brightness {
            Some(b) => println!(
                "BL: {} ({}..={}, {}%)",
                b.path.display(),
                b.min_val,
                b.max_val,
                self.cached_brightness
            ),
            None => println!("BL: none"),
        }
        match &self.warmth {
            Some(w) => println!(
                "WL: {} ({}..={}, inv={}, {}%)",
                w.path.display(),
                w.min_val,
                w.max_val,
                w.inverted,
                self.cached_warmth
            ),
            None => println!("WL: none"),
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
        if let Some(axis) = &self.brightness {
            if let Some(raw) = read_sysfs_int(&axis.path) {
                self.cached_brightness = axis.raw_to_pct(raw);
            }
        }
        if let Some(axis) = &self.warmth {
            if let Some(raw) = read_sysfs_int(&axis.path) {
                self.cached_warmth = axis.raw_to_pct(raw);
            }
        }
    }

    pub fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        // Apply warmth (color mixer) before brightness so dual-LED drivers
        // (aw99703-bl_FL1 / lm3630a_led) power on with the intended color ratio.
        if let Some(w_pct) = warmth {
            let clamped = w_pct.min(100);
            self.cached_warmth = clamped;
            if let Some(axis) = &self.warmth {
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
                    self.warmth_modified = true;
                }
            }
        }

        if let Some(b_pct) = brightness {
            let clamped = b_pct.min(100);
            self.cached_brightness = clamped;
            if let Some(axis) = &self.brightness {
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
                    self.brightness_modified = true;
                }
            }
        }

        // Re-read hardware registers where readable so UI mirrors actual quantized steps.
        self.refresh_cached_frontlight();
    }

    /// Turns off the frontlight for KoboDeck sleep and returns an exact snapshot
    /// (percentage + raw register values) to restore on wake, without overwriting
    /// Nickel's initial startup snapshot.
    pub fn suspend_frontlight(&mut self) -> FrontlightSnapshot {
        let brightness_raw = self.brightness.as_ref().and_then(|a| read_sysfs_int(&a.path));
        let warmth_raw = self.warmth.as_ref().and_then(|a| read_sysfs_int(&a.path));
        if let (Some(axis), Some(raw)) = (&self.brightness, brightness_raw) {
            self.cached_brightness = axis.raw_to_pct(raw);
        }
        if let (Some(axis), Some(raw)) = (&self.warmth, warmth_raw) {
            self.cached_warmth = axis.raw_to_pct(raw);
        }
        let snap = FrontlightSnapshot {
            brightness_pct: self.cached_brightness,
            brightness_raw,
            warmth_pct: self.cached_warmth,
            warmth_raw,
        };
        eprintln!(
            "[hw] suspend_frontlight: saved b={}% (raw={:?}), w={}% (raw={:?})",
            snap.brightness_pct, snap.brightness_raw, snap.warmth_pct, snap.warmth_raw
        );
        if let Some(axis) = &self.brightness {
            let raw_off = axis.pct_to_raw(0);
            if let Err(e) = write_sysfs_int(&axis.path, raw_off) {
                eprintln!("[hw] Failed turning off frontlight for sleep: {}", e);
            } else {
                self.brightness_modified = true;
            }
        }
        snap
    }

    fn apply_frontlight_snapshot(&mut self, snap: FrontlightSnapshot) -> Option<i32> {
        // Restore warmth only if it was readable or explicitly modified, avoiding clobbering
        // write-only/unreadable warmth registers with a default 0.
        if let Some(axis) = &self.warmth {
            let target_w_raw = if let Some(raw) = snap.warmth_raw {
                Some(raw)
            } else if self.warmth_modified {
                Some(axis.pct_to_raw(snap.warmth_pct))
            } else {
                None
            };
            if let Some(raw) = target_w_raw {
                if let Err(e) = write_sysfs_int(&axis.path, raw) {
                    eprintln!(
                        "[hw] Failed restoring warmth raw={} to {}: {}",
                        raw,
                        axis.path.display(),
                        e
                    );
                } else {
                    self.warmth_modified = true;
                }
            }
        }

        if let Some(axis) = &self.brightness {
            let target_b_raw = snap
                .brightness_raw
                .unwrap_or_else(|| axis.pct_to_raw(snap.brightness_pct));
            if let Err(e) = write_sysfs_int(&axis.path, target_b_raw) {
                eprintln!(
                    "[hw] Failed restoring brightness raw={} to {}: {}",
                    target_b_raw,
                    axis.path.display(),
                    e
                );
            } else {
                self.brightness_modified = true;
            }
            return Some(target_b_raw);
        }
        None
    }

    /// Restores KoboDeck's frontlight brightness and warmth after waking from sleep.
    /// Waits briefly for MTK I2C LED driver PM resume, writes warmth before brightness,
    /// and verifies readback with one retry if the kernel overwrote the initial write.
    pub fn resume_frontlight(&mut self, snap: FrontlightSnapshot) {
        if self.brightness.is_some() || self.warmth.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let target_b_raw = self.apply_frontlight_snapshot(snap);

        if let (Some(axis), Some(expected_raw)) = (&self.brightness, target_b_raw) {
            let readback = read_sysfs_int(&axis.path);
            if readback != Some(expected_raw) {
                eprintln!(
                    "[hw] resume_frontlight readback mismatch (got={:?}, expected={}); retrying after 150ms",
                    readback, expected_raw
                );
                std::thread::sleep(std::time::Duration::from_millis(150));
                let _ = self.apply_frontlight_snapshot(snap);
            }
        }

        self.refresh_cached_frontlight();
        eprintln!(
            "[hw] resume_frontlight: target=(b={}% raw={:?}, w={}% raw={:?}) -> actual=(b={}%, w={}%)",
            snap.brightness_pct,
            snap.brightness_raw,
            snap.warmth_pct,
            snap.warmth_raw,
            self.cached_brightness,
            self.cached_warmth
        );
    }

    /// Restores Nickel's original frontlight register values snapshotted at daemon startup
    /// so KoboDeck's brightness/warmth memory remains independent from native reading.
    pub fn restore_initial_frontlight(&mut self) {
        if self.warmth_modified {
            if let (Some(axis), Some(raw)) = (&self.warmth, self.initial_warmth_raw) {
                match write_sysfs_int(&axis.path, raw) {
                    Ok(()) => {
                        eprintln!(
                            "[hw] Restored native warmth raw={} ({}%) to {}",
                            raw,
                            axis.raw_to_pct(raw),
                            axis.path.display()
                        );
                    }
                    Err(e) => {
                        eprintln!(
                            "[hw] Failed restoring native warmth raw={} to {}: {}",
                            raw,
                            axis.path.display(),
                            e
                        );
                    }
                }
            }
            self.warmth_modified = false;
        }

        if self.brightness_modified {
            if let (Some(axis), Some(raw)) = (&self.brightness, self.initial_brightness_raw) {
                match write_sysfs_int(&axis.path, raw) {
                    Ok(()) => {
                        eprintln!(
                            "[hw] Restored native brightness raw={} ({}%) to {}",
                            raw,
                            axis.raw_to_pct(raw),
                            axis.path.display()
                        );
                    }
                    Err(e) => {
                        eprintln!(
                            "[hw] Failed restoring native brightness raw={} to {}: {}",
                            raw,
                            axis.path.display(),
                            e
                        );
                    }
                }
            }
            self.brightness_modified = false;
        }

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

    pub fn read_state(&mut self) -> DeviceState {
        self.refresh_cached_frontlight();
        let (battery_pct, is_charging) = self.read_battery();
        DeviceState {
            brightness: self.cached_brightness,
            warmth: self.cached_warmth,
            battery_pct,
            has_brightness: self.brightness.is_some(),
            has_warmth: self.warmth.is_some(),
            is_charging,
        }
    }
}

fn read_sysfs_int(path: &Path) -> Option<i32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i32>().ok()
}

fn write_sysfs_int(path: &Path, val: i32) -> std::io::Result<()> {
    fs::write(path, format!("{}\n", val))
}

fn env_bool(key: &str) -> Option<bool> {
    let val = env::var(key).ok()?;
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn detect_brightness_axis() -> Option<SysfsAxis> {
    if let Ok(custom) = env::var("KOBODECK_BRIGHTNESS_PATH") {
        let p = PathBuf::from(custom);
        if p.exists() {
            let max_val = env::var("KOBODECK_BRIGHTNESS_MAX")
                .ok()
                .and_then(|v| v.parse::<i32>().ok())
                .or_else(|| read_sibling_max(&p))
                .unwrap_or(100);
            return Some(SysfsAxis {
                path: p,
                min_val: 0,
                max_val,
                inverted: env_bool("KOBODECK_BRIGHTNESS_INVERTED").unwrap_or(false),
            });
        }
    }

    // Known Kobo Clara BW (spaBW / MTK) and common Kobo backlight sysfs paths
    let candidates = [
        "/sys/class/backlight/mxc_msp430.0/brightness",
        "/sys/class/leds/aw99703-bl_FL1/brightness",
        "/sys/class/backlight/lm3630a_led/brightness",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            let max_val = read_sibling_max(&p).unwrap_or(100);
            return Some(SysfsAxis {
                path: p,
                min_val: 0,
                max_val,
                inverted: false,
            });
        }
    }

    // Generic fallback: first /sys/class/backlight/*/brightness
    if let Ok(entries) = fs::read_dir("/sys/class/backlight") {
        for entry in entries.flatten() {
            let p = entry.path().join("brightness");
            if p.exists() {
                let max_val = read_sibling_max(&p).unwrap_or(100);
                return Some(SysfsAxis {
                    path: p,
                    min_val: 0,
                    max_val,
                    inverted: false,
                });
            }
        }
    }

    None
}

fn detect_warmth_axis() -> Option<SysfsAxis> {
    if let Ok(custom) = env::var("KOBODECK_WARMTH_PATH") {
        let p = PathBuf::from(custom);
        if p.exists() {
            let max_val = env::var("KOBODECK_WARMTH_MAX")
                .ok()
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(10);
            return Some(SysfsAxis {
                path: p,
                min_val: 0,
                max_val,
                inverted: env_bool("KOBODECK_WARMTH_INVERTED").unwrap_or(true),
            });
        }
    }

    // Known Kobo Clara BW (spaBW / MTK) Natural Light mixer sysfs nodes:
    // Both lm3630a_led/color and aw99703-bl_FL1/color use 0..=10 with inverted scale
    // (10 = cool white, 0 = warm amber).
    let candidates = [
        ("/sys/class/backlight/lm3630a_led/color", 10, true),
        ("/sys/class/leds/aw99703-bl_FL1/color", 10, true),
        ("/sys/class/backlight/mxc_msp430.0/color", 10, true),
    ];
    for (path, default_max, default_inv) in candidates {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(SysfsAxis {
                path: p,
                min_val: 0,
                max_val: env::var("KOBODECK_WARMTH_MAX")
                    .ok()
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(default_max),
                inverted: env_bool("KOBODECK_WARMTH_INVERTED").unwrap_or(default_inv),
            });
        }
    }

    // Generic fallback: search /sys/class/backlight/*/color and /sys/class/leds/*/color
    for base in ["/sys/class/backlight", "/sys/class/leds"] {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                let p = entry.path().join("color");
                if p.exists() {
                    return Some(SysfsAxis {
                        path: p,
                        min_val: 0,
                        max_val: env::var("KOBODECK_WARMTH_MAX")
                            .ok()
                            .and_then(|v| v.parse::<i32>().ok())
                            .unwrap_or(10),
                        inverted: env_bool("KOBODECK_WARMTH_INVERTED").unwrap_or(true),
                    });
                }
            }
        }
    }

    None
}

fn read_sibling_max(brightness_path: &Path) -> Option<i32> {
    let max_path = brightness_path.parent()?.join("max_brightness");
    read_sysfs_int(&max_path).filter(|&v| v > 0)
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
                eprintln!("[sleep] /sys/power/state attempt {} failed: {}", attempt + 1, e);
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
    Err(last_err.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "suspend failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_axis_scaling() {
        let axis = SysfsAxis {
            path: PathBuf::from("/mock/brightness"),
            min_val: 0,
            max_val: 100,
            inverted: false,
        };
        assert_eq!(axis.pct_to_raw(0), 0);
        assert_eq!(axis.pct_to_raw(45), 45);
        assert_eq!(axis.pct_to_raw(100), 100);
        assert_eq!(axis.raw_to_pct(45), 45);

        let pwm_axis = SysfsAxis {
            path: PathBuf::from("/mock/pwm"),
            min_val: 0,
            max_val: 255,
            inverted: false,
        };
        assert_eq!(pwm_axis.pct_to_raw(0), 0);
        assert_eq!(pwm_axis.pct_to_raw(50), 128);
        assert_eq!(pwm_axis.pct_to_raw(100), 255);
        assert_eq!(pwm_axis.raw_to_pct(128), 50);
    }

    #[test]
    fn inverted_warmth_axis_scaling() {
        // Kobo Clara BW: 10 = cool white (0% warmth), 0 = warm amber (100% warmth)
        let axis = SysfsAxis {
            path: PathBuf::from("/mock/color"),
            min_val: 0,
            max_val: 10,
            inverted: true,
        };
        assert_eq!(axis.pct_to_raw(0), 10);
        assert_eq!(axis.pct_to_raw(50), 5);
        assert_eq!(axis.pct_to_raw(100), 0);
        assert_eq!(axis.raw_to_pct(10), 0);
        assert_eq!(axis.raw_to_pct(5), 50);
        assert_eq!(axis.raw_to_pct(0), 100);
    }

    #[test]
    fn restore_initial_frontlight_restores_modified_axes_only() {
        let dir = env::temp_dir().join(format!(
            "kobodeck_hw_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let b_path = dir.join("brightness");
        let w_path = dir.join("color");

        fs::write(&b_path, "15\n").unwrap();
        fs::write(&w_path, "8\n").unwrap();

        let mut hw = KoboHardware::from_axes(
            Some(SysfsAxis {
                path: b_path.clone(),
                min_val: 0,
                max_val: 100,
                inverted: false,
            }),
            Some(SysfsAxis {
                path: w_path.clone(),
                min_val: 0,
                max_val: 10,
                inverted: true,
            }),
            None,
            None,
        );

        assert_eq!(hw.cached_brightness, 15);
        assert_eq!(hw.cached_warmth, 20);

        // If never modified by KoboDeck, external changes are untouched on restore
        fs::write(&b_path, "22\n").unwrap();
        hw.restore_initial_frontlight();
        assert_eq!(read_sysfs_int(&b_path), Some(22));
        assert_eq!(read_sysfs_int(&w_path), Some(8));

        // After KoboDeck modifies brightness & warmth, sleep turns off light and wake restores KoboDeck's level
        hw.set_frontlight(Some(60), Some(80));
        assert_eq!(read_sysfs_int(&b_path), Some(60));
        assert_eq!(read_sysfs_int(&w_path), Some(2));

        let snap = hw.suspend_frontlight();
        assert_eq!((snap.brightness_pct, snap.warmth_pct), (60, 80));
        assert_eq!((snap.brightness_raw, snap.warmth_raw), (Some(60), Some(2)));
        assert_eq!(read_sysfs_int(&b_path), Some(0));

        hw.resume_frontlight(snap);
        assert_eq!(read_sysfs_int(&b_path), Some(60));
        assert_eq!(read_sysfs_int(&w_path), Some(2));

        // Exiting back to Nickel still restores Nickel's original snapshot (15 / raw 8)
        hw.restore_initial_frontlight();
        assert_eq!(read_sysfs_int(&b_path), Some(15));
        assert_eq!(read_sysfs_int(&w_path), Some(8));
        assert_eq!(hw.cached_brightness, 15);
        assert_eq!(hw.cached_warmth, 20);

        let _ = fs::remove_dir_all(&dir);
    }
}
