use super::lm3630a::{
    infer_warmth_pct, lm3630a_mix, snapshot_lm3630a_raw, write_lm3630a_ordered,
    Lm3630aChannelPaths, Lm3630aWriteSpec,
};
use super::power::{read_sysfs_int, write_sysfs_int};
use super::{FrontlightBackend, FrontlightSnapshot, KoboHardware};

impl KoboHardware {
    pub(super) fn refresh_cached_frontlight(&mut self) {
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
            let paths = Lm3630aChannelPaths {
                led: &led_path,
                leda: &leda_path,
                ledb: &ledb_path,
            };
            if brightness == Some(0) {
                let success = write_lm3630a_ordered(
                    paths,
                    Lm3630aWriteSpec {
                        current_led: current.0,
                        target_led: 0,
                        target_leda: 0,
                        target_ledb: 0,
                        force_led: true,
                    },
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
                    paths,
                    Lm3630aWriteSpec {
                        current_led: current.0,
                        target_led,
                        target_leda: leda,
                        target_ledb: ledb,
                        force_led: false,
                    },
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

    /// Turns off the frontlight for Momoji sleep and saves an exact snapshot
    /// (percentage + raw register values) internally for restore on wake, without
    /// overwriting Nickel's initial startup snapshot or losing an existing
    /// pre-suspend snapshot on repeated calls.
    pub fn suspend_frontlight(&mut self) {
        self.refresh_cached_frontlight();
        let snap = if let Some(existing) = self.suspended_snapshot {
            existing
        } else {
            let captured = self.snapshot_current();
            self.suspended_snapshot = Some(captured);
            captured
        };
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
                let current_led = self.read_lm3630a_raw().map(|r| r.0).unwrap_or(0);
                let success = write_lm3630a_ordered(
                    Lm3630aChannelPaths {
                        led: led_path,
                        leda: leda_path,
                        ledb: ledb_path,
                    },
                    Lm3630aWriteSpec {
                        current_led,
                        target_led: 0,
                        target_leda: 0,
                        target_ledb: 0,
                        force_led: true,
                    },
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
    }

    pub(super) fn snapshot_current(&self) -> FrontlightSnapshot {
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

    pub(super) fn read_lm3630a_raw(&self) -> Option<(i32, i32, i32)> {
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
    /// Safely no-ops if no pre-suspend snapshot is currently held.
    pub fn resume_frontlight(&mut self) {
        let Some(snap) = self.suspended_snapshot.take() else {
            return;
        };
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
                Lm3630aChannelPaths {
                    led: led_path,
                    leda: leda_path,
                    ledb: ledb_path,
                },
                Lm3630aWriteSpec {
                    current_led,
                    target_led: target.0,
                    target_leda: target.1,
                    target_ledb: target.2,
                    force_led,
                },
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
        self.suspended_snapshot = None;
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
}
