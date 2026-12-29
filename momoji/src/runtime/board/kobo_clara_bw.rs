//! Kobo Clara BW (N365, MT8110, Linux 4.9.77) board definition, platform hooks,
//! and hardware/display/bluetooth/input assembly helpers.

use super::DeviceCapabilities;
use crate::bluetooth::mtk::MtkBluedroidBackend;
use crate::bluetooth::{bt_power_off_on_suspend_enabled, BluetoothService};
use crate::display::{DisplayError, EinkDisplay};
use crate::hardware::{KoboHardware, LOW_BATTERY_EXIT_PCT};
use crate::input::{find_existing_keyboard, spawn_input_watchers, InputEvent, SysfsHidProbe};
use crate::kernel::{HidProbe, SCREEN_ORIENTATION_DEFAULT};
use crate::runtime::{RuntimePlatform, RuntimeTimings};
use crate::sys_util;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub const KOBO_DEFAULT_BASE_DIR: &str = "/mnt/onboard/.adds/momoji";
pub const KOBO_LOG_PATH: &str = "/tmp/momoji.log";
pub(crate) const BT_SUSPEND_ACK_TIMEOUT: Duration = Duration::from_secs(4);
pub(crate) const BT_SUSPEND_POWER_OFF_ACK_TIMEOUT: Duration = Duration::from_secs(6);

pub const KOBO_CAPABILITIES: DeviceCapabilities = DeviceCapabilities {
    device_name: "Kobo",
    has_bluetooth: true,
    default_orientation: SCREEN_ORIENTATION_DEFAULT,
    low_battery_exit_pct: LOW_BATTERY_EXIT_PCT,
    default_base_dir: KOBO_DEFAULT_BASE_DIR,
};

pub const KOBO_RUNTIME_TIMINGS: RuntimeTimings = RuntimeTimings {
    battery_poll_interval: Duration::from_secs(30),
    main_loop_active_timeout: Duration::from_millis(80),
    main_loop_idle_timeout: Duration::from_millis(500),
    soft_sleep_retry_secs: &[15, 30, 60],
    soft_sleep_poll_timeout: Duration::from_millis(150),
    soft_sleep_battery_check_interval: Duration::from_secs(30),
    wake_cooldown: Duration::from_millis(1200),
    pre_suspend_settle: Duration::from_millis(400),
    post_wake_settle: Duration::from_millis(300),
    post_wake_hotplug_wait: Duration::from_millis(500),
    shutdown_retry_delay: Duration::from_millis(150),
    shutdown_sync_settle: Duration::from_millis(300),
};

pub struct KoboRuntimePlatform;

impl RuntimePlatform for KoboRuntimePlatform {
    fn capabilities(&self) -> DeviceCapabilities {
        KOBO_CAPABILITIES
    }

    fn sync_filesystem(&mut self) {
        // SAFETY: `sync(2)` takes no pointer arguments and has no preconditions; it is always safe to call on Linux.
        unsafe {
            libc::sync();
        }
    }

    fn find_existing_keyboard(&mut self, width: u16, height: u16) -> Option<(String, bool)> {
        find_existing_keyboard(width, height)
    }

    fn sync_kernel_timezone(&mut self, context: &str) {
        sync_and_log_kernel_timezone(context);
    }

    fn trim_managed_log_if_needed(&mut self) {
        if sys_util::env_flag_enabled(sys_util::ENV_MANAGED_LAUNCHER) {
            if let Err(e) = trim_tmp_log_if_needed(Path::new(KOBO_LOG_PATH), 2 * 1024 * 1024, 1000)
            {
                eprintln!("[sleep] Could not trim {}: {}", KOBO_LOG_PATH, e);
            }
        }
    }

    fn bt_suspend_ack_timeout(&self) -> Duration {
        bt_suspend_ack_timeout()
    }
}

pub fn bt_suspend_ack_timeout_for(power_off_on_suspend: bool) -> Duration {
    if power_off_on_suspend {
        BT_SUSPEND_POWER_OFF_ACK_TIMEOUT
    } else {
        BT_SUSPEND_ACK_TIMEOUT
    }
}

pub fn bt_suspend_ack_timeout() -> Duration {
    bt_suspend_ack_timeout_for(bt_power_off_on_suspend_enabled())
}

pub(crate) fn trim_tmp_log_if_needed(
    path: &Path,
    max_bytes: u64,
    keep_lines: usize,
) -> io::Result<()> {
    if std::fs::metadata(path)?.len() <= max_bytes {
        return Ok(());
    }

    // Work on raw bytes: a single non-UTF-8 byte in the log must not
    // permanently prevent truncation. Keep the last `keep_lines`
    // `split_inclusive('\n')` lines, i.e. start just after the
    // (keep_lines + trailing_newline)-th `\n` counting from the end.
    let bytes = std::fs::read(path)?;
    if keep_lines == 0 {
        return std::fs::write(path, &[] as &[u8]);
    }
    let needed = keep_lines.saturating_add(usize::from(bytes.last() == Some(&b'\n')));
    let mut seen = 0usize;
    let mut start = 0usize;
    for idx in (0..bytes.len()).rev() {
        if bytes[idx] == b'\n' {
            seen += 1;
            if seen == needed {
                start = idx + 1;
                break;
            }
        }
    }
    std::fs::write(path, &bytes[start..])
}

pub fn sync_and_log_kernel_timezone(context: &str) {
    match sys_util::sync_kernel_timezone_to_localtime() {
        sys_util::KernelTzSyncOutcome::AlreadyConsistent { minutes_west } => {
            eprintln!(
                "[time] Kernel timezone already matches localtime ({context}, minuteswest={minutes_west}, offset_secs={})",
                i64::from(minutes_west).saturating_mul(-60),
            );
        }
        sys_util::KernelTzSyncOutcome::Synced {
            previous_minutes_west,
            new_minutes_west,
            epoch_delta_secs,
        } => {
            eprintln!(
                "[time] Synced kernel timezone to localtime ({context}, minuteswest={previous_minutes_west}->{new_minutes_west}, offset_secs={}, epoch_delta={epoch_delta_secs}s)",
                i64::from(new_minutes_west).saturating_mul(-60),
            );
            if epoch_delta_secs.unsigned_abs() > 5 {
                eprintln!(
                    "[time] WARNING: CLOCK_REALTIME shifted by {epoch_delta_secs}s during kernel timezone sync"
                );
            }
        }
        sys_util::KernelTzSyncOutcome::ReadbackMismatch {
            target_minutes_west,
            actual_minutes_west,
            epoch_delta_secs,
        } => {
            eprintln!(
                "[time] WARNING: kernel timezone readback mismatch ({context}, target={target_minutes_west}, actual={actual_minutes_west:?}, epoch_delta={epoch_delta_secs}s)"
            );
        }
        sys_util::KernelTzSyncOutcome::Skipped { reason } => {
            eprintln!("[time] Skipped kernel timezone sync ({context}, reason={reason})");
        }
        sys_util::KernelTzSyncOutcome::Failed {
            stage,
            target_minutes_west,
            errno,
        } => {
            eprintln!(
                "[time] Failed to sync kernel timezone ({context}, stage={stage}, target={target_minutes_west}, errno={errno})"
            );
        }
    }
}

pub fn open_display() -> Result<EinkDisplay, DisplayError> {
    EinkDisplay::open()
}

pub fn detect_hardware() -> KoboHardware {
    KoboHardware::detect()
}

pub fn spawn_input(
    running: Arc<AtomicBool>,
    width: u16,
    height: u16,
) -> (mpsc::Receiver<InputEvent>, Option<(String, bool)>) {
    spawn_input_watchers(running, width, height)
}

pub fn spawn_bluetooth() -> BluetoothService {
    let hid_probe: Arc<dyn HidProbe> = Arc::new(SysfsHidProbe);
    let backend = Box::new(MtkBluedroidBackend::new(Arc::clone(&hid_probe)));
    BluetoothService::spawn(backend, hid_probe)
}
