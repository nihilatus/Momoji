use super::connect::{AuthFailContext, ConnectError};
use super::dbus_cli::{
    dbus_call, dbus_call_cancellable, dbus_call_cancellable_until, dbus_call_timeout, DbusError,
};
use super::diag::{log_adapter_connect_diagnostics, log_device_props};
use super::parser::{find_newly_paired_candidate, parse_managed_objects, DeviceConnectInfo};
use super::{
    MtkBluedroidBackend, ABORT_DISCONNECT_TIMEOUT_MS, CANCEL_PAIR_TIMEOUT_MS, PAIR_TIMEOUT_MS,
};
use crate::kernel::{BtDeviceRow, BtErrorKind, BtStatusKind};
use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PairOutcome {
    pub(super) just_paired: bool,
    pub(super) resolved_mac: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectConnectOutcome {
    Skipped,
    Connected,
    FallBackToPair,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PairCompletion {
    OriginalDevice,
    Resolved(String),
    Pending,
}

fn pair_completion(
    original_device_paired: bool,
    original_mac: &str,
    managed: &[BtDeviceRow],
    pre_pair_paired: &HashSet<String>,
) -> PairCompletion {
    if original_device_paired {
        return PairCompletion::OriginalDevice;
    }
    find_newly_paired_candidate(managed, original_mac, pre_pair_paired)
        .map(|device| PairCompletion::Resolved(device.mac.clone()))
        .unwrap_or(PairCompletion::Pending)
}

impl MtkBluedroidBackend {
    pub(super) fn cancel_pairing(&self, dev_path: &str) {
        match dbus_call_timeout(
            dev_path,
            "org.bluez.Device1.CancelPairing",
            &[],
            Some(CANCEL_PAIR_TIMEOUT_MS),
        ) {
            Ok(_) => eprintln!("[bt-mtk] CancelPairing({}) -> OK", dev_path),
            Err(e) => eprintln!("[bt-mtk] CancelPairing({}) -> {}", dev_path, e),
        }
    }

    /// Best-effort abort of a daemon-side `Device1.Connect` attempt after `dbus-send` was
    /// cancelled or timed out. Skipped if an evdev keyboard is already active so we never
    /// tear down a working link.
    pub(super) fn abort_pending_connect(&self, dev_path: &str) {
        if self.hid_probe.has_external_keyboard() {
            return;
        }
        match dbus_call_timeout(
            dev_path,
            "org.bluez.Device1.Disconnect",
            &[],
            Some(ABORT_DISCONNECT_TIMEOUT_MS),
        ) {
            Ok(_) => eprintln!("[bt-mtk] Abort-Connect Disconnect({}) -> OK", dev_path),
            Err(e) => eprintln!("[bt-mtk] Abort-Connect Disconnect({}) -> {}", dev_path, e),
        }
    }

    pub(super) fn wait_for_active_pairing_prompt_to_finish(&self, dev_path: &str, total: Duration) {
        let started = Instant::now();
        while self.has_active_pairing_prompt() && !self.is_cancelled() && started.elapsed() < total
        {
            if self.get_device_bool(dev_path, "Paired") {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    pub(super) fn get_device_bool(&self, dev_path: &str, prop: &str) -> bool {
        let prop_arg = format!("string:{}", prop);
        dbus_call(
            dev_path,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Device1", &prop_arg],
        )
        .map(|o| o.contains("boolean true"))
        .unwrap_or(false)
    }

    pub(super) fn wait_device_bool(&self, dev_path: &str, prop: &str, total: Duration) -> bool {
        let step = Duration::from_millis(300);
        let mut waited = Duration::ZERO;
        loop {
            if self.get_device_bool(dev_path, prop) {
                return true;
            }
            if self.is_cancelled() || waited >= total {
                return false;
            }
            thread::sleep(step);
            waited += step;
        }
    }

    pub(super) fn wait_device_disconnected(&self, dev_path: &str, total: Duration) -> bool {
        // [DEFAULT] Poll at 250 ms so cancellation and ACL teardown are observed promptly.
        let step = Duration::from_millis(250);
        let deadline = Instant::now() + total;
        loop {
            if self.is_cancelled() || Instant::now() >= deadline {
                return false;
            }
            match self.dbus_call_bounded(
                dev_path,
                "org.freedesktop.DBus.Properties.Get",
                &["string:org.bluez.Device1", "string:Connected"],
                1_000,
                Some(deadline),
            ) {
                Ok(out) if out.contains("boolean false") => return true,
                Err(DbusError::UnknownObject(_)) => return true,
                Err(DbusError::Cancelled) => return false,
                _ => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(step.min(remaining));
        }
    }

    pub(super) fn snapshot_paired_macs(&self) -> HashSet<String> {
        dbus_call(
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
            &[],
        )
        .map(|out| {
            parse_managed_objects(&out)
                .into_iter()
                .filter(|d| d.paired)
                .map(|d| d.mac.to_ascii_uppercase())
                .collect()
        })
        .unwrap_or_default()
    }

    /// Logs all paired/connected devices from `GetManagedObjects` after `Pair()` and returns
    /// a newly paired MAC if Bluedroid resolved a BLE RPA to a different Identity Address.
    pub(super) fn resolve_post_pair_mac(
        &self,
        original_mac: &str,
        pre_pair_paired: &HashSet<String>,
    ) -> Option<String> {
        let managed = self.get_managed_devices();
        self.log_post_pair_managed(&managed, original_mac);
        find_newly_paired_candidate(&managed, original_mac, pre_pair_paired)
            .map(|device| device.mac.clone())
    }

    fn get_managed_devices(&self) -> Vec<BtDeviceRow> {
        match dbus_call_timeout(
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
            &[],
            Some(1_000),
        ) {
            Ok(out) => parse_managed_objects(&out),
            Err(e) => {
                eprintln!("[bt-mtk] GetManagedObjects during Pair failed: {}", e);
                Vec::new()
            }
        }
    }

    fn log_post_pair_managed(&self, managed: &[BtDeviceRow], original_mac: &str) {
        let summary: Vec<String> = managed
            .iter()
            .filter(|d| d.paired || d.connected || d.mac.eq_ignore_ascii_case(original_mac))
            .map(|d| {
                format!(
                    "{}(name=\"{}\",paired={},conn={},hid={})",
                    d.mac, d.name, d.paired, d.connected, d.is_hid_candidate
                )
            })
            .collect();
        eprintln!("[bt-mtk] post-pair managed: [{}]", summary.join(", "));
    }

    pub(super) fn inspect_pair_completion(
        &self,
        original_mac: &str,
        pre_pair_paired: &HashSet<String>,
    ) -> PairCompletion {
        let managed = self.get_managed_devices();
        let original_paired = managed
            .iter()
            .any(|device| device.mac.eq_ignore_ascii_case(original_mac) && device.paired);
        pair_completion(original_paired, original_mac, &managed, pre_pair_paired)
    }

    fn wait_pair_completion(
        &self,
        original_mac: &str,
        pre_pair_paired: &HashSet<String>,
        total: Duration,
    ) -> PairCompletion {
        let start = Instant::now();
        loop {
            let completion = self.inspect_pair_completion(original_mac, pre_pair_paired);
            if completion != PairCompletion::Pending {
                return completion;
            }
            if self.is_cancelled() || start.elapsed() >= total {
                return PairCompletion::Pending;
            }
            thread::sleep(Duration::from_millis(300));
        }
    }

    /// Fast path for unpaired BLE HOGP (`0x1812`) or strictly identified Classic BR/EDR HID
    /// keyboards (`Class` peripheral+keyboard bit, `Appearance == 0`, or `0x1124`).
    /// On MTK Bluedroid, calling `Connect()` directly on an unpaired Classic HID keyboard
    /// atomically pairs, resolves SDP, and creates `/dev/uhid` (~1.47 s measured).
    /// Unadvertised Android BLE RPAs (`Class == 0` / `0x0500` without keyboard bit) are excluded
    /// so they never hit the half-bonded `connection timeout` quirk.
    pub(super) fn try_direct_unpaired_connect(
        &mut self,
        mac: &str,
        dev_path: &str,
        info: &DeviceConnectInfo,
        connect_timeout_ms: u32,
    ) -> Result<DirectConnectOutcome, ConnectError> {
        let is_ble_hid = info.is_ble_hid();
        let is_classic_hid = info.is_classic_hid_direct_connect();
        if (!is_ble_hid && !is_classic_hid)
            || info.paired
            || self.get_device_bool(dev_path, "Paired")
        {
            return Ok(DirectConnectOutcome::Skipped);
        }
        let label = if is_ble_hid {
            eprintln!(
                "[bt-mtk] BLE HID detected ({}, hogp={}, rand_prop={}); trying direct Connect before Pair",
                mac, info.has_ble_hogp, info.address_type_random
            );
            self.status = BtStatusKind::DirectBleConnecting {
                mac: mac.to_string(),
            };
            "Direct BLE Connect"
        } else {
            eprintln!(
                "[bt-mtk] Classic HID detected ({}, uuid={}, kbd_class={}, icon={}); trying direct Connect before Pair",
                mac, info.has_classic_hid, info.has_classic_keyboard_class, info.has_keyboard_icon
            );
            self.status = BtStatusKind::DirectConnecting {
                mac: mac.to_string(),
            };
            "Direct Classic Connect"
        };
        let t0 = Instant::now();
        let direct_res = dbus_call_cancellable(
            dev_path,
            "org.bluez.Device1.Connect",
            &[],
            connect_timeout_ms,
            self.cancel.as_deref(),
        );
        let elapsed = t0.elapsed().as_secs_f32();
        if self.is_cancelled() {
            self.abort_pending_connect(dev_path);
            self.clear_pairing_prompt();
            self.status = BtStatusKind::ConnectCancelled;
            return Err(ConnectError::Cancelled);
        }
        let (direct_timed_out, hard_non_timeout_err) = match &direct_res {
            Ok(_) => {
                eprintln!("[bt-mtk] {}({}) OK ({:.2}s)", label, mac, elapsed);
                (false, false)
            }
            Err(DbusError::AlreadyConnected) => {
                eprintln!(
                    "[bt-mtk] {}({}) returned AlreadyConnected ({:.2}s)",
                    label, mac, elapsed
                );
                (false, false)
            }
            Err(e) => {
                eprintln!(
                    "[bt-mtk] {}({}) returned ({:.2}s): {}",
                    label, mac, elapsed, e
                );
                let timed_out = matches!(e, DbusError::Timeout(_));
                (timed_out, !timed_out)
            }
        };
        let direct_ok = if hard_non_timeout_err && !self.has_active_pairing_prompt() {
            self.get_device_bool(dev_path, "Connected")
        } else {
            self.wait_device_bool(dev_path, "Connected", Duration::from_secs(5))
        };
        if direct_ok {
            if self.has_active_pairing_prompt() {
                eprintln!(
                    "[bt-mtk] {}({}) has active pairing prompt; waiting for pairing completion",
                    label, mac
                );
                self.wait_for_active_pairing_prompt_to_finish(
                    dev_path,
                    Duration::from_millis(PAIR_TIMEOUT_MS as u64),
                );
                if self.is_cancelled() {
                    self.cancel_pairing(dev_path);
                    self.abort_pending_connect(dev_path);
                    self.clear_pairing_prompt();
                    self.status = BtStatusKind::ConnectCancelled;
                    return Err(ConnectError::Cancelled);
                }
                if !self.get_device_bool(dev_path, "Connected") {
                    eprintln!(
                        "[bt-mtk] {}({}) dropped during pairing; falling back to Pair -> Connect",
                        label, mac
                    );
                    return Ok(DirectConnectOutcome::FallBackToPair);
                }
            }
            return Ok(DirectConnectOutcome::Connected);
        }
        if !self.is_cancelled() {
            if direct_timed_out {
                self.abort_pending_connect(dev_path);
            }
            eprintln!(
                "[bt-mtk] {} did not establish link ({}); falling back to Pair -> Connect",
                label, mac
            );
        }
        Ok(DirectConnectOutcome::FallBackToPair)
    }

    /// Pairs the device if not yet bonded. MTK Bluedroid never reliably exposes ServicesResolved.
    pub(super) fn ensure_paired(
        &mut self,
        mac: &str,
        dev_path: &str,
        pre_pair_paired: &HashSet<String>,
    ) -> Result<PairOutcome, ConnectError> {
        if !self.get_device_bool(dev_path, "Paired") {
            self.status = BtStatusKind::Pairing {
                mac: mac.to_string(),
            };
            let pair_t0 = Instant::now();
            eprintln!(
                "[bt-mtk] Pair({}) start (agent_registered={})",
                mac, self.agent_registered
            );
            let mut early_completion = PairCompletion::Pending;
            let mut check_completion = || {
                early_completion = self.inspect_pair_completion(mac, pre_pair_paired);
                early_completion != PairCompletion::Pending
            };
            let pair_res = dbus_call_cancellable_until(
                dev_path,
                "org.bluez.Device1.Pair",
                &[],
                PAIR_TIMEOUT_MS,
                self.cancel.as_deref(),
                Some(&mut check_completion),
            );
            let pair_err = match pair_res {
                Ok(Some(_)) => {
                    eprintln!(
                        "[bt-mtk] Pair({}) returned OK after {:.2}s",
                        mac,
                        pair_t0.elapsed().as_secs_f32()
                    );
                    None
                }
                Ok(None) => {
                    eprintln!(
                        "[bt-mtk] Pair({}) client wait ended early after {:.2}s (pairing observed)",
                        mac,
                        pair_t0.elapsed().as_secs_f32()
                    );
                    None
                }
                Err(DbusError::AlreadyExists) => {
                    eprintln!(
                        "[bt-mtk] Pair({}) returned AlreadyExists after {:.2}s",
                        mac,
                        pair_t0.elapsed().as_secs_f32()
                    );
                    None
                }
                Err(e) => {
                    eprintln!(
                        "[bt-mtk] Pair({}) returned err after {:.2}s: {}",
                        mac,
                        pair_t0.elapsed().as_secs_f32(),
                        e
                    );
                    Some(e)
                }
            };
            if self.is_cancelled() {
                self.cancel_pairing(dev_path);
                self.clear_pairing_prompt();
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            let completion = if early_completion != PairCompletion::Pending {
                early_completion.clone()
            } else {
                self.wait_pair_completion(mac, pre_pair_paired, Duration::from_secs(4))
            };
            if completion == PairCompletion::Pending {
                let managed = self.get_managed_devices();
                self.log_post_pair_managed(&managed, mac);
                let _ = log_device_props("pair-failed", dev_path);
                self.clear_pairing_prompt();
                self.cancel_pairing(dev_path);
                let err = match pair_err {
                    Some(DbusError::AuthFailed(raw_reason)) => ConnectError::AuthFailed {
                        context: AuthFailContext::Pair,
                        raw_reason,
                    },
                    Some(other) => ConnectError::Other(BtErrorKind::PairingFailed {
                        cause: Box::new(other.to_bt_error()),
                    }),
                    None => ConnectError::Other(BtErrorKind::PairingFailedPairedFalse),
                };
                self.status = BtStatusKind::PairingFailed {
                    mac: mac.to_string(),
                };
                return Err(err);
            }
            let resolved_mac = match completion {
                PairCompletion::OriginalDevice => None,
                PairCompletion::Resolved(resolved_mac) => Some(resolved_mac),
                PairCompletion::Pending => unreachable!(),
            };
            self.clear_pairing_prompt();
            let _ = log_device_props("post-pair", dev_path);
            if self.is_cancelled() {
                self.status = BtStatusKind::ConnectCancelled;
                return Err(ConnectError::Cancelled);
            }
            return Ok(PairOutcome {
                just_paired: true,
                resolved_mac,
            });
        }

        Ok(PairOutcome {
            just_paired: false,
            resolved_mac: None,
        })
    }

    /// Calls `Device1.Connect` (never unsupported `ConnectProfile`), handles timeout/cancel
    /// cleanup, and waits for `Connected=true`.
    pub(super) fn establish_dbus_connection(
        &mut self,
        mac: &str,
        dev_path: &str,
        connect_timeout_ms: u32,
    ) -> Result<(), ConnectError> {
        eprintln!(
            "[bt-mtk] /dev/uhid exists={}",
            Path::new("/dev/uhid").exists()
        );

        // 2) Connect device (never use unsupported ConnectProfile).
        self.status = BtStatusKind::Connecting {
            mac: mac.to_string(),
        };
        let connect_t0 = Instant::now();
        let mut connect_err: Option<DbusError> = None;
        match dbus_call_cancellable(
            dev_path,
            "org.bluez.Device1.Connect",
            &[],
            connect_timeout_ms,
            self.cancel.as_deref(),
        ) {
            Ok(_) => eprintln!(
                "[bt-mtk] Connect({}) OK ({:.2}s)",
                mac,
                connect_t0.elapsed().as_secs_f32()
            ),
            Err(DbusError::AlreadyConnected) => {
                eprintln!(
                    "[bt-mtk] Connect({}) returned AlreadyConnected ({:.2}s)",
                    mac,
                    connect_t0.elapsed().as_secs_f32()
                );
            }
            Err(e) => {
                eprintln!(
                    "[bt-mtk] Connect({}) failed ({:.2}s): {}",
                    mac,
                    connect_t0.elapsed().as_secs_f32(),
                    e
                );
                connect_err = Some(e);
            }
        }
        self.clear_pairing_prompt();
        if self.is_cancelled() {
            self.abort_pending_connect(dev_path);
            self.status = BtStatusKind::ConnectCancelled;
            return Err(ConnectError::Cancelled);
        }

        let connected = self.wait_device_bool(dev_path, "Connected", Duration::from_secs(6));
        if !connected {
            if matches!(connect_err, Some(DbusError::Timeout(_))) {
                self.abort_pending_connect(dev_path);
            }
            log_adapter_connect_diagnostics();
            let _ = self.resolve_post_pair_mac(mac, &HashSet::new());
            let reason = match &connect_err {
                Some(e) => e.to_string(),
                None => "Connected=false".to_string(),
            };
            eprintln!("[bt-mtk] Connect({}) not established: {}", mac, reason);
            let err = match connect_err {
                Some(DbusError::AuthFailed(raw_reason)) => ConnectError::AuthFailed {
                    context: AuthFailContext::Connect,
                    raw_reason,
                },
                Some(other) => ConnectError::Other(BtErrorKind::ConnectFailed {
                    cause: Box::new(other.to_bt_error()),
                }),
                None => ConnectError::Other(BtErrorKind::ConnectFailedConnectedFalse),
            };
            self.status = BtStatusKind::ConnectFailed {
                mac: mac.to_string(),
            };
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
