mod adapter;
mod bt_config;
mod connect;
mod dbus_cli;
mod diag;
mod pairing;
mod parser;
mod radio;

#[allow(unused_imports)] // public re-export kept for test/support callers on all platforms
pub use parser::parse_managed_objects;

use crate::bluetooth::agent::PairingAgent;
use crate::bluetooth::{
    AutoReconnectOutcome, BluetoothBackend, BtStatusSnapshot, ConnectOutcome, PairingSink,
    WakeHealthReport,
};
use crate::kernel::HidProbe;
#[cfg(test)]
use crate::kernel::NoopHidProbe;
use crate::kernel::{BtDeviceRow, BtErrorKind, BtStatusKind};
use dbus_cli::{dbus_call_cancellable, DbusError, ADAPTER_PATH};
use diag::log_device_introspection_once;
use radio::is_wmt_ready;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Bounded timeouts so a stalled Pair/Connect never freezes the BT worker forever, while still
/// giving physical keyboard users 60 seconds to read and type a 6-digit PIN on E-Ink.
pub(super) const BLE_CONNECT_TIMEOUT_MS: u32 = 60_000;
pub(super) const PAIR_TIMEOUT_MS: u32 = 60_000;
pub(super) const CONNECT_TIMEOUT_MS: u32 = 18_000;
/// [HARDWARE] `mtkbtd`'s internal `Device1.Connect` timeout is ~15.2 s; keeping auto-reconnect
/// at 18 s prevents mid-flight `NoReply` + `Abort-Connect Disconnect` loops.
pub(super) const AUTO_RECONNECT_CONNECT_TIMEOUT_MS: u32 = 18_000;
/// [DEFAULT] Cold `BluedroidManager1.On` activation took ~3.15 s on device; 10 s gives headroom
/// before escalating to daemon restart recovery.
pub(super) const BLUEDROID_ON_TIMEOUT_MS: u32 = 10_000;
/// [DEFAULT] Headroom for `Adapter1.Set(Powered=true)` immediately after cold activation.
pub(super) const ADAPTER_POWER_SET_TIMEOUT_MS: u32 = 5_000;
/// [DEFAULT] Bounded timeout for `Powered=false` / `BluedroidManager1.Off` when actively powered.
pub(super) const POWER_OFF_CALL_TIMEOUT_MS: u32 = 3_000;
/// [DEFAULT] Cancellable settle pause after post-pair ACL disconnect before retrying `Connect()`.
pub(super) const POST_DISCONNECT_SETTLE: Duration = Duration::from_millis(1_000);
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

pub(super) fn remaining_budget_ms(deadline: Option<Instant>, max_timeout_ms: u32) -> Option<u32> {
    let Some(deadline) = deadline else {
        return Some(max_timeout_ms);
    };
    let rem_ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if rem_ms < 100 {
        None
    } else {
        Some(rem_ms.min(u128::from(max_timeout_ms)) as u32)
    }
}

/// MediaTek Kobo Bluetooth backend (`com.kobo.mtk.bluedroid` D-Bus wrapper)
/// targeting Kobo Clara BW / Clara Colour / Libra Colour / Elipsa 2E.
pub struct MtkBluedroidBackend {
    pub(super) powered: bool,
    pub(super) scanning: bool,
    pub(super) status: BtStatusKind,
    pub(super) devices: Vec<BtDeviceRow>,
    /// Remembers the last non-empty name seen for each MAC (uppercased) so when MTK Bluedroid
    /// clears `Name` to `""` right after `Pair()`, the UI keeps showing the device name instead
    /// of a raw MAC address. Works alongside the read-only `bt_config.conf` fallback (which is
    /// never inserted into this cache).
    pub(super) known_names: HashMap<String, String>,
    pub(super) bt_config_path: PathBuf,
    pub(super) was_activated: bool,
    pub(super) sink: Option<PairingSink>,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) agent: Option<PairingAgent>,
    pub(super) agent_registered: bool,
    pub(super) agent_error: Option<String>,
    pub(super) introspected: bool,
    pub(super) device_introspected: bool,
    pub(super) hid_probe: Arc<dyn HidProbe>,
}

impl MtkBluedroidBackend {
    pub fn new(hid_probe: Arc<dyn HidProbe>) -> Self {
        Self {
            powered: false,
            scanning: false,
            status: BtStatusKind::Idle,
            devices: Vec::new(),
            known_names: HashMap::new(),
            bt_config_path: bt_config::default_bt_config_path(),
            was_activated: false,
            sink: None,
            cancel: None,
            agent: None,
            agent_registered: false,
            agent_error: None,
            introspected: false,
            device_introspected: false,
            hid_probe,
        }
    }

    #[cfg(test)]
    pub(super) fn with_bt_config_path(bt_config_path: PathBuf) -> Self {
        Self {
            bt_config_path,
            ..Self::new(Arc::new(NoopHidProbe))
        }
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .map(|c| c.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    fn dbus_call_bounded(
        &self,
        object_path: &str,
        method: &str,
        extra_args: &[&str],
        max_timeout_ms: u32,
        deadline: Option<Instant>,
    ) -> Result<String, DbusError> {
        if self.is_cancelled() {
            return Err(DbusError::Cancelled);
        }
        let Some(timeout_ms) = remaining_budget_ms(deadline, max_timeout_ms) else {
            return Err(DbusError::Timeout(None));
        };
        dbus_call_cancellable(
            object_path,
            method,
            extra_args,
            timeout_ms,
            self.cancel.as_deref(),
        )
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
            if !diag::bt_debug_enabled() {
                return;
            }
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

    fn set_powered(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        self.set_powered_inner(enabled)
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        self.set_scanning_inner(enabled)
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, BtErrorKind> {
        self.connect_device_inner(mac, CONNECT_TIMEOUT_MS, BLE_CONNECT_TIMEOUT_MS)
            .map_err(|e| e.to_bt_error())
    }

    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        self.auto_reconnect_device_inner(mac, fallback_name)
    }

    fn prepare_suspend(&mut self) {
        self.prepare_suspend_until(Instant::now() + Duration::from_secs(6));
    }

    fn prepare_suspend_until(&mut self, deadline: Instant) {
        self.clear_pairing_prompt();
        self.settle_discovery_until(Some(deadline));
        if self.is_cancelled() || remaining_budget_ms(Some(deadline), 1_000).is_none() {
            return;
        }
        if !is_wmt_ready()
            || !self.is_mtk_bus_running_until(Some(deadline))
            || !self.query_powered_until(Some(deadline))
        {
            return;
        }

        self.powered = true;
        if !self.is_cancelled() {
            let _ = self.dbus_call_bounded(
                ADAPTER_PATH,
                "org.freedesktop.DBus.Properties.Set",
                &[
                    "string:org.bluez.Adapter1",
                    "string:Discoverable",
                    "variant:boolean:false",
                ],
                1_000,
                Some(deadline),
            );
        }
        for device in self
            .query_devices_until(Some(deadline))
            .into_iter()
            .filter(|device| device.connected)
        {
            if self.is_cancelled() || remaining_budget_ms(Some(deadline), 1_500).is_none() {
                return;
            }
            let path = device_path(&device.mac);
            match self.dbus_call_bounded(
                &path,
                "org.bluez.Device1.Disconnect",
                &[],
                1_500,
                Some(deadline),
            ) {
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

        let evdev_deadline = deadline.min(Instant::now() + Duration::from_millis(1_500));
        while Instant::now() < evdev_deadline && !self.is_cancelled() {
            if !self.hid_probe.has_external_keyboard() {
                break;
            }
            let step = evdev_deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100));
            if step.is_zero() {
                break;
            }
            std::thread::sleep(step);
        }
        if !self.is_cancelled() && self.hid_probe.has_external_keyboard() {
            eprintln!("[bt-suspend] Timed out waiting for evdev keyboard removal");
        }

        if !self.is_cancelled() && crate::bluetooth::bt_power_off_on_suspend_enabled() {
            if remaining_budget_ms(Some(deadline), 1_000).is_some() {
                match self.set_powered_off_until(Some(deadline)) {
                    Ok(()) => {
                        if !self.is_cancelled() {
                            eprintln!("[bt-suspend] Powered off Bluetooth before suspend");
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "[bt-suspend] Bluetooth power-off before suspend failed: {}",
                            e
                        );
                    }
                }
            } else {
                eprintln!("[bt-suspend] Insufficient suspend budget left to power off Bluetooth");
            }
        }
    }

    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        self.on_wake_health_check_inner()
    }

    fn ensure_discoverable_for_reconnect(&mut self) {
        if self.powered && is_wmt_ready() && !self.is_cancelled() {
            self.set_adapter_bool("Discoverable", true);
        }
    }

    fn disconnect_device(&mut self, mac: &str) -> Result<(), BtErrorKind> {
        self.disconnect_device_inner(mac)
    }

    fn remove_device(&mut self, mac: &str) -> Result<(), BtErrorKind> {
        self.remove_device_inner(mac)
    }
}

#[cfg(test)]
mod tests;
