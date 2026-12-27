//! - **Layer**: Layer 6（生命週期與執行期編排層）
//! - **唯一職責**: 負責資產窮舉 `preflight.rs`、主事件迴圈（事件合併與電量輪詢）、休眠／喚醒流程、關閉存檔重試與退出碼（`0`／`42`）。
//! - **禁止事項**: 禁止處理按鍵快捷語意、禁止直接繪製 UI widget、禁止恢復 Nickel 或呼叫 `reboot`／`poweroff`。
//! - **擴充接縫**: 新增必要／選填資產於 `assets::AssetId` 後，在 `preflight.rs` 窮舉分支補齊驗證。

pub mod event_loop;
pub mod preflight;
pub mod probe;
pub mod shutdown;
pub mod sleep;

use crate::bluetooth::{bt_power_off_on_suspend_enabled, BluetoothService, BtCommand};
use crate::config::AppConfig;
use crate::input::find_existing_keyboard;
use crate::sys_util;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const BT_SUSPEND_ACK_TIMEOUT: Duration = Duration::from_secs(4);
const BT_SUSPEND_POWER_OFF_ACK_TIMEOUT: Duration = Duration::from_secs(6);
static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy)]
pub(crate) struct RuntimeTimings {
    pub battery_poll_interval: Duration,
    pub main_loop_active_timeout: Duration,
    pub main_loop_idle_timeout: Duration,
    pub soft_sleep_retry_secs: &'static [u64],
    pub soft_sleep_poll_timeout: Duration,
    pub soft_sleep_battery_check_interval: Duration,
    pub wake_cooldown: Duration,
    pub pre_suspend_settle: Duration,
    pub post_wake_settle: Duration,
    pub post_wake_hotplug_wait: Duration,
    pub shutdown_retry_delay: Duration,
    pub shutdown_sync_settle: Duration,
}

impl RuntimeTimings {
    pub const KOBO: Self = Self {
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
}

pub(crate) trait RuntimePlatform {
    fn sync_filesystem(&mut self);
    fn find_existing_keyboard(&mut self, width: u16, height: u16) -> Option<(String, bool)>;
    fn sync_kernel_timezone(&mut self, context: &str);
    fn trim_managed_log_if_needed(&mut self);
    fn bt_suspend_ack_timeout(&self) -> Duration;
}

pub(crate) struct KoboRuntimePlatform;

impl RuntimePlatform for KoboRuntimePlatform {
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
            if let Err(e) =
                sleep::trim_tmp_log_if_needed(Path::new("/tmp/momoji.log"), 2 * 1024 * 1024, 1000)
            {
                eprintln!("[sleep] Could not trim /tmp/momoji.log: {}", e);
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

extern "C" fn request_termination(_: libc::c_int) {
    TERMINATION_REQUESTED.store(true, Ordering::Relaxed);
}

pub fn install_signal_handlers() {
    // SAFETY: `request_termination` only performs an async-signal-safe atomic store.
    unsafe {
        let handler = request_termination as *const () as libc::sighandler_t;
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
}

pub fn termination_requested() -> bool {
    TERMINATION_REQUESTED.load(Ordering::Relaxed)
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

/// Schedules startup Bluetooth reconciliation:
/// - If a live `uhid` keyboard is already attached, adopt its paired D-Bus identity via
///   read-only `Refresh` instead of racing `AutoReconnect` against a possibly stale saved MAC.
/// - Otherwise, run `AutoReconnect` when enabled and a remembered MAC exists.
pub fn schedule_startup_bluetooth(
    bt: &BluetoothService,
    config: &AppConfig,
    existing_keyboard: Option<(String, bool)>,
) {
    if let Some((existing_name, true)) = existing_keyboard {
        eprintln!(
            "[bt] Existing uhid keyboard detected at startup (\"{}\"); adopting live BT device",
            existing_name
        );
        bt.send(BtCommand::SetReconnectTarget {
            mac: config.bt_last_mac.clone(),
            name: Some(existing_name),
            prefer_live_adoption: true,
        });
        bt.send(BtCommand::NotifyEvdevState { connected: true });
        bt.send(BtCommand::Refresh);
    } else if config.bt_auto_connect {
        if let Some(ref mac) = config.bt_last_mac {
            eprintln!("[bt] Auto-reconnecting remembered keyboard {}...", mac);
            bt.send(BtCommand::AutoReconnect {
                mac: mac.clone(),
                fallback_name: config.bt_last_name.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests;
