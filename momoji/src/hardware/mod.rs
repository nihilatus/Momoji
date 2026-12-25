//! - **Layer**: Layer 2（硬體感測與電源驅動）
//! - **唯一職責**: 封裝 LM3630A 前光安全控制、電量／充電遙測與 `suspend_to_ram()` 系統休眠底層操作。
//! - **禁止事項**: 禁止觸碰 framebuffer、禁止決定退出時機；LM3630A 亮度上限與寫入順序以硬體 SSOT §4 為準。
//! - **擴充接縫**: 主機生命週期測試透過實作 `HardwareBackend` 注入替身。

mod detect;
mod frontlight;
mod lm3630a;
mod power;

pub use lm3630a::relative_total_current;
pub use power::suspend_to_ram;

#[cfg(test)]
use detect::{
    detect_brightness_axis_at, detect_lm3630a_backend_at, detect_warmth_axis_at, AxisOverrides,
};
#[cfg(test)]
use lm3630a::{
    infer_warmth_pct, lm3630a_mix, snapshot_lm3630a_raw, write_lm3630a_ordered,
    Lm3630aChannelPaths, Lm3630aWriteSpec,
};
#[cfg(test)]
use power::read_sysfs_int;

use detect::{
    detect_battery_paths, detect_brightness_axis_at as detect_brightness_axis_impl,
    detect_lm3630a_backend_at as detect_lm3630a_backend_impl,
    detect_warmth_axis_at as detect_warmth_axis_impl, AxisOverrides as AxisOverridesImpl,
};
use power::{read_sysfs_i64, read_sysfs_int as read_sysfs_int_impl};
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
    pub(super) backend: FrontlightBackend,
    battery_capacity: Option<PathBuf>,
    battery_status: Option<PathBuf>,
    pub(super) cached_brightness: u8,
    pub(super) cached_warmth: u8,
    pub(super) initial_snapshot: FrontlightSnapshot,
    pub(super) modified: bool,
    pub(super) brightness_modified: bool,
    pub(super) warmth_modified: bool,
    pub(super) last_written_raw: Option<(i32, i32, i32)>,
    pub(super) off_cached_raw: Option<(i32, i32, i32)>,
}

impl KoboHardware {
    pub fn detect() -> Self {
        let brightness_overrides = AxisOverridesImpl::from_env(
            crate::sys_util::ENV_BRIGHTNESS_PATH,
            crate::sys_util::ENV_BRIGHTNESS_MAX,
            crate::sys_util::ENV_BRIGHTNESS_INVERTED,
        );
        let warmth_overrides = AxisOverridesImpl::from_env(
            crate::sys_util::ENV_WARMTH_PATH,
            crate::sys_util::ENV_WARMTH_MAX,
            crate::sys_util::ENV_WARMTH_INVERTED,
        );
        let (battery_capacity, battery_status) = detect_battery_paths();
        if brightness_overrides.path.is_none() && warmth_overrides.path.is_none() {
            if let Some(backend) = detect_lm3630a_backend_impl(Path::new("/sys")) {
                return Self::from_backend(backend, battery_capacity, battery_status);
            }
        }
        Self::from_axes(
            detect_brightness_axis_impl(Path::new("/sys"), &brightness_overrides),
            detect_warmth_axis_impl(Path::new("/sys"), &warmth_overrides),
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

    fn read_battery(&self) -> (u8, bool) {
        let pct = self
            .battery_capacity
            .as_ref()
            .and_then(|p| read_sysfs_int_impl(p))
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

    fn suspend_frontlight(&mut self) -> FrontlightSnapshot {
        let state = self.read_state();
        FrontlightSnapshot {
            brightness_pct: state.brightness,
            brightness_raw: None,
            warmth_pct: state.warmth,
            warmth_raw: None,
            led_raw: None,
            leda_raw: None,
            ledb_raw: None,
        }
    }

    fn resume_frontlight(&mut self, snap: FrontlightSnapshot) {
        self.set_frontlight(Some(snap.brightness_pct), Some(snap.warmth_pct));
    }

    fn restore_initial_frontlight(&mut self) {}

    fn read_battery_telemetry(&self) -> BatteryTelemetry {
        BatteryTelemetry {
            capacity_pct: 0xFF,
            is_charging: false,
            voltage_uv: None,
            current_ua: None,
        }
    }

    fn suspend_to_ram(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl HardwareBackend for KoboHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        KoboHardware::set_frontlight(self, brightness, warmth);
    }

    fn read_state(&mut self) -> DeviceState {
        KoboHardware::read_state(self)
    }

    fn suspend_frontlight(&mut self) -> FrontlightSnapshot {
        KoboHardware::suspend_frontlight(self)
    }

    fn resume_frontlight(&mut self, snap: FrontlightSnapshot) {
        KoboHardware::resume_frontlight(self, snap);
    }

    fn restore_initial_frontlight(&mut self) {
        KoboHardware::restore_initial_frontlight(self);
    }

    fn read_battery_telemetry(&self) -> BatteryTelemetry {
        KoboHardware::read_battery_telemetry(self)
    }

    fn suspend_to_ram(&mut self) -> std::io::Result<()> {
        power::suspend_to_ram()
    }
}

#[cfg(test)]
mod tests;
