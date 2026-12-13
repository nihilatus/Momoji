use super::dbus_cli::{dbus_call, dbus_call_cancellable, dbus_call_timeout};
use super::diag::log_device_props;
use super::parser::{is_timeout_err, parse_managed_objects, short_err, DeviceConnectInfo};
use super::{
    MtkBluedroidBackend, ABORT_DISCONNECT_TIMEOUT_MS, CANCEL_PAIR_TIMEOUT_MS, PAIR_TIMEOUT_MS,
};
use crate::bluetooth::evdev_probe::has_evdev_keyboard;
use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

impl MtkBluedroidBackend {
    fn cancel_pairing(&self, dev_path: &str) {
        match dbus_call_timeout(
            dev_path,
            "org.bluez.Device1.CancelPairing",
            &[],
            Some(CANCEL_PAIR_TIMEOUT_MS),
        ) {
            Ok(_) => eprintln!("[bt-mtk] CancelPairing({}) -> OK", dev_path),
            Err(e) => eprintln!("[bt-mtk] CancelPairing({}) -> {}", dev_path, short_err(&e)),
        }
    }

    /// Best-effort abort of a daemon-side `Device1.Connect` attempt after `dbus-send` was
    /// cancelled or timed out. Skipped if an evdev keyboard is already active so we never
    /// tear down a working link.
    fn abort_pending_connect(&self, dev_path: &str) {
        if has_evdev_keyboard() {
            return;
        }
        match dbus_call_timeout(
            dev_path,
            "org.bluez.Device1.Disconnect",
            &[],
            Some(ABORT_DISCONNECT_TIMEOUT_MS),
        ) {
            Ok(_) => eprintln!("[bt-mtk] Abort-Connect Disconnect({}) -> OK", dev_path),
            Err(e) => eprintln!(
                "[bt-mtk] Abort-Connect Disconnect({}) -> {}",
                dev_path,
                short_err(&e)
            ),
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
        let managed = dbus_call(
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
            &[],
        )
        .map(|out| parse_managed_objects(&out))
        .unwrap_or_default();
        let summary: Vec<String> = managed
            .iter()
            .filter(|d| d.paired || d.connected || d.mac.eq_ignore_ascii_case(original_mac))
            .map(|d| {
                format!(
                    "{}(name=\"{}\",paired={},conn={},hid={})",
                    d.mac, d.name, d.paired, d.connected, d.is_hid
                )
            })
            .collect();
        eprintln!("[bt-mtk] post-pair managed: [{}]", summary.join(", "));

        managed
            .iter()
            .find(|d| {
                d.paired
                    && !d.mac.eq_ignore_ascii_case(original_mac)
                    && !pre_pair_paired.contains(&d.mac.to_ascii_uppercase())
            })
            .map(|d| d.mac.clone())
    }

    /// Fast path for BLE HOGP (0x1812) devices that are not yet bonded:
    /// only used when `UUIDs` explicitly advertises HOGP `0x1812` or `AddressType="random"`.
    /// On MTK Bluedroid, calling `Connect()` before `Pair()` on an unadvertised Android RPA
    /// causes a half-bonded state (`Paired=true` on Kobo, unpaired on phone) and `connection timeout`.
    pub(super) fn try_direct_ble_connect(
        &mut self,
        mac: &str,
        dev_path: &str,
        info: &DeviceConnectInfo,
        connect_timeout_ms: u32,
    ) -> Result<bool, String> {
        let is_ble_hid = info.is_ble_hid();
        if !is_ble_hid || info.paired || self.get_device_bool(dev_path, "Paired") {
            return Ok(false);
        }
        eprintln!(
            "[bt-mtk] BLE HID detected ({}, hogp={}, rand_prop={}); trying direct Connect before Pair",
            mac, info.has_ble_hogp, info.address_type_random
        );
        self.status_text = format!("BLE直接接続中 ({})...", mac);
        let direct_res = dbus_call_cancellable(
            dev_path,
            "org.bluez.Device1.Connect",
            &[],
            connect_timeout_ms,
            self.cancel.as_deref(),
        );
        if self.is_cancelled() {
            self.abort_pending_connect(dev_path);
            self.clear_pairing_prompt();
            self.status_text = "接続を中止しました".to_string();
            return Err("キャンセルされました".to_string());
        }
        let direct_timed_out = match &direct_res {
            Ok(_) => {
                eprintln!("[bt-mtk] Direct BLE Connect({}) OK", mac);
                false
            }
            Err(e) if e.contains("AlreadyConnected") => {
                eprintln!(
                    "[bt-mtk] Direct BLE Connect({}) returned AlreadyConnected",
                    mac
                );
                false
            }
            Err(e) => {
                eprintln!(
                    "[bt-mtk] Direct BLE Connect({}) returned: {}",
                    mac,
                    short_err(e)
                );
                is_timeout_err(e)
            }
        };
        let direct_ok = self.wait_device_bool(dev_path, "Connected", Duration::from_secs(5))
            || has_evdev_keyboard();
        if direct_ok {
            return Ok(true);
        }
        if !self.is_cancelled() {
            if direct_timed_out {
                self.abort_pending_connect(dev_path);
            }
            eprintln!(
                "[bt-mtk] Direct BLE Connect did not establish link ({}); falling back to Pair -> Connect",
                mac
            );
        }
        Ok(false)
    }

    /// Pairs the device if not yet bonded and waits for post-pair `ServicesResolved`.
    /// Returns `Ok(true)` if a new bond was just created.
    pub(super) fn ensure_paired(&mut self, mac: &str, dev_path: &str) -> Result<bool, String> {
        let mut just_paired = false;
        let mut pair_was_fast = false;
        if !self.get_device_bool(dev_path, "Paired") {
            self.status_text = format!("ペアリング中 ({})...", mac);
            let pair_t0 = Instant::now();
            eprintln!(
                "[bt-mtk] Pair({}) start (agent_registered={})",
                mac, self.agent_registered
            );
            let pair_res = dbus_call_cancellable(
                dev_path,
                "org.bluez.Device1.Pair",
                &[],
                PAIR_TIMEOUT_MS,
                self.cancel.as_deref(),
            );
            let pair_err = match pair_res {
                Ok(_) => None,
                Err(e) if e.contains("AlreadyExists") => None,
                Err(e) => {
                    eprintln!(
                        "[bt-mtk] Pair({}) returned after {:.2}s: {}",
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
                self.status_text = "接続を中止しました".to_string();
                return Err("キャンセルされました".to_string());
            }
            let paired = self.wait_device_bool(dev_path, "Paired", Duration::from_secs(4));
            if !paired {
                self.clear_pairing_prompt();
                self.cancel_pairing(dev_path);
                let reason = pair_err.unwrap_or_else(|| "Paired=false".to_string());
                self.status_text = format!("ペアリング失敗 ({})", mac);
                return Err(format!("ペアリング失敗: {}", short_err(&reason)));
            }
            let elapsed = pair_t0.elapsed();
            pair_was_fast = elapsed < Duration::from_secs(2);
            eprintln!(
                "[bt-mtk] Pair({}) OK (elapsed={:.2}s)",
                mac,
                elapsed.as_secs_f32()
            );
            just_paired = true;
        }

        if just_paired {
            // MTK Pair() may return asynchronously before user confirms on phone.
            // Keep any passkey confirmation banner visible while waiting so the user can read it.
            let wait_secs = if pair_was_fast { 8 } else { 4 };
            self.status_text = format!("スマホ側でペア確認待機中 ({}秒)...", wait_secs);
            let resolved =
                self.wait_device_bool(dev_path, "ServicesResolved", Duration::from_secs(wait_secs));
            self.clear_pairing_prompt();
            eprintln!(
                "[bt-mtk] Post-pair ServicesResolved={} (waited up to {}s)",
                resolved, wait_secs
            );
            let _ = log_device_props("post-pair", dev_path);
            if self.is_cancelled() {
                self.status_text = "接続を中止しました".to_string();
                return Err("キャンセルされました".to_string());
            }
        }
        Ok(just_paired)
    }

    /// Calls `Device1.Connect` (never unsupported `ConnectProfile`), handles timeout/cancel
    /// cleanup, and waits for `Connected=true`.
    pub(super) fn establish_dbus_connection(
        &mut self,
        mac: &str,
        dev_path: &str,
        connect_timeout_ms: u32,
    ) -> Result<(), String> {
        eprintln!(
            "[bt-mtk] /dev/uhid exists={}",
            Path::new("/dev/uhid").exists()
        );

        // 2) Connect device (never use unsupported ConnectProfile).
        self.status_text = format!("接続中 ({})...", mac);
        let mut connect_err: Option<String> = None;
        match dbus_call_cancellable(
            dev_path,
            "org.bluez.Device1.Connect",
            &[],
            connect_timeout_ms,
            self.cancel.as_deref(),
        ) {
            Ok(_) => eprintln!("[bt-mtk] Connect({}) OK", mac),
            Err(e) if e.contains("AlreadyConnected") => {
                eprintln!("[bt-mtk] Connect({}) returned AlreadyConnected", mac);
            }
            Err(e) => {
                eprintln!("[bt-mtk] Connect({}) failed: {}", mac, e);
                connect_err = Some(e);
            }
        }
        self.clear_pairing_prompt();
        if self.is_cancelled() {
            self.abort_pending_connect(dev_path);
            self.status_text = "接続を中止しました".to_string();
            return Err("キャンセルされました".to_string());
        }

        let connected = self.wait_device_bool(dev_path, "Connected", Duration::from_secs(6));
        if !connected {
            if connect_err.as_deref().map(is_timeout_err).unwrap_or(false) {
                self.abort_pending_connect(dev_path);
            }
            let _ = self.resolve_post_pair_mac(mac, &HashSet::new());
            let reason = connect_err.unwrap_or_else(|| "Connected=false".to_string());
            eprintln!("[bt-mtk] Connect({}) not established: {}", mac, reason);
            self.status_text = format!("接続できません ({})", mac);
            return Err(format!("接続できません: {}", short_err(&reason)));
        }
        Ok(())
    }
}
