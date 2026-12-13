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

    /// Turns off the frontlight for Momoji sleep and returns an exact snapshot
    /// (percentage + raw register values) to restore on wake, without overwriting
    /// Nickel's initial startup snapshot.
    pub fn suspend_frontlight(&mut self) -> FrontlightSnapshot {
        let brightness_raw = self
            .brightness
            .as_ref()
            .and_then(|a| read_sysfs_int(&a.path));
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

    /// Restores Momoji's frontlight brightness and warmth after waking from sleep.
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
    /// so Momoji's brightness/warmth memory remains independent from native reading.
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

#[derive(Default)]
struct AxisOverrides {
    path: Option<PathBuf>,
    max: Option<String>,
    inverted: Option<bool>,
}

impl AxisOverrides {
    fn from_env(path_key: &str, max_key: &str, inverted_key: &str) -> Self {
        Self {
            path: env::var(path_key).ok().map(PathBuf::from),
            max: env::var(max_key).ok(),
            inverted: env_bool(inverted_key),
        }
    }
}

fn detect_brightness_axis() -> Option<SysfsAxis> {
    detect_brightness_axis_at(
        Path::new("/sys"),
        &AxisOverrides::from_env(
            "MOMOJI_BRIGHTNESS_PATH",
            "MOMOJI_BRIGHTNESS_MAX",
            "MOMOJI_BRIGHTNESS_INVERTED",
        ),
    )
}

fn detect_brightness_axis_at(root: &Path, overrides: &AxisOverrides) -> Option<SysfsAxis> {
    if let Some(path) = &overrides.path {
        return validated_axis(
            path.clone(),
            overrides.max.as_deref(),
            100,
            overrides.inverted.unwrap_or(false),
        );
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

fn detect_warmth_axis() -> Option<SysfsAxis> {
    detect_warmth_axis_at(
        Path::new("/sys"),
        &AxisOverrides::from_env(
            "MOMOJI_WARMTH_PATH",
            "MOMOJI_WARMTH_MAX",
            "MOMOJI_WARMTH_INVERTED",
        ),
    )
}

fn detect_warmth_axis_at(_root: &Path, overrides: &AxisOverrides) -> Option<SysfsAxis> {
    if let Some(path) = &overrides.path {
        let max_val = match overrides.max.as_deref() {
            Some(configured) => configured.parse::<i32>().ok().filter(|max| *max > 0)?,
            None => 10,
        };
        return validated_axis_with_max(path.clone(), max_val, overrides.inverted.unwrap_or(true));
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
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "suspend failed")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_sysfs() -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("momoji_hw_test_{}_{}", std::process::id(), id));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_attribute(root: &Path, relative_path: &str, value: &str) -> PathBuf {
        let path = root.join(relative_path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, value).unwrap();
        path
    }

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
    fn brightness_prefers_clara_bw_master_and_never_uses_inactive_or_channel_nodes() {
        let root = temp_sysfs();
        write_attribute(&root, "class/backlight/mxc_msp430.0/brightness", "47\n");
        write_attribute(
            &root,
            "class/backlight/mxc_msp430.0/max_brightness",
            "100\n",
        );
        write_attribute(&root, "class/backlight/lm3630a_led/brightness", "0\n");
        write_attribute(&root, "class/backlight/lm3630a_led/max_brightness", "100\n");
        write_attribute(&root, "class/leds/aw99703-bl_FL1/brightness", "20\n");
        write_attribute(&root, "class/backlight/lm3630a_leda/brightness", "80\n");
        write_attribute(&root, "class/backlight/lm3630a_ledb/brightness", "90\n");

        let axis = detect_brightness_axis_at(&root, &AxisOverrides::default()).unwrap();
        assert_eq!(
            axis.path,
            root.join("class/backlight/lm3630a_led/brightness")
        );
        assert_eq!(axis.max_val, 100);
        assert_eq!(read_sysfs_int(&axis.path), Some(0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn brightness_rejects_mxc_even_when_it_is_the_only_candidate() {
        let root = temp_sysfs();
        write_attribute(&root, "class/backlight/mxc_msp430.0/brightness", "40\n");
        write_attribute(
            &root,
            "class/backlight/mxc_msp430.0/max_brightness",
            "100\n",
        );

        assert!(detect_brightness_axis_at(&root, &AxisOverrides::default()).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn brightness_rejects_invalid_attributes_and_ranges() {
        let root = temp_sysfs();
        let cases = [
            ("bad_max", "10\n", "0\n"),
            ("negative_max", "10\n", "-1\n"),
            ("nonnumeric_max", "10\n", "invalid\n"),
            ("text_current", "not-a-number\n", "100\n"),
            ("above_max", "11\n", "10\n"),
        ];
        for (device, current, max) in cases {
            write_attribute(
                &root,
                &format!("class/backlight/{device}/brightness"),
                current,
            );
            write_attribute(
                &root,
                &format!("class/backlight/{device}/max_brightness"),
                max,
            );
        }
        assert!(detect_brightness_axis_at(&root, &AxisOverrides::default()).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generic_brightness_fallback_is_sorted_and_skips_led_channels() {
        let root = temp_sysfs();
        write_attribute(&root, "class/backlight/zeta/brightness", "5\n");
        write_attribute(&root, "class/backlight/alpha/brightness", "6\n");
        write_attribute(&root, "class/backlight/lm3630a_leda/brightness", "7\n");
        write_attribute(&root, "class/backlight/lm3630a_ledb/brightness", "8\n");

        let axis = detect_brightness_axis_at(&root, &AxisOverrides::default()).unwrap();
        assert_eq!(axis.path, root.join("class/backlight/alpha/brightness"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_brightness_override_wins_and_invalid_configuration_fails_safely() {
        let root = temp_sysfs();
        let master = write_attribute(&root, "class/backlight/lm3630a_led/brightness", "50\n");
        let custom = write_attribute(&root, "custom/brightness", "12\n");
        let overrides = AxisOverrides {
            path: Some(custom.clone()),
            max: Some("24".to_owned()),
            inverted: Some(true),
        };
        let axis = detect_brightness_axis_at(&root, &overrides).unwrap();
        assert_eq!(axis.path, custom);
        assert_eq!(axis.max_val, 24);
        assert!(axis.inverted);

        let invalid = AxisOverrides {
            path: Some(axis.path.clone()),
            max: Some("0".to_owned()),
            inverted: None,
        };
        assert!(detect_brightness_axis_at(&root, &invalid).is_none());
        let invalid_current = AxisOverrides {
            path: Some(master),
            max: Some("invalid".to_owned()),
            inverted: None,
        };
        assert!(detect_brightness_axis_at(&root, &invalid_current).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn warmth_detection_does_not_infer_arbitrary_or_mxc_color_attributes() {
        let root = temp_sysfs();
        write_attribute(&root, "class/backlight/mxc_msp430.0/color", "5\n");
        write_attribute(&root, "class/leds/unrelated-led/color", "5\n");
        write_attribute(&root, "class/backlight/lm3630a_led/color", "5\n");

        assert!(detect_warmth_axis_at(&root, &AxisOverrides::default()).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_warmth_override_is_validated_and_keeps_configured_range_and_inversion() {
        let root = temp_sysfs();
        let path = write_attribute(&root, "custom/color", "4\n");
        let overrides = AxisOverrides {
            path: Some(path.clone()),
            max: Some("12".to_owned()),
            inverted: Some(false),
        };
        let axis = detect_warmth_axis_at(&root, &overrides).unwrap();
        assert_eq!(axis.path, path);
        assert_eq!(axis.max_val, 12);
        assert!(!axis.inverted);

        fs::write(&axis.path, "not-a-number\n").unwrap();
        assert!(detect_warmth_axis_at(&root, &overrides).is_none());
        fs::write(&axis.path, "13\n").unwrap();
        assert!(detect_warmth_axis_at(&root, &overrides).is_none());
        let invalid_max = AxisOverrides {
            path: Some(axis.path),
            max: Some("-1".to_owned()),
            inverted: Some(true),
        };
        assert!(detect_warmth_axis_at(&root, &invalid_max).is_none());

        let path = write_attribute(&root, "custom/default-range", "10\n");
        write_attribute(&root, "custom/max_brightness", "20\n");
        let default_range = AxisOverrides {
            path: Some(path),
            max: None,
            inverted: None,
        };
        assert_eq!(
            detect_warmth_axis_at(&root, &default_range)
                .unwrap()
                .max_val,
            10
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_initial_frontlight_restores_modified_axes_only() {
        let dir = temp_sysfs();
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

        // If never modified by Momoji, external changes are untouched on restore
        fs::write(&b_path, "22\n").unwrap();
        hw.restore_initial_frontlight();
        assert_eq!(read_sysfs_int(&b_path), Some(22));
        assert_eq!(read_sysfs_int(&w_path), Some(8));

        // After Momoji modifies brightness & warmth, sleep turns off light and wake restores Momoji's level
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

    #[test]
    fn unreadable_warmth_is_not_written_during_suspend_or_resume() {
        let dir = temp_sysfs();
        let b_path = write_attribute(&dir, "brightness", "40\n");
        let w_path = write_attribute(&dir, "color", "6\n");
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

        fs::remove_file(&w_path).unwrap();
        let snapshot = hw.suspend_frontlight();
        assert_eq!(snapshot.warmth_raw, None);
        hw.resume_frontlight(snapshot);
        assert!(!w_path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
