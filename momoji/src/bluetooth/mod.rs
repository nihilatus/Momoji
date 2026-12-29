//! - **Layer**: Layer 2（藍牙連線背景服務）
//! - **唯一職責**: 實作 `BluetoothService` worker、`BtCommand`／`BtEvent` 協定、MTK Bluedroid 雙軌 D-Bus 後端與重連狀態機。
//! - **禁止事項**: 禁止直接依賴 `input`（改經注入之 `kernel::HidProbe`）、禁止繪製配對 UI、禁止套用標準 BlueZ 假設。
//! - **擴充接縫**: 顯示端 DTO（`BtDeviceRow`／`PairingPrompt`）定義於 `kernel/bluetooth.rs`；後端測試可注入 `BluetoothBackend`。

pub mod agent;
mod keyboard_match;
pub mod mtk;
mod reconnect;
mod service;

pub use service::BluetoothService;

use crate::kernel::{BtDeviceRow, BtErrorKind, BtNoticeKind, BtStatusKind, PairingPrompt};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingUiAction {
    Rendered { prompt_id: u64 },
    Confirm { prompt_id: u64 },
    Cancel { prompt_id: u64 },
    Cleared,
}

type PairingResponder = Arc<dyn Fn(PairingUiAction) + Send + Sync>;

fn bt_power_off_on_suspend_from_env(parsed: Option<bool>) -> bool {
    parsed.unwrap_or(true)
}

/// `[HARDWARE]` Returns whether Bluetooth should be powered off before kernel `mem` suspend.
/// Defaults to `true` because leaving MTK Bluedroid `Powered=true` across `mem` suspend wedges
/// post-wake RF/reconnection on Kobo Clara BW; set `MOMOJI_BT_POWER_OFF_ON_SUSPEND=0` only for
/// diagnostics.
pub fn bt_power_off_on_suspend_enabled() -> bool {
    bt_power_off_on_suspend_from_env(crate::sys_util::env_bool(
        crate::sys_util::ENV_BT_POWER_OFF_ON_SUSPEND,
    ))
}

#[derive(Debug, Clone)]
pub struct BtStatusSnapshot {
    pub powered: bool,
    pub scanning: bool,
    pub status: BtStatusKind,
    pub pairing_prompt: Option<PairingPrompt>,
    pub connecting_mac: Option<String>,
    pub devices: Vec<BtDeviceRow>,
    pub was_activated: bool,
}

impl Default for BtStatusSnapshot {
    fn default() -> Self {
        Self {
            powered: false,
            scanning: false,
            status: BtStatusKind::Idle,
            pairing_prompt: None,
            connecting_mac: None,
            devices: Vec::new(),
            was_activated: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectOutcome {
    pub mac: String,
    pub name: Option<String>,
    pub paired: bool,
}

#[derive(Debug, Clone)]
pub enum AutoReconnectOutcome {
    Connected {
        mac: String,
        outcome: ConnectOutcome,
    },
    AlreadyActive,
    NotReady(BtErrorKind),
    HidNotEstablished {
        mac: String,
    },
    BondInvalid {
        mac: String,
        reason: String,
    },
    Cancelled,
}

#[derive(Debug, Clone, Default)]
pub struct WakeHealthReport {
    pub powered: bool,
    pub any_connected: bool,
    pub agent_re_registered: bool,
}

/// Thread-safe handle the pairing agent (running on the D-Bus executor thread) uses to push
/// passkey / confirmation prompts to the E-Ink UI while the BT worker is blocked in `Pair`,
/// and to receive user confirmation / render acknowledgements back from the UI.
#[derive(Clone)]
pub struct PairingSink {
    tx: Arc<Mutex<mpsc::Sender<Option<PairingPrompt>>>>,
    next_id: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
    responder: Arc<Mutex<Option<PairingResponder>>>,
}

impl PairingSink {
    pub(crate) fn new(tx: mpsc::Sender<Option<PairingPrompt>>) -> Self {
        Self {
            tx: Arc::new(Mutex::new(tx)),
            next_id: Arc::new(AtomicU64::new(0)),
            active: Arc::new(AtomicBool::new(false)),
            responder: Arc::new(Mutex::new(None)),
        }
    }

    pub fn next_prompt_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn show(&self, prompt: PairingPrompt) {
        self.active.store(true, Ordering::SeqCst);
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Some(prompt));
        }
    }

    pub fn clear(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.dispatch_ui_action(PairingUiAction::Cleared);
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(None);
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn mark_inactive(&self) {
        self.active.store(false, Ordering::SeqCst);
    }

    pub fn set_responder(&self, responder: PairingResponder) {
        if let Ok(mut guard) = self.responder.lock() {
            *guard = Some(responder);
        }
    }

    pub fn clear_responder(&self) {
        if let Ok(mut guard) = self.responder.lock() {
            *guard = None;
        }
    }

    pub fn dispatch_ui_action(&self, action: PairingUiAction) {
        let responder = self.responder.lock().ok().and_then(|guard| guard.clone());
        if let Some(cb) = responder {
            cb(action);
        }
    }
}

/// Platform-agnostic Bluetooth controller trait so non-MTK Kobo models (e.g. i.MX6 BlueZ)
/// can be added later without changing UI or main loop logic.
pub trait BluetoothBackend: Send {
    fn refresh_status(&mut self) -> BtStatusSnapshot;
    fn set_powered(&mut self, enabled: bool) -> Result<(), BtErrorKind>;
    fn set_scanning(&mut self, enabled: bool) -> Result<(), BtErrorKind>;
    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, BtErrorKind>;
    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        _fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        if let Err(e) = self.set_powered(true) {
            return AutoReconnectOutcome::NotReady(e);
        }
        match self.connect_device(mac) {
            Ok(outcome) => AutoReconnectOutcome::Connected {
                mac: outcome.mac.clone(),
                outcome,
            },
            Err(e) => AutoReconnectOutcome::NotReady(e),
        }
    }
    fn disconnect_device(&mut self, mac: &str) -> Result<(), BtErrorKind>;
    fn remove_device(&mut self, _mac: &str) -> Result<(), BtErrorKind> {
        Err(BtErrorKind::Unsupported)
    }
    /// Called synchronously before kernel suspend-to-RAM to stop discovery cleanly.
    fn prepare_suspend(&mut self) {
        let _ = self.set_scanning(false);
    }
    /// Bounded variant of `prepare_suspend` that stops starting new slow I/O once `deadline` expires.
    fn prepare_suspend_until(&mut self, _deadline: Instant) {
        self.prepare_suspend();
    }
    /// Called on wake to verify stack health and force re-registration of the pairing agent.
    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        let snap = self.refresh_status();
        WakeHealthReport {
            powered: snap.powered,
            any_connected: snap.devices.iter().any(|d| d.connected),
            agent_re_registered: false,
        }
    }
    /// Best-effort re-enabling of `Adapter1.Discoverable` after an unexpected keyboard
    /// disconnect so Classic BR/EDR HID keyboards can reconnect immediately even if
    /// Bluedroid's `DiscoverableTimeout` (180 s) has elapsed.
    fn ensure_discoverable_for_reconnect(&mut self) {}
    /// Receives the UI prompt channel used by the pairing agent. Default: unused.
    fn attach_pairing_sink(&mut self, _sink: PairingSink) {}
    /// Receives the shared cancellation flag checked during slow Pair/Connect calls.
    fn attach_cancel_flag(&mut self, _cancel: Arc<AtomicBool>) {}
}

/// Zero-dependency backend for devices without Bluetooth (e.g., wired or built-in keyboards).
/// Reports a permanently disabled adapter, an empty device list, and no-op suspend/wake hooks.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullBluetoothBackend;

impl BluetoothBackend for NullBluetoothBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        BtStatusSnapshot::default()
    }

    fn set_powered(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        if enabled {
            Err(BtErrorKind::Disabled)
        } else {
            Ok(())
        }
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        if enabled {
            Err(BtErrorKind::Disabled)
        } else {
            Ok(())
        }
    }

    fn connect_device(&mut self, _mac: &str) -> Result<ConnectOutcome, BtErrorKind> {
        Err(BtErrorKind::Disabled)
    }

    fn auto_reconnect_device(
        &mut self,
        _mac: &str,
        _fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        AutoReconnectOutcome::Cancelled
    }

    fn disconnect_device(&mut self, _mac: &str) -> Result<(), BtErrorKind> {
        Ok(())
    }

    fn remove_device(&mut self, _mac: &str) -> Result<(), BtErrorKind> {
        Err(BtErrorKind::Disabled)
    }

    fn prepare_suspend(&mut self) {}

    fn prepare_suspend_until(&mut self, _deadline: Instant) {}

    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        WakeHealthReport::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspendAck {
    Acked,
    TimedOut,
    WorkerStopped,
}

#[derive(Debug, Clone)]
pub enum BtCommand {
    Refresh,
    SetPowered(bool),
    ToggleScan,
    Connect(String),
    Disconnect(String),
    CancelOp,
    Remove(String),
    SetReconnectTarget {
        mac: Option<String>,
        name: Option<String>,
        prefer_live_adoption: bool,
    },
    NotifyEvdevState {
        connected: bool,
    },
    AutoReconnect {
        mac: String,
        fallback_name: Option<String>,
    },
    PrepareSuspend {
        sleep_epoch: u64,
        deadline: Instant,
        ack_tx: mpsc::Sender<()>,
    },
    OnWake {
        sleep_epoch: u64,
        evdev_connected: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum BtEvent {
    StatusUpdated(BtStatusSnapshot),
    PairingPromptChanged(Option<PairingPrompt>),
    DeviceConnected {
        mac: String,
        name: String,
        paired: bool,
    },
    BondInvalid {
        mac: String,
        reason: String,
    },
    Notice(BtNoticeKind),
}

#[cfg(test)]
mod tests;
