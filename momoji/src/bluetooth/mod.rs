pub mod agent;
pub(crate) mod evdev_probe;
pub mod mtk;
mod reconnect;
mod service;

pub use service::BluetoothService;

use crate::ui::BtDeviceRow;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};

#[derive(Debug, Clone)]
pub struct BtStatusSnapshot {
    pub powered: bool,
    pub scanning: bool,
    pub status_text: String,
    pub passkey_hint: Option<String>,
    pub connecting_mac: Option<String>,
    pub devices: Vec<BtDeviceRow>,
    pub was_activated: bool,
}

impl Default for BtStatusSnapshot {
    fn default() -> Self {
        Self {
            powered: false,
            scanning: false,
            status_text: "Bluetooth 待機中".to_string(),
            passkey_hint: None,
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
    NotReady(String),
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
/// passkey / confirmation prompts to the E-Ink UI while the BT worker is blocked in `Pair`.
#[derive(Clone)]
pub struct PairingSink {
    tx: Arc<Mutex<mpsc::Sender<Option<String>>>>,
}

impl PairingSink {
    pub fn show(&self, text: String) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Some(text));
        }
    }

    pub fn clear(&self) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(None);
        }
    }
}

/// Platform-agnostic Bluetooth controller trait so non-MTK Kobo models (e.g. i.MX6 BlueZ)
/// can be added later without changing UI or main loop logic.
pub trait BluetoothBackend: Send {
    fn refresh_status(&mut self) -> BtStatusSnapshot;
    fn set_powered(&mut self, enabled: bool) -> Result<(), String>;
    fn set_scanning(&mut self, enabled: bool) -> Result<(), String>;
    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String>;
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
    fn disconnect_device(&mut self, mac: &str) -> Result<(), String>;
    fn remove_device(&mut self, _mac: &str) -> Result<(), String> {
        Err("未対応".to_string())
    }
    /// Called synchronously before kernel suspend-to-RAM to stop discovery cleanly.
    fn prepare_suspend(&mut self) {
        let _ = self.set_scanning(false);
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
    fn was_activated(&self) -> bool;
    /// Receives the UI prompt channel used by the pairing agent. Default: unused.
    fn attach_pairing_sink(&mut self, _sink: PairingSink) {}
    /// Receives the shared cancellation flag checked during slow Pair/Connect calls.
    fn attach_cancel_flag(&mut self, _cancel: Arc<AtomicBool>) {}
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
    PrepareSuspend(mpsc::Sender<()>),
    OnWake {
        evdev_connected: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum BtEvent {
    StatusUpdated(BtStatusSnapshot),
    DeviceConnected {
        mac: String,
        name: String,
        paired: bool,
    },
    BondInvalid {
        mac: String,
        reason: String,
    },
    Notice(String),
}
