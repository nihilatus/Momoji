mod adapter;
mod connect;
mod dbus_cli;
mod diag;
mod pairing;
mod parser;
mod radio;

#[allow(unused_imports)]
pub use parser::parse_managed_objects;

use crate::bluetooth::agent::PairingAgent;
use crate::bluetooth::{
    AutoReconnectOutcome, BluetoothBackend, BtStatusSnapshot, ConnectOutcome, PairingSink,
    WakeHealthReport,
};
use crate::ui::BtDeviceRow;
use dbus_cli::{dbus_call_timeout, is_mtk_bus_running, ADAPTER_PATH};
use diag::log_device_introspection_once;
use radio::is_wmt_ready;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Bounded timeouts so a stalled Pair/Connect never freezes the BT worker forever, while still
/// giving physical keyboard users 60 seconds to read and type a 6-digit PIN on E-Ink.
pub(super) const BLE_CONNECT_TIMEOUT_MS: u32 = 60_000;
pub(super) const PAIR_TIMEOUT_MS: u32 = 60_000;
pub(super) const CONNECT_TIMEOUT_MS: u32 = 18_000;
pub(super) const AUTO_RECONNECT_CONNECT_TIMEOUT_MS: u32 = 8_000;
pub(super) const CANCEL_PAIR_TIMEOUT_MS: u32 = 3_000;
pub(super) const ABORT_DISCONNECT_TIMEOUT_MS: u32 = 3_000;
/// How long to wait for Adapter1.Powered to flip true after BluedroidManager1.On.
pub(super) const MTK_POWER_SETTLE: Duration = Duration::from_secs(6);
/// Cold-boot wait for Bluedroid to finish loading persisted bonds into GetManagedObjects.
pub(super) const COLD_BOOT_DISCOVERY_WAIT: Duration = Duration::from_secs(6);
pub(super) const COLD_BOOT_POLL_STEP: Duration = Duration::from_secs(1);

pub(super) fn device_path(mac: &str) -> String {
    format!("{}/dev_{}", ADAPTER_PATH, mac.replace(':', "_"))
}

/// MediaTek Kobo Bluetooth backend (`com.kobo.mtk.bluedroid` D-Bus wrapper)
/// targeting Kobo Clara BW / Clara Colour / Libra Colour / Elipsa 2E.
pub struct MtkBluedroidBackend {
    pub(super) powered: bool,
    pub(super) scanning: bool,
    pub(super) status_text: String,
    pub(super) devices: Vec<BtDeviceRow>,
    /// Remembers the last non-empty name seen for each MAC (uppercased) so when MTK Bluedroid
    /// clears `Name` to `""` right after `Pair()`, the UI keeps showing the device name instead
    /// of a raw MAC address.
    pub(super) known_names: HashMap<String, String>,
    pub(super) was_activated: bool,
    pub(super) sink: Option<PairingSink>,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) agent: Option<PairingAgent>,
    pub(super) agent_registered: bool,
    pub(super) agent_error: Option<String>,
    pub(super) introspected: bool,
    pub(super) device_introspected: bool,
}

impl Default for MtkBluedroidBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MtkBluedroidBackend {
    pub fn new() -> Self {
        Self {
            powered: false,
            scanning: false,
            status_text: "Bluetooth 待機中".to_string(),
            devices: Vec::new(),
            known_names: HashMap::new(),
            was_activated: false,
            sink: None,
            cancel: None,
            agent: None,
            agent_registered: false,
            agent_error: None,
            introspected: false,
            device_introspected: false,
        }
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .map(|c| c.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    pub(super) fn has_active_pairing_prompt(&self) -> bool {
        self.sink.as_ref().map(|s| s.is_active()).unwrap_or(false)
    }

    pub(super) fn clear_pairing_prompt(&self) {
        if let Some(s) = self.sink.as_ref() {
            s.clear();
        }
    }

    pub(super) fn ensure_device_introspected(&mut self, dev_path: &str) {
        if !self.device_introspected {
            self.device_introspected = true;
            log_device_introspection_once(dev_path);
        }
    }
}

impl BluetoothBackend for MtkBluedroidBackend {
    fn attach_pairing_sink(&mut self, sink: PairingSink) {
        self.sink = Some(sink);
    }

    fn attach_cancel_flag(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel = Some(cancel);
    }

    fn refresh_status(&mut self) -> BtStatusSnapshot {
        self.refresh_status_inner()
    }

    fn set_powered(&mut self, enabled: bool) -> Result<(), String> {
        self.set_powered_inner(enabled)
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), String> {
        self.set_scanning_inner(enabled)
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
        self.connect_device_inner(mac, CONNECT_TIMEOUT_MS, BLE_CONNECT_TIMEOUT_MS)
    }

    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        self.auto_reconnect_device_inner(mac, fallback_name)
    }

    fn prepare_suspend(&mut self) {
        self.settle_discovery();
        if !is_wmt_ready() || !is_mtk_bus_running() || !self.query_powered() {
            return;
        }

        self.powered = true;
        for device in self
            .query_devices()
            .into_iter()
            .filter(|device| device.connected)
        {
            let path = device_path(&device.mac);
            match dbus_call_timeout(&path, "org.bluez.Device1.Disconnect", &[], Some(2_000)) {
                Ok(_) => eprintln!(
                    "[bt-suspend] Disconnected {} ({}) before suspend",
                    device.name, device.mac
                ),
                Err(e) => eprintln!(
                    "[bt-suspend] Disconnect({}) failed before suspend: {}",
                    device.mac, e
                ),
            }
        }

        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_millis(1_500) {
            if !crate::bluetooth::evdev_probe::has_evdev_keyboard() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        if crate::bluetooth::evdev_probe::has_evdev_keyboard() {
            eprintln!("[bt-suspend] Timed out waiting for evdev keyboard removal");
        }

        if std::env::var("MOMOJI_BT_POWER_OFF_ON_SUSPEND")
            .ok()
            .as_deref()
            == Some("1")
        {
            if let Err(e) = self.set_powered_inner(false) {
                eprintln!("[bt-suspend] Strategy B Bluetooth power-off failed: {}", e);
            }
        }
    }

    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        self.on_wake_health_check_inner()
    }

    fn disconnect_device(&mut self, mac: &str) -> Result<(), String> {
        self.disconnect_device_inner(mac)
    }

    fn remove_device(&mut self, mac: &str) -> Result<(), String> {
        self.remove_device_inner(mac)
    }
}
