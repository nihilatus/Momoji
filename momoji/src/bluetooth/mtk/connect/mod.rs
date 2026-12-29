mod flows;

use super::dbus_cli::{dbus_call, dbus_call_cancellable, DbusError, ADAPTER_PATH};
use super::diag::{
    bt_debug_enabled, log_adapter_connect_diagnostics, log_bt_kernel_tail, log_device_props,
    log_input_devices,
};
#[cfg(test)]
use super::pairing::{DirectConnectOutcome, PairCompletion, PairOutcome};
use super::parser::{
    find_reconnect_candidate, parse_connect_info, DeviceConnectInfo, UUID_BLE_HOGP,
    UUID_CLASSIC_HID,
};
use super::radio::is_wmt_ready;
use super::{
    device_path, MtkBluedroidBackend, AUTO_RECONNECT_CONNECT_TIMEOUT_MS, COLD_BOOT_DISCOVERY_WAIT,
    COLD_BOOT_POLL_STEP, PAIR_TIMEOUT_MS,
};
use crate::bluetooth::keyboard_match::has_keyboard_for_device;
use crate::bluetooth::{AutoReconnectOutcome, ConnectOutcome};
use crate::kernel::{BtDeviceRow, BtErrorKind, BtStatusKind};
use flows::{
    run_post_pair_acl_retry_once, run_unpaired_connect_step, MtkPostPairAclRetry,
    MtkUnpairedConnectFlow, UnpairedConnectStep,
};
#[cfg(test)]
use flows::{PostPairAclRetryOps, UnpairedConnectFlowOps};
#[cfg(test)]
use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::bluetooth::mtk) enum AuthFailContext {
    Pair,
    Connect,
}

/// Typed error for the Pair/Connect flow inside `mtk/`, replacing control flow
/// driven by matching UI text or re-scanning already-formatted, truncated error
/// strings. Converted to [`BtErrorKind`] only at the `BluetoothBackend` boundary
/// via [`ConnectError::to_bt_error`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::bluetooth::mtk) enum ConnectError {
    Cancelled,
    HidNotEstablished,
    /// `context` identifies pair vs connect; `raw_reason` is the complete,
    /// untruncated `DbusError::AuthFailed` payload. UI truncation happens only in `locale`.
    AuthFailed {
        context: AuthFailContext,
        raw_reason: String,
    },
    Other(BtErrorKind),
}

impl ConnectError {
    pub(in crate::bluetooth::mtk) fn to_bt_error(&self) -> BtErrorKind {
        match self {
            ConnectError::Cancelled => BtErrorKind::Cancelled,
            ConnectError::HidNotEstablished => BtErrorKind::HidNotEstablished,
            ConnectError::AuthFailed {
                context,
                raw_reason,
            } => {
                let reason = raw_reason.clone();
                match context {
                    AuthFailContext::Pair => BtErrorKind::PairingAuthFailed { reason },
                    AuthFailContext::Connect => BtErrorKind::ConnectAuthFailed { reason },
                }
            }
            ConnectError::Other(err) => err.clone(),
        }
    }
}

/// Maps a typed connect failure to an auto-reconnect outcome. Pure: the caller
/// owns the `self.status` side effect for the `BondInvalid` case.
fn map_connect_error_to_auto_reconnect(
    target_mac: &str,
    cancelled: bool,
    err: ConnectError,
) -> AutoReconnectOutcome {
    if cancelled {
        return AutoReconnectOutcome::Cancelled;
    }
    match err {
        ConnectError::Cancelled => AutoReconnectOutcome::Cancelled,
        ConnectError::HidNotEstablished => AutoReconnectOutcome::HidNotEstablished {
            mac: target_mac.to_string(),
        },
        ConnectError::AuthFailed { raw_reason, .. } => AutoReconnectOutcome::BondInvalid {
            mac: target_mac.to_string(),
            reason: raw_reason,
        },
        ConnectError::Other(err) => AutoReconnectOutcome::NotReady(err),
    }
}

fn build_connect_outcome(
    devices: &[BtDeviceRow],
    target_mac: &str,
    paired: bool,
) -> ConnectOutcome {
    let name = devices
        .iter()
        .find(|d| d.mac.eq_ignore_ascii_case(target_mac))
        .map(|d| d.name.clone());
    ConnectOutcome {
        mac: target_mac.to_string(),
        name,
        paired,
    }
}

impl MtkBluedroidBackend {
    pub(in crate::bluetooth::mtk) fn connect_device_inner(
        &mut self,
        mac: &str,
        connect_timeout_ms: u32,
        ble_connect_timeout_ms: u32,
    ) -> Result<ConnectOutcome, ConnectError> {
        self.clear_pairing_prompt();
        if !self.powered {
            self.set_powered_inner(true).map_err(ConnectError::Other)?;
        }
        if self.is_cancelled() {
            return Err(ConnectError::Cancelled);
        }
        // Stop both our own scan and any leftover daemon discovery loop before Pair/Connect.
        self.settle_discovery();
        self.set_adapter_bool("Pairable", true);
        // [HARDWARE] Classic BR/EDR HID keyboards fail to reconnect while Discoverable=false.
        self.set_adapter_bool("Discoverable", true);
        self.ensure_agent();
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);

        let connect_info = match log_device_props("pre-connect", &dev_path) {
            Ok(props) => parse_connect_info(&props),
            Err(e) => {
                if matches!(e, DbusError::UnknownObject(_)) {
                    self.status = BtStatusKind::DeviceNotFound {
                        mac: mac.to_string(),
                    };
                    return Err(ConnectError::Other(BtErrorKind::DeviceNotFound));
                }
                DeviceConnectInfo::default()
            }
        };

        // [HARDWARE] Kobo MTK Bluedroid rejects `Device1.Pair()` unless `Trusted=true` first.
        if !connect_info.trusted {
            if let Err(e) = dbus_call(
                &dev_path,
                "org.freedesktop.DBus.Properties.Set",
                &[
                    "string:org.bluez.Device1",
                    "string:Trusted",
                    "variant:boolean:true",
                ],
            ) {
                eprintln!("[bt-mtk] Pre-pair Set Trusted({}) failed: {}", mac, e);
            } else {
                let _ = self.wait_device_bool(&dev_path, "Trusted", Duration::from_secs(2));
            }
        }

        if self.is_cancelled() {
            self.clear_pairing_prompt();
            return Err(ConnectError::Cancelled);
        }

        let unpaired_step = {
            let mut flow = MtkUnpairedConnectFlow {
                backend: self,
                mac,
                dev_path: &dev_path,
                connect_info: &connect_info,
                ble_connect_timeout_ms,
            };
            run_unpaired_connect_step(&mut flow, connect_info.paired, mac)
        };
        let unpaired_step = match unpaired_step {
            Ok(step) => step,
            Err(ConnectError::Cancelled) => {
                self.clear_pairing_prompt();
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            Err(err) => return Err(err),
        };

        let mut target_mac = mac.to_string();
        let mut target_path = dev_path;
        let just_paired = match unpaired_step {
            UnpairedConnectStep::ConnectedDirectly => {
                !connect_info.paired && self.get_device_bool(&target_path, "Paired")
            }
            UnpairedConnectStep::NeedsDbusConnect {
                pre_pair_paired,
                pair_outcome,
            } => {
                let resolved_mac = pair_outcome.resolved_mac.or_else(|| {
                    (pair_outcome.just_paired && !self.get_device_bool(&target_path, "Connected"))
                        .then(|| self.resolve_post_pair_mac(&target_mac, &pre_pair_paired))
                        .flatten()
                });
                if let Some(resolved_mac) = resolved_mac {
                    if !self.get_device_bool(&target_path, "Connected") {
                        eprintln!(
                            "[bt-mtk] Post-pair BLE RPA resolved: {} -> {}",
                            target_mac, resolved_mac
                        );
                        if let Some(name) = self
                            .known_names
                            .get(&target_mac.to_ascii_uppercase())
                            .cloned()
                        {
                            self.known_names
                                .entry(resolved_mac.to_ascii_uppercase())
                                .or_insert(name);
                        }
                        target_mac = resolved_mac;
                        target_path = device_path(&target_mac);
                    }
                }
                self.establish_dbus_connection(&target_mac, &target_path, connect_timeout_ms)?;
                pair_outcome.just_paired
            }
        };

        if self.has_active_pairing_prompt() {
            eprintln!(
                "[bt-mtk] Waiting for active pairing prompt before checking HID keyboard for {}",
                target_mac
            );
            self.wait_for_active_pairing_prompt_to_finish(
                &target_path,
                Duration::from_millis(PAIR_TIMEOUT_MS as u64),
            );
            if self.is_cancelled() {
                self.cancel_pairing(&target_path);
                self.abort_pending_connect(&target_path);
                self.clear_pairing_prompt();
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
        }

        if let Ok(props) = log_device_props("post-connect", &target_path) {
            let has_hid = props.contains(UUID_CLASSIC_HID) || props.contains(UUID_BLE_HOGP);
            eprintln!("[bt-mtk] post-connect HID UUID present={}", has_hid);
        }
        log_input_devices("post-connect", self.hid_probe.as_ref());
        let mut kbd_ready =
            self.wait_for_live_hid_keyboard_for(&target_mac, Duration::from_secs(4));
        let has_unverified_uhid_keyboard = !kbd_ready && self.hid_probe.has_external_keyboard();
        let retry_result = {
            let mut retry = MtkPostPairAclRetry {
                backend: self,
                target_mac: &target_mac,
                target_path: &target_path,
                connect_timeout_ms,
            };
            run_post_pair_acl_retry_once(
                &mut retry,
                just_paired,
                kbd_ready,
                has_unverified_uhid_keyboard,
            )
        };
        match retry_result {
            Ok(ready) => kbd_ready = ready,
            Err(ConnectError::HidNotEstablished) => {}
            Err(ConnectError::Cancelled) => {
                self.clear_pairing_prompt();
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            Err(err) => {
                log_bt_kernel_tail();
                log_adapter_connect_diagnostics();
                return Err(err);
            }
        }
        if !kbd_ready || bt_debug_enabled() {
            log_bt_kernel_tail();
        }

        let paired_now = self.get_device_bool(&target_path, "Paired");
        let devices = self.query_devices();
        let outcome = build_connect_outcome(&devices, &target_mac, paired_now);
        let display = outcome.name.as_deref().unwrap_or(&target_mac).to_string();

        if kbd_ready {
            self.clear_pairing_prompt();
            self.status = BtStatusKind::ConnectedReady { display };
            Ok(outcome)
        } else {
            eprintln!(
                "[bt-mtk] WARNING: {} connected on D-Bus, but no associated HID keyboard evdev appeared",
                target_mac
            );
            self.clear_pairing_prompt();
            if self.is_cancelled() {
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            if !self.hid_probe.has_external_keyboard() {
                if !self.is_cancelled() {
                    let disconnect = dbus_call_cancellable(
                        &target_path,
                        "org.bluez.Device1.Disconnect",
                        &[],
                        2_000,
                        self.cancel.as_deref(),
                    );
                    if let Err(e) = disconnect {
                        eprintln!(
                            "[bt-mtk] Disconnect({}) after missing HID failed: {}",
                            target_mac, e
                        );
                    }
                }
            } else {
                eprintln!(
                    "[bt-mtk] Keeping {} connected because another keyboard input is active and device ownership is unverified",
                    target_mac
                );
            }
            if self.is_cancelled() {
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            self.status = BtStatusKind::ConnectedHidUnverified { display };
            Err(ConnectError::HidNotEstablished)
        }
    }

    fn has_live_hid_keyboard_for(&mut self, mac: &str) -> bool {
        if !is_wmt_ready() || !self.query_powered() {
            return false;
        }
        self.powered = true;
        if !self.get_device_bool(&device_path(mac), "Connected") {
            return false;
        }
        let devices = self.query_devices();
        let connected_devices: Vec<(String, String)> = devices
            .iter()
            .filter(|device| device.connected)
            .map(|device| (device.mac.clone(), device.name.clone()))
            .collect();
        let keyboard_nodes = self.hid_probe.external_keyboard_nodes();
        has_keyboard_for_device(mac, &connected_devices, &keyboard_nodes)
    }

    pub(super) fn wait_for_live_hid_keyboard_for(&mut self, mac: &str, total: Duration) -> bool {
        let step = Duration::from_millis(300);
        let mut waited = Duration::ZERO;
        loop {
            if self.has_live_hid_keyboard_for(mac) {
                return true;
            }
            if self.is_cancelled() || waited >= total {
                return false;
            }
            thread::sleep(step);
            waited += step;
        }
    }

    pub(in crate::bluetooth::mtk) fn auto_reconnect_device_inner(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        if self.has_live_hid_keyboard_for(mac) {
            eprintln!(
                "[bt-mtk] AutoReconnect({}) skipped: live evdev keyboard is connected",
                mac
            );
            return AutoReconnectOutcome::AlreadyActive;
        }
        if self.hid_probe.has_external_keyboard() {
            eprintln!("[bt-mtk] Stale/zombie uhid detected; proceeding with reconnect");
        }
        if self.is_cancelled() {
            return AutoReconnectOutcome::Cancelled;
        }
        if let Err(e) = self.set_powered_inner(true) {
            return AutoReconnectOutcome::NotReady(e);
        }

        // Wait up to 6s on cold boot for Bluedroid to finish populating GetManagedObjects
        // with persisted bonds before concluding the device is missing.
        let poll_start = Instant::now();
        let mut resolved_mac: Option<String> = None;
        loop {
            if self.has_live_hid_keyboard_for(mac) {
                eprintln!(
                    "[bt-mtk] AutoReconnect({}) stopped: live evdev keyboard became active during wait",
                    mac
                );
                return AutoReconnectOutcome::AlreadyActive;
            }
            if self.is_cancelled() {
                return AutoReconnectOutcome::Cancelled;
            }
            let managed = dbus_call(
                "/",
                "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
                &[],
            )
            .map(|out| self.resolve_managed_devices(&out))
            .unwrap_or_default();
            if let Some(cand) = find_reconnect_candidate(&managed, mac, fallback_name) {
                if !cand.mac.eq_ignore_ascii_case(mac) {
                    eprintln!(
                        "[bt-mtk] AutoReconnect RPA fallback matched paired HID \"{}\" ({} -> {})",
                        cand.name, mac, cand.mac
                    );
                }
                resolved_mac = Some(cand.mac.clone());
                break;
            }
            if poll_start.elapsed() >= COLD_BOOT_DISCOVERY_WAIT {
                break;
            }
            thread::sleep(COLD_BOOT_POLL_STEP);
        }

        let Some(target_mac) = resolved_mac else {
            eprintln!(
                "[bt-mtk] AutoReconnect({}) skipped after {:.1}s: device missing or unpaired (stale BLE RPA?)",
                mac,
                poll_start.elapsed().as_secs_f32()
            );
            return AutoReconnectOutcome::NotReady(BtErrorKind::PairedDeviceNotFound);
        };

        match self.connect_device_inner(
            &target_mac,
            AUTO_RECONNECT_CONNECT_TIMEOUT_MS,
            AUTO_RECONNECT_CONNECT_TIMEOUT_MS,
        ) {
            Ok(outcome) => AutoReconnectOutcome::Connected {
                mac: outcome.mac.clone(),
                outcome,
            },
            Err(err) => {
                let outcome =
                    map_connect_error_to_auto_reconnect(&target_mac, self.is_cancelled(), err);
                if matches!(outcome, AutoReconnectOutcome::BondInvalid { .. }) {
                    self.status = BtStatusKind::BondInvalid { mac: target_mac };
                }
                outcome
            }
        }
    }

    pub(in crate::bluetooth::mtk) fn disconnect_device_inner(
        &mut self,
        mac: &str,
    ) -> Result<(), BtErrorKind> {
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);
        dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[]).map_err(|e| e.to_bt_error())?;
        self.status = BtStatusKind::Disconnected {
            mac: mac.to_string(),
        };
        Ok(())
    }

    pub(in crate::bluetooth::mtk) fn remove_device_inner(
        &mut self,
        mac: &str,
    ) -> Result<(), BtErrorKind> {
        if !self.powered {
            self.set_powered_inner(true)?;
        }
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);
        let _ = dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[]);
        let obj_arg = format!("objpath:{}", dev_path);
        dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.RemoveDevice", &[&obj_arg])
            .map_err(|e| e.to_bt_error())?;
        self.known_names.remove(&mac.to_ascii_uppercase());
        eprintln!("[bt-mtk] RemoveDevice({}) OK", mac);
        self.status = BtStatusKind::Removed {
            mac: mac.to_string(),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
