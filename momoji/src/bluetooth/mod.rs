pub mod agent;
mod keyboard_match;
pub mod mtk;
mod reconnect;
mod service;

pub use service::BluetoothService;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingPromptKind {
    /// SSP numeric comparison (`RequestConfirmation`): user verifies the 6-digit number on both
    /// devices and confirms or cancels on Kobo.
    ConfirmPasskey,
    /// Legacy PIN or SSP passkey entry (`DisplayPinCode` / `DisplayPasskey`): user types the
    /// displayed code on the physical Bluetooth keyboard and presses Enter.
    EnterOnKeyboard,
    /// Incoming service/device authorization (`RequestAuthorization`).
    Authorizing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPrompt {
    pub id: u64,
    pub kind: PairingPromptKind,
    pub device_mac: String,
    pub device_name: String,
    pub code: Option<String>,
    pub entered: Option<u16>,
    pub summary: String,
    pub confirmed_by_user: bool,
}

impl PairingPrompt {
    /// Formats a 6-digit numeric code as `"123 456"` for readability on E-Ink.
    pub fn formatted_code(&self) -> Option<String> {
        let raw = self.code.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        if raw.len() == 6 && raw.chars().all(|c| c.is_ascii_digit()) {
            Some(format!("{} {}", &raw[..3], &raw[3..]))
        } else {
            Some(raw.to_string())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingUiAction {
    Rendered { prompt_id: u64 },
    Confirm { prompt_id: u64 },
    Cancel { prompt_id: u64 },
    Cleared,
}

type PairingResponder = Arc<dyn Fn(PairingUiAction) + Send + Sync>;

pub const BT_STATUS_IDLE: &str = "Bluetooth 待機中";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDeviceRow {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    pub is_hid_candidate: bool,
    pub is_keyboard_hint: bool,
}

impl BtDeviceRow {
    /// Returns `true` when `name` is just the device's MAC address (with `:` or `-` separators).
    pub fn has_mac_like_name(&self) -> bool {
        let norm_name = self.name.trim().replace('-', ":");
        let norm_mac = self.mac.trim().replace('-', ":");
        norm_name.eq_ignore_ascii_case(&norm_mac)
    }
}

#[derive(Debug, Clone)]
pub struct BtStatusSnapshot {
    pub powered: bool,
    pub scanning: bool,
    pub status_text: String,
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
            status_text: BT_STATUS_IDLE.to_string(),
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
    /// Receives the UI prompt channel used by the pairing agent. Default: unused.
    fn attach_pairing_sink(&mut self, _sink: PairingSink) {}
    /// Receives the shared cancellation flag checked during slow Pair/Connect calls.
    fn attach_cancel_flag(&mut self, _cancel: Arc<AtomicBool>) {}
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
    Notice(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(mac: &str, name: &str) -> BtDeviceRow {
        BtDeviceRow {
            mac: mac.to_string(),
            name: name.to_string(),
            paired: false,
            connected: false,
            is_hid_candidate: false,
            is_keyboard_hint: false,
        }
    }

    #[test]
    fn has_mac_like_name_matches_mac_with_colon_or_dash_separators() {
        assert!(row("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
        assert!(row("AA:BB:CC:DD:EE:FF", "AA-BB-CC-DD-EE-FF").has_mac_like_name());
        assert!(row("AA-BB-CC-DD-EE-FF", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
        assert!(row("AA-BB-CC-DD-EE-FF", "AA-BB-CC-DD-EE-FF").has_mac_like_name());
    }

    #[test]
    fn has_mac_like_name_is_case_insensitive_and_trims_whitespace() {
        assert!(row("aa:bb:cc:dd:ee:ff", "AA:BB:CC:DD:EE:FF").has_mac_like_name());
        assert!(row("AA:BB:CC:DD:EE:FF", "aa-bb-cc-dd-ee-ff").has_mac_like_name());
        assert!(row("  AA:BB:CC:DD:EE:FF  ", "  AA:BB:CC:DD:EE:FF  ").has_mac_like_name());
        assert!(row("AA:BB:CC:DD:EE:FF", "  aa-bb-cc-dd-ee-ff ").has_mac_like_name());
    }

    #[test]
    fn has_mac_like_name_rejects_normal_device_names() {
        assert!(!row("AA:BB:CC:DD:EE:FF", "HHKB-Hybrid_1").has_mac_like_name());
        assert!(!row("AA:BB:CC:DD:EE:FF", "My Keyboard").has_mac_like_name());
        assert!(!row("AA:BB:CC:DD:EE:FF", "").has_mac_like_name());
        assert!(!row("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FE").has_mac_like_name());
    }
}
