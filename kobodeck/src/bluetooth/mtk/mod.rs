mod dbus_cli;
mod diag;
mod parser;
mod radio;

pub use parser::parse_managed_objects;

use crate::bluetooth::agent::PairingAgent;
use crate::bluetooth::evdev_probe::{has_evdev_keyboard, log_input_devices, wait_evdev_keyboard};
use crate::bluetooth::{
    AutoReconnectOutcome, BluetoothBackend, BtStatusSnapshot, ConnectOutcome, PairingSink,
    WakeHealthReport,
};
use crate::ui::BtDeviceRow;
use dbus_cli::{
    dbus_call, dbus_call_cancellable, dbus_call_timeout, is_mtk_bus_running, ADAPTER_PATH,
    MTK_DBUS_DEST,
};
use diag::{
    bt_debug_enabled, log_bt_kernel_tail, log_device_introspection_once, log_device_props,
    log_introspection,
};
use parser::{
    disambiguate_duplicate_names, find_reconnect_candidate, is_auth_failure, is_mac_like_name,
    is_timeout_err, parse_connect_info, short_err, DeviceConnectInfo, UUID_BLE_HOGP,
    UUID_CLASSIC_HID,
};
use radio::{ensure_wmt_loaded, is_wmt_ready, stop_mtk_processes, MTK_PROCESSES, MTK_STATE_DIR};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Bounded timeouts so a stalled Pair/Connect never freezes the BT worker for a full minute.
const BLE_CONNECT_TIMEOUT_MS: u32 = 25_000;
const PAIR_TIMEOUT_MS: u32 = 25_000;
const CONNECT_TIMEOUT_MS: u32 = 18_000;
const CANCEL_PAIR_TIMEOUT_MS: u32 = 3_000;
const ABORT_DISCONNECT_TIMEOUT_MS: u32 = 3_000;
/// How long to wait for Adapter1.Powered to flip true after BluedroidManager1.On.
const MTK_POWER_SETTLE: Duration = Duration::from_secs(6);
/// Cold-boot wait for Bluedroid to finish loading persisted bonds into GetManagedObjects.
const COLD_BOOT_DISCOVERY_WAIT: Duration = Duration::from_secs(6);
const COLD_BOOT_POLL_STEP: Duration = Duration::from_secs(1);

/// MediaTek Kobo Bluetooth backend (`com.kobo.mtk.bluedroid` D-Bus wrapper)
/// targeting Kobo Clara BW / Clara Colour / Libra Colour / Elipsa 2E.
pub struct MtkBluedroidBackend {
    powered: bool,
    scanning: bool,
    status_text: String,
    devices: Vec<BtDeviceRow>,
    /// Remembers the last non-empty name seen for each MAC (uppercased) so when MTK Bluedroid
    /// clears `Name` to `""` right after `Pair()`, the UI keeps showing the device name instead
    /// of a raw MAC address.
    known_names: HashMap<String, String>,
    was_activated: bool,
    sink: Option<PairingSink>,
    cancel: Option<Arc<AtomicBool>>,
    agent: Option<PairingAgent>,
    agent_registered: bool,
    agent_error: Option<String>,
    introspected: bool,
    device_introspected: bool,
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

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .map(|c| c.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    fn ask_mtk_power_on(&self) -> Result<(), String> {
        let _ = dbus_call("/", "com.kobo.bluetooth.BluedroidManager1.On", &[]);
        dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &[
                "string:org.bluez.Adapter1",
                "string:Powered",
                "variant:boolean:true",
            ],
        )?;
        Ok(())
    }

    fn powered_within(&self, limit: Duration) -> bool {
        let started = Instant::now();
        loop {
            if self.query_powered() {
                return true;
            }
            if self.is_cancelled() || started.elapsed() >= limit {
                return false;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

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

    fn get_device_bool(&self, dev_path: &str, prop: &str) -> bool {
        let prop_arg = format!("string:{}", prop);
        dbus_call(
            dev_path,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Device1", &prop_arg],
        )
        .map(|o| o.contains("boolean true"))
        .unwrap_or(false)
    }

    fn wait_device_bool(&self, dev_path: &str, prop: &str, total: Duration) -> bool {
        let step = Duration::from_millis(300);
        let mut waited = Duration::ZERO;
        loop {
            if self.get_device_bool(dev_path, prop) {
                return true;
            }
            if self.is_cancelled() {
                return false;
            }
            if waited >= total {
                return false;
            }
            thread::sleep(step);
            waited += step;
        }
    }

    /// Exports + registers our `org.bluez.Agent1` as default agent on the MTK stack.
    /// Nickel's own agent is frozen (SIGSTOP) while KoboDeck runs, so without this every
    /// SSP confirmation is rejected and the peer reports "key mismatch".
    fn ensure_agent(&mut self) {
        if self.agent_registered {
            return;
        }
        if self.agent.is_none() {
            let Some(sink) = self.sink.clone() else {
                return;
            };
            match PairingAgent::start(sink) {
                Ok(a) => self.agent = Some(a),
                Err(e) => {
                    eprintln!("[bt-mtk] Pairing agent start failed: {}", e);
                    self.agent_error = Some(e);
                    return;
                }
            }
        }
        if let Some(agent) = self.agent.as_ref() {
            match agent.register(MTK_DBUS_DEST) {
                Ok(_) => {
                    self.agent_registered = true;
                    self.agent_error = None;
                }
                Err(e) => {
                    eprintln!("[bt-mtk] Pairing agent registration failed: {}", e);
                    self.agent_error = Some(e);
                }
            }
        }
    }

    /// One-shot diagnostic dump of the interfaces the MTK daemon exposes (goes to kobodeck.log).
    /// Heavy dumps are gated behind `KOBODECK_BT_DEBUG=1` to keep normal logs concise.
    fn log_introspection_once(&mut self) {
        if self.introspected {
            return;
        }
        self.introspected = true;
        if !bt_debug_enabled() {
            return;
        }
        log_introspection();
    }

    fn query_powered(&self) -> bool {
        if !is_wmt_ready() || !is_mtk_bus_running() {
            return false;
        }
        dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Powered"],
        )
        .map(|out| out.contains("boolean true"))
        .unwrap_or(false)
    }

    fn query_discovering_default(&self, default: bool) -> bool {
        dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Discovering"],
        )
        .map(|out| out.contains("boolean true"))
        .unwrap_or(default)
    }

    /// Stops any active discovery loop — including one left behind by another process —
    /// without waking `mtkbtd` if the bus is not running.
    fn settle_discovery(&mut self) {
        let should_stop = self.scanning
            || (is_mtk_bus_running() && self.query_discovering_default(false));
        if should_stop {
            let _ = dbus_call_timeout(
                ADAPTER_PATH,
                "org.bluez.Adapter1.StopDiscovery",
                &[],
                Some(CANCEL_PAIR_TIMEOUT_MS),
            );
            self.set_adapter_bool("Discoverable", false);
        }
        self.scanning = false;
    }

    fn set_adapter_bool(&self, prop: &str, val: bool) {
        let prop_arg = format!("string:{}", prop);
        let val_arg = format!("variant:boolean:{}", if val { "true" } else { "false" });
        let _ = dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &["string:org.bluez.Adapter1", &prop_arg, &val_arg],
        );
    }

    fn query_devices(&mut self) -> Vec<BtDeviceRow> {
        if !self.powered {
            return Vec::new();
        }
        match dbus_call("/", "org.freedesktop.DBus.ObjectManager.GetManagedObjects", &[]) {
            Ok(out) => {
                let mut devs: Vec<BtDeviceRow> = parse_managed_objects(&out)
                    .into_iter()
                    .map(|mut d| {
                        let key = d.mac.to_ascii_uppercase();
                        if !is_mac_like_name(&d.name, &d.mac) && !d.name.trim().is_empty() {
                            self.known_names.insert(key, d.name.clone());
                        } else if let Some(cached) = self.known_names.get(&key) {
                            d.name = cached.clone();
                        }
                        d
                    })
                    .filter(|d| {
                        d.paired || d.connected || d.is_hid || !is_mac_like_name(&d.name, &d.mac)
                    })
                    .collect();
                disambiguate_duplicate_names(&mut devs);
                devs
            }
            Err(_) => Vec::new(),
        }
    }

    fn snapshot_paired_macs(&self) -> HashSet<String> {
        dbus_call("/", "org.freedesktop.DBus.ObjectManager.GetManagedObjects", &[])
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
    fn resolve_post_pair_mac(
        &self,
        original_mac: &str,
        pre_pair_paired: &HashSet<String>,
    ) -> Option<String> {
        let managed = dbus_call("/", "org.freedesktop.DBus.ObjectManager.GetManagedObjects", &[])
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

    fn clear_pairing_prompt(&self) {
        if let Some(s) = self.sink.as_ref() {
            s.clear();
        }
    }

    /// Fast path for BLE HOGP (0x1812) devices that are not yet bonded:
    /// only used when `UUIDs` explicitly advertises HOGP `0x1812` or `AddressType="random"`.
    /// On MTK Bluedroid, calling `Connect()` before `Pair()` on an unadvertised Android RPA
    /// causes a half-bonded state (`Paired=true` on Kobo, unpaired on phone) and `connection timeout`.
    fn try_direct_ble_connect(
        &mut self,
        mac: &str,
        dev_path: &str,
        info: &DeviceConnectInfo,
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
            BLE_CONNECT_TIMEOUT_MS,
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
                eprintln!("[bt-mtk] Direct BLE Connect({}) returned AlreadyConnected", mac);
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
    fn ensure_paired(&mut self, mac: &str, dev_path: &str) -> Result<bool, String> {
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
            let resolved = self.wait_device_bool(
                dev_path,
                "ServicesResolved",
                Duration::from_secs(wait_secs),
            );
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
    fn establish_dbus_connection(&mut self, mac: &str, dev_path: &str) -> Result<(), String> {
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
            CONNECT_TIMEOUT_MS,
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

impl BluetoothBackend for MtkBluedroidBackend {
    fn attach_pairing_sink(&mut self, sink: PairingSink) {
        self.sink = Some(sink);
    }

    fn attach_cancel_flag(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel = Some(cancel);
    }

    fn refresh_status(&mut self) -> BtStatusSnapshot {
        self.powered = self.query_powered();
        if !self.powered {
            self.scanning = false;
            self.devices.clear();
            self.agent_registered = false;
        } else {
            self.was_activated = true;
            self.log_introspection_once();
            if self.scanning && !self.query_discovering_default(true) {
                // Bluedroid inquiry ends by itself after ~10-12s; keep it alive while scanning.
                let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StartDiscovery", &[]);
            }
            self.devices = self.query_devices();
        }
        BtStatusSnapshot {
            powered: self.powered,
            scanning: self.scanning,
            status_text: self.status_text.clone(),
            passkey_hint: None,
            connecting_mac: None,
            devices: self.devices.clone(),
            was_activated: self.was_activated,
        }
    }

    fn set_powered(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !Path::new(MTK_STATE_DIR).is_dir() {
                return Err(
                    "Bluedroid 未初期化（先に Kobo 本体の設定で Bluetooth を一度オンにしてください）"
                        .to_string(),
                );
            }
            let already_powered = self.query_powered();
            if !already_powered {
                ensure_wmt_loaded(&mut self.status_text)?;
                self.ask_mtk_power_on()?;
                if !self.powered_within(MTK_POWER_SETTLE) {
                    if self.is_cancelled() {
                        return Err("キャンセルされました".to_string());
                    }
                    // Measured on Clara BW (Cobalt): if mtkbtd died while btservice stayed
                    // running, BluedroidManager1.On + Powered=true both answer OK while the
                    // radio remains off. Stopping both and retrying lets D-Bus activation
                    // bring up a clean daemon.
                    eprintln!(
                        "[bt-mtk] Adapter did not become Powered=true within {}s (stale btservice?); restarting mtkbtd/btservice",
                        MTK_POWER_SETTLE.as_secs()
                    );
                    stop_mtk_processes(Path::new("/proc"), &MTK_PROCESSES);
                    self.agent_registered = false;
                    self.ask_mtk_power_on()?;
                    if !self.powered_within(MTK_POWER_SETTLE) {
                        return Err("Bluetooth を起動できません（Powered=false）".to_string());
                    }
                }
                // Ensure Wi-Fi function stays off for maximum battery life
                let _ = fs::write("/dev/wmtWifi", "0\n");
            }
            self.was_activated = true;
            self.set_adapter_bool("Pairable", true);
            self.powered = true;
            self.log_introspection_once();
            self.ensure_agent();
            self.status_text = if self.agent_registered {
                "Bluetooth ON（Wi-Fi 省電力オフ）".to_string()
            } else {
                format!(
                    "Bluetooth ON（ペアリング用エージェント未登録: {}）",
                    self.agent_error.as_deref().unwrap_or("不明")
                )
            };
        } else {
            self.scanning = false;
            if is_mtk_bus_running() {
                self.set_adapter_bool("Discoverable", false);
                let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StopDiscovery", &[]);
                if self.agent_registered {
                    if let Some(agent) = self.agent.as_ref() {
                        agent.unregister(MTK_DBUS_DEST);
                    }
                }
                let _ = dbus_call(
                    ADAPTER_PATH,
                    "org.freedesktop.DBus.Properties.Set",
                    &[
                        "string:org.bluez.Adapter1",
                        "string:Powered",
                        "variant:boolean:false",
                    ],
                );
                let _ = dbus_call("/", "com.kobo.bluetooth.BluedroidManager1.Off", &[]);
            }
            self.agent_registered = false;
            self.powered = false;
            self.status_text = "Bluetooth OFF".to_string();
        }
        Ok(())
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !self.powered {
                self.set_powered(true)?;
            }
            self.ensure_agent();
            self.set_adapter_bool("Pairable", true);
            self.set_adapter_bool("Discoverable", true);
            dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StartDiscovery", &[])?;
            self.scanning = true;
            self.status_text = "周辺キーボードを検索中（検出可能）...".to_string();
        } else {
            let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StopDiscovery", &[]);
            self.set_adapter_bool("Discoverable", false);
            self.scanning = false;
            self.status_text = "スキャン停止".to_string();
        }
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
        if !self.powered {
            self.set_powered(true)?;
        }
        if self.is_cancelled() {
            return Err("キャンセルされました".to_string());
        }
        // Stop both our own scan and any leftover daemon discovery loop before Pair/Connect.
        self.settle_discovery();
        self.set_adapter_bool("Pairable", true);
        self.ensure_agent();
        let dev_path = format!("{}/dev_{}", ADAPTER_PATH, mac.replace(':', "_"));
        if !self.device_introspected {
            self.device_introspected = true;
            log_device_introspection_once(&dev_path);
        }

        let connect_info = match log_device_props("pre-connect", &dev_path) {
            Ok(props) => parse_connect_info(&props),
            Err(e) => {
                if e.contains("UnknownObject") {
                    self.status_text = format!("未検出 ({})：スキャンしてください", mac);
                    return Err("デバイス未検出（先に「周辺をスキャン」を実行）".to_string());
                }
                DeviceConnectInfo::default()
            }
        };

        // Kobo MTK Bluedroid requires Trusted=true BEFORE calling Pair() or Connect().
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

        if self.is_cancelled() {
            return Err("キャンセルされました".to_string());
        }

        let already_connected_via_ble =
            self.try_direct_ble_connect(mac, &dev_path, &connect_info)?;

        if self.is_cancelled() {
            self.clear_pairing_prompt();
            self.status_text = "接続を中止しました".to_string();
            return Err("キャンセルされました".to_string());
        }

        let mut target_mac = mac.to_string();
        let mut target_path = dev_path;

        if !already_connected_via_ble {
            let pre_pair_paired = self.snapshot_paired_macs();
            let just_paired = self.ensure_paired(&target_mac, &target_path)?;
            if just_paired {
                if let Some(resolved_mac) =
                    self.resolve_post_pair_mac(&target_mac, &pre_pair_paired)
                {
                    if !self.get_device_bool(&target_path, "Connected") {
                        eprintln!(
                            "[bt-mtk] Post-pair BLE RPA resolved: {} -> {}",
                            target_mac, resolved_mac
                        );
                        if let Some(name) =
                            self.known_names.get(&target_mac.to_ascii_uppercase()).cloned()
                        {
                            self.known_names
                                .entry(resolved_mac.to_ascii_uppercase())
                                .or_insert(name);
                        }
                        target_mac = resolved_mac;
                        target_path =
                            format!("{}/dev_{}", ADAPTER_PATH, target_mac.replace(':', "_"));
                    }
                }
            }
            self.establish_dbus_connection(&target_mac, &target_path)?;
        }

        let got_kbd = wait_evdev_keyboard(Duration::from_secs(4), self.cancel.as_deref());

        if let Ok(props) = log_device_props("post-connect", &target_path) {
            let has_hid = props.contains(UUID_CLASSIC_HID) || props.contains(UUID_BLE_HOGP);
            eprintln!("[bt-mtk] post-connect HID UUID present={}", has_hid);
        }
        log_input_devices("post-connect");
        let kbd_ready = got_kbd || has_evdev_keyboard();
        if !kbd_ready || bt_debug_enabled() {
            log_bt_kernel_tail();
        }

        let paired_now = self.get_device_bool(&target_path, "Paired");
        let devices = self.query_devices();
        let name = devices
            .iter()
            .find(|d| d.mac.eq_ignore_ascii_case(&target_mac))
            .map(|d| d.name.clone());
        let display = name.as_deref().unwrap_or(&target_mac);

        if kbd_ready {
            self.status_text = format!("接続済（入力可能）: {}", display);
            Ok(ConnectOutcome {
                name,
                paired: paired_now,
            })
        } else {
            eprintln!(
                "[bt-mtk] WARNING: {} connected on D-Bus, but no HID keyboard evdev appeared",
                mac
            );
            self.status_text = format!("BT接続済・HID未確立: {}（スマホ側から接続）", display);
            Err("HID未確立（ペアは維持したまま、スマホのキーボードアプリ側から接続してください）"
                .to_string())
        }
    }

    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        if has_evdev_keyboard() {
            eprintln!(
                "[bt-mtk] AutoReconnect({}) skipped: evdev keyboard already active",
                mac
            );
            return AutoReconnectOutcome::AlreadyActive;
        }
        if self.is_cancelled() {
            return AutoReconnectOutcome::Cancelled;
        }
        if let Err(e) = self.set_powered(true) {
            return AutoReconnectOutcome::NotReady(e);
        }

        // Wait up to 6s on cold boot for Bluedroid to finish populating GetManagedObjects
        // with persisted bonds before concluding the device is missing.
        let poll_start = Instant::now();
        let mut resolved_mac: Option<String> = None;
        loop {
            if has_evdev_keyboard() {
                eprintln!(
                    "[bt-mtk] AutoReconnect({}) stopped: evdev keyboard became active during wait",
                    mac
                );
                return AutoReconnectOutcome::AlreadyActive;
            }
            if self.is_cancelled() {
                return AutoReconnectOutcome::Cancelled;
            }
            let managed = dbus_call("/", "org.freedesktop.DBus.ObjectManager.GetManagedObjects", &[])
                .map(|out| parse_managed_objects(&out))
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
            return AutoReconnectOutcome::NotReady("ペア済みデバイス未検出".to_string());
        };

        match self.connect_device(&target_mac) {
            Ok(outcome) => AutoReconnectOutcome::Connected {
                mac: target_mac,
                outcome,
            },
            Err(_) if self.is_cancelled() => AutoReconnectOutcome::Cancelled,
            Err(e) if is_auth_failure(&e) => {
                self.status_text = format!("ペア情報無効 ({})：解除して再ペアしてください", target_mac);
                AutoReconnectOutcome::BondInvalid {
                    mac: target_mac,
                    reason: short_err(&e),
                }
            }
            Err(e) => AutoReconnectOutcome::NotReady(e),
        }
    }

    fn prepare_suspend(&mut self) {
        self.settle_discovery();
    }

    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        // Force re-registration after suspend: mtkbtd/btservice may have reset or dropped
        // our agent registration while the SoC was suspended.
        self.agent_registered = false;
        let powered = is_wmt_ready() && self.query_powered();
        self.powered = powered;
        if !powered {
            self.scanning = false;
            self.devices.clear();
            eprintln!("[bt-wake] powered=false any_connected=false agent_re_registered=false");
            return WakeHealthReport {
                powered: false,
                any_connected: false,
                agent_re_registered: false,
            };
        }
        self.was_activated = true;
        self.ensure_agent();
        self.devices = self.query_devices();
        let any_connected = self.devices.iter().any(|d| d.connected);
        eprintln!(
            "[bt-wake] powered=true any_connected={} agent_re_registered={}",
            any_connected, self.agent_registered
        );
        WakeHealthReport {
            powered: true,
            any_connected,
            agent_re_registered: self.agent_registered,
        }
    }

    fn disconnect_device(&mut self, mac: &str) -> Result<(), String> {
        let dev_path = format!("{}/dev_{}", ADAPTER_PATH, mac.replace(':', "_"));
        if !self.device_introspected {
            self.device_introspected = true;
            log_device_introspection_once(&dev_path);
        }
        dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[])?;
        self.status_text = format!("切断済 ({})", mac);
        Ok(())
    }

    fn remove_device(&mut self, mac: &str) -> Result<(), String> {
        if !self.powered {
            self.set_powered(true)?;
        }
        let dev_path = format!("{}/dev_{}", ADAPTER_PATH, mac.replace(':', "_"));
        if !self.device_introspected {
            self.device_introspected = true;
            log_device_introspection_once(&dev_path);
        }
        let _ = dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[]);
        let obj_arg = format!("objpath:{}", dev_path);
        dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.RemoveDevice", &[&obj_arg])?;
        self.known_names.remove(&mac.to_ascii_uppercase());
        eprintln!("[bt-mtk] RemoveDevice({}) OK", mac);
        self.status_text = format!("ペア解除済 ({})", mac);
        Ok(())
    }

    fn was_activated(&self) -> bool {
        self.was_activated
    }
}
