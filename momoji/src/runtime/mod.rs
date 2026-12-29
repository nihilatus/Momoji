//! - **Layer**: Layer 6（生命週期與執行期編排層）
//! - **唯一職責**: 負責資產窮舉 `preflight.rs`、主事件迴圈（事件合併與電量輪詢）、休眠／喚醒流程、關閉存檔重試與退出碼（`0`／`42`）。
//! - **禁止事項**: 禁止處理按鍵快捷語意、禁止直接繪製 UI widget、禁止恢復 Nickel 或呼叫 `reboot`／`poweroff`。
//! - **擴充接縫**: 新增必要／選填資產於 `assets::AssetId` 後，在 `preflight.rs` 窮舉分支補齊驗證。

pub mod board;
pub mod event_loop;
pub mod perf;
pub mod preflight;
pub mod probe;
pub mod shutdown;
pub mod sleep;

pub use board::{
    bt_suspend_ack_timeout, bt_suspend_ack_timeout_for, sync_and_log_kernel_timezone,
    DeviceCapabilities, KoboRuntimePlatform, KOBO_CAPABILITIES,
};

use crate::bluetooth::{BluetoothService, BtCommand};
use crate::config::AppConfig;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy)]
pub struct RuntimeTimings {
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
    pub const KOBO: Self = board::KOBO_RUNTIME_TIMINGS;
}

pub trait RuntimePlatform {
    fn capabilities(&self) -> DeviceCapabilities;
    fn sync_filesystem(&mut self);
    fn find_existing_keyboard(&mut self, width: u16, height: u16) -> Option<(String, bool)>;
    fn sync_kernel_timezone(&mut self, context: &str);
    fn trim_managed_log_if_needed(&mut self);
    fn bt_suspend_ack_timeout(&self) -> Duration;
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

/// Schedules startup Bluetooth reconciliation:
/// - If a live `uhid` keyboard is already attached, adopt its paired D-Bus identity via
///   read-only `Refresh` instead of racing `AutoReconnect` against a possibly stale saved MAC.
/// - Otherwise, run `AutoReconnect` when enabled and a remembered MAC exists.
pub fn schedule_startup_bluetooth_if_enabled(
    bt: &BluetoothService,
    config: &AppConfig,
    existing_keyboard: Option<(String, bool)>,
    has_bluetooth: bool,
) {
    if !has_bluetooth {
        return;
    }
    schedule_startup_bluetooth(bt, config, existing_keyboard);
}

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
