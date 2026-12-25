use super::power::read_sysfs_int;
use super::{FrontlightBackend, SysfsAxis};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn detect_lm3630a_backend_at(root: &Path) -> Option<FrontlightBackend> {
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
pub(super) struct AxisOverrides {
    pub(super) path: Option<PathBuf>,
    pub(super) max: Option<String>,
    pub(super) inverted: Option<bool>,
}

impl AxisOverrides {
    pub(super) fn from_env(path_key: &str, max_key: &str, inverted_key: &str) -> Self {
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

pub(super) fn detect_brightness_axis_at(
    root: &Path,
    overrides: &AxisOverrides,
) -> Option<SysfsAxis> {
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

pub(super) fn detect_warmth_axis_at(_root: &Path, overrides: &AxisOverrides) -> Option<SysfsAxis> {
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

pub(super) fn detect_battery_paths() -> (Option<PathBuf>, Option<PathBuf>) {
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
