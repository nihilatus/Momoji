use super::dbus_cli::{dbus_call, is_mtk_bus_running_bounded, ADAPTER_PATH, MTK_DBUS_DEST};
use super::diag::{bt_debug_enabled, log_introspection};
use super::parser::{is_mac_like_name, parse_managed_objects};
use super::radio::{
    ensure_wmt_loaded, is_wmt_ready, stop_mtk_processes, MTK_PROCESSES, MTK_STATE_DIR,
};
use super::{remaining_budget_ms, MtkBluedroidBackend, MTK_POWER_SETTLE};
use crate::bluetooth::agent::PairingAgent;
use crate::bluetooth::{BtStatusSnapshot, WakeHealthReport};
use crate::ui::BtDeviceRow;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

struct WifiOffGuard;

impl Drop for WifiOffGuard {
    fn drop(&mut self) {
        let _ = fs::write("/dev/wmtWifi", "0\n");
    }
}

impl MtkBluedroidBackend {
    fn ask_mtk_power_on(&self) -> Result<(), String> {
        let _ = self.dbus_call_bounded(
            "/",
            "com.kobo.bluetooth.BluedroidManager1.On",
            &[],
            3_000,
            None,
        );
        self.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &[
                "string:org.bluez.Adapter1",
                "string:Powered",
                "variant:boolean:true",
            ],
            3_000,
            None,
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

    /// Exports + registers our `org.bluez.Agent1` as default agent on the MTK stack.
    /// Momoji owns the foreground while Nickel is stopped, so register our own agent for SSP.
    pub(super) fn ensure_agent(&mut self) {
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

    /// One-shot diagnostic dump of the interfaces the MTK daemon exposes (goes to momoji.log).
    /// Heavy dumps are gated behind `MOMOJI_BT_DEBUG=1` to keep normal logs concise.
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

    pub(super) fn is_mtk_bus_running_until(&self, deadline: Option<Instant>) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let Some(timeout_ms) = remaining_budget_ms(deadline, 1_500) else {
            return false;
        };
        is_mtk_bus_running_bounded(timeout_ms, self.cancel.as_deref())
    }

    pub(super) fn query_powered(&self) -> bool {
        self.query_powered_until(None)
    }

    pub(super) fn query_powered_until(&self, deadline: Option<Instant>) -> bool {
        if !is_wmt_ready() || !self.is_mtk_bus_running_until(deadline) {
            return false;
        }
        self.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Powered"],
            1_500,
            deadline,
        )
        .map(|out| out.contains("boolean true"))
        .unwrap_or(false)
    }

    fn query_discovering_default(&self, default: bool, deadline: Option<Instant>) -> bool {
        self.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Discovering"],
            1_500,
            deadline,
        )
        .map(|out| out.contains("boolean true"))
        .unwrap_or(default)
    }

    /// Stops any active discovery loop — including one left behind by another process —
    /// without waking `mtkbtd` if the bus is not running.
    pub(super) fn settle_discovery(&mut self) {
        self.settle_discovery_until(None);
    }

    pub(super) fn settle_discovery_until(&mut self, deadline: Option<Instant>) {
        if self.is_cancelled() {
            self.scanning = false;
            return;
        }
        let should_stop = self.scanning
            || (self.is_mtk_bus_running_until(deadline)
                && self.query_discovering_default(false, deadline));
        if should_stop && !self.is_cancelled() {
            let _ = self.dbus_call_bounded(
                ADAPTER_PATH,
                "org.bluez.Adapter1.StopDiscovery",
                &[],
                1_500,
                deadline,
            );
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
                    deadline,
                );
            }
        }
        self.scanning = false;
    }

    pub(super) fn set_adapter_bool(&self, prop: &str, val: bool) {
        let prop_arg = format!("string:{}", prop);
        let val_arg = format!("variant:boolean:{}", if val { "true" } else { "false" });
        let _ = dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &["string:org.bluez.Adapter1", &prop_arg, &val_arg],
        );
    }

    pub(super) fn resolve_managed_devices(&mut self, dbus_output: &str) -> Vec<BtDeviceRow> {
        parse_managed_objects(dbus_output)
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
                d.paired || d.connected || d.is_hid_candidate || !is_mac_like_name(&d.name, &d.mac)
            })
            .collect()
    }

    pub(super) fn query_devices(&mut self) -> Vec<BtDeviceRow> {
        self.query_devices_until(None)
    }

    pub(super) fn query_devices_until(&mut self, deadline: Option<Instant>) -> Vec<BtDeviceRow> {
        if !self.powered || self.is_cancelled() {
            return Vec::new();
        }
        match self.dbus_call_bounded(
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
            &[],
            2_500,
            deadline,
        ) {
            Ok(out) => self.resolve_managed_devices(&out),
            Err(_) => Vec::new(),
        }
    }

    pub(super) fn refresh_status_inner(&mut self) -> BtStatusSnapshot {
        self.powered = self.query_powered();
        if !self.powered {
            self.scanning = false;
            self.devices.clear();
            self.agent_registered = false;
        } else {
            self.was_activated = true;
            self.log_introspection_once();
            if self.scanning && !self.query_discovering_default(true, None) {
                // Bluedroid inquiry ends by itself after ~10-12s; keep it alive while scanning.
                let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StartDiscovery", &[]);
            }
            self.devices = self.query_devices();
        }
        BtStatusSnapshot {
            powered: self.powered,
            scanning: self.scanning,
            status_text: self.status_text.clone(),
            pairing_prompt: None,
            connecting_mac: None,
            devices: self.devices.clone(),
            was_activated: self.was_activated,
        }
    }

    pub(super) fn set_powered_off_until(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        self.scanning = false;
        if self.is_mtk_bus_running_until(deadline) {
            let _ = self.dbus_call_bounded(
                ADAPTER_PATH,
                "org.freedesktop.DBus.Properties.Set",
                &[
                    "string:org.bluez.Adapter1",
                    "string:Discoverable",
                    "variant:boolean:false",
                ],
                1_000,
                deadline,
            );
            if !self.is_cancelled() {
                let _ = self.dbus_call_bounded(
                    ADAPTER_PATH,
                    "org.bluez.Adapter1.StopDiscovery",
                    &[],
                    1_000,
                    deadline,
                );
            }
            if self.agent_registered && !self.is_cancelled() {
                if let Some(agent) = self.agent.as_ref() {
                    agent.unregister(MTK_DBUS_DEST);
                }
            }
            if !self.is_cancelled() {
                let _ = self.dbus_call_bounded(
                    ADAPTER_PATH,
                    "org.freedesktop.DBus.Properties.Set",
                    &[
                        "string:org.bluez.Adapter1",
                        "string:Powered",
                        "variant:boolean:false",
                    ],
                    1_500,
                    deadline,
                );
            }
            if !self.is_cancelled() {
                let _ = self.dbus_call_bounded(
                    "/",
                    "com.kobo.bluetooth.BluedroidManager1.Off",
                    &[],
                    1_500,
                    deadline,
                );
            }
        }
        self.agent_registered = false;
        self.powered = false;
        self.status_text = "Bluetooth OFF".to_string();
        Ok(())
    }

    pub(super) fn set_powered_inner(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !Path::new(MTK_STATE_DIR).is_dir() {
                return Err(
                    "Bluedroid 未初期化（先に Kobo 本体の設定で Bluetooth を一度オンにしてください）"
                        .to_string(),
                );
            }
            let already_powered = self.query_powered();
            if self.is_cancelled() {
                return Err("キャンセルされました".to_string());
            }
            if !already_powered {
                ensure_wmt_loaded(&mut self.status_text)?;
                let _wifi_off_guard = WifiOffGuard;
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
                    if self.is_cancelled() {
                        return Err("キャンセルされました".to_string());
                    }
                    self.ask_mtk_power_on()?;
                    if !self.powered_within(MTK_POWER_SETTLE) {
                        if self.is_cancelled() {
                            return Err("キャンセルされました".to_string());
                        }
                        return Err("Bluetooth を起動できません（Powered=false）".to_string());
                    }
                }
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
            return self.set_powered_off_until(None);
        }
        Ok(())
    }

    pub(super) fn set_scanning_inner(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !self.powered {
                self.set_powered_inner(true)?;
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

    pub(super) fn on_wake_health_check_inner(&mut self) -> WakeHealthReport {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_managed_devices_preserves_duplicate_raw_names_and_restores_known_names() {
        let mut backend = MtkBluedroidBackend::new();
        let initial_sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_5A_11_22_33_44_55"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "5A:11:22:33:44:55"
                  )
                  dict entry(
                     string "Name"
                     variant                         string "Momoji JIS KB"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean true
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_6B_11_22_33_AA_BB"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "6B:11:22:33:AA:BB"
                  )
                  dict entry(
                     string "Name"
                     variant                         string "Momoji JIS KB"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
"#;
        let first = backend.resolve_managed_devices(initial_sample);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].mac, "5A:11:22:33:44:55");
        assert_eq!(first[0].name, "Momoji JIS KB");
        assert_eq!(first[1].mac, "6B:11:22:33:AA:BB");
        assert_eq!(first[1].name, "Momoji JIS KB");

        let cleared_name_sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_5A_11_22_33_44_55"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "5A:11:22:33:44:55"
                  )
                  dict entry(
                     string "Name"
                     variant                         string ""
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean true
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_6B_11_22_33_AA_BB"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "6B:11:22:33:AA:BB"
                  )
                  dict entry(
                     string "Name"
                     variant                         string "Momoji JIS KB"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
"#;
        let restored = backend.resolve_managed_devices(cleared_name_sample);
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].mac, "5A:11:22:33:44:55");
        assert_eq!(restored[0].name, "Momoji JIS KB");
        assert_eq!(restored[1].mac, "6B:11:22:33:AA:BB");
        assert_eq!(restored[1].name, "Momoji JIS KB");
    }
}
