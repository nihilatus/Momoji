use super::dbus_cli::{dbus_call, ADAPTER_PATH};
use super::diag::{bt_debug_enabled, log_bt_kernel_tail, log_device_props};
use super::parser::{
    find_reconnect_candidate, is_auth_failure, parse_connect_info, parse_managed_objects,
    short_err, DeviceConnectInfo, UUID_BLE_HOGP, UUID_CLASSIC_HID,
};
use super::radio::is_wmt_ready;
use super::{
    device_path, MtkBluedroidBackend, AUTO_RECONNECT_CONNECT_TIMEOUT_MS, COLD_BOOT_DISCOVERY_WAIT,
    COLD_BOOT_POLL_STEP,
};
use crate::bluetooth::evdev_probe::{has_evdev_keyboard, log_input_devices, wait_evdev_keyboard};
use crate::bluetooth::{AutoReconnectOutcome, ConnectOutcome};
use std::thread;
use std::time::{Duration, Instant};

impl MtkBluedroidBackend {
    pub(super) fn connect_device_inner(
        &mut self,
        mac: &str,
        connect_timeout_ms: u32,
        ble_connect_timeout_ms: u32,
    ) -> Result<ConnectOutcome, String> {
        if !self.powered {
            self.set_powered_inner(true)?;
        }
        if self.is_cancelled() {
            return Err("キャンセルされました".to_string());
        }
        // Stop both our own scan and any leftover daemon discovery loop before Pair/Connect.
        self.settle_discovery();
        self.set_adapter_bool("Pairable", true);
        self.ensure_agent();
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);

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
            self.try_direct_ble_connect(mac, &dev_path, &connect_info, ble_connect_timeout_ms)?;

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
            }
            self.establish_dbus_connection(&target_mac, &target_path, connect_timeout_ms)?;
        }

        wait_evdev_keyboard(Duration::from_secs(4), self.cancel.as_deref());

        if let Ok(props) = log_device_props("post-connect", &target_path) {
            let has_hid = props.contains(UUID_CLASSIC_HID) || props.contains(UUID_BLE_HOGP);
            eprintln!("[bt-mtk] post-connect HID UUID present={}", has_hid);
        }
        log_input_devices("post-connect");
        let kbd_ready = self.has_live_hid_keyboard();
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
                mac: target_mac,
                name,
                paired: paired_now,
            })
        } else {
            eprintln!(
                "[bt-mtk] WARNING: {} connected on D-Bus, but no HID keyboard evdev appeared",
                mac
            );
            if self.is_cancelled() {
                self.status_text = "接続を中止しました".to_string();
                return Err("キャンセルされました".to_string());
            }
            let disconnect = super::dbus_cli::dbus_call_timeout(
                &target_path,
                "org.bluez.Device1.Disconnect",
                &[],
                Some(2_000),
            );
            if let Err(e) = disconnect {
                eprintln!(
                    "[bt-mtk] Disconnect({}) after missing HID failed: {}",
                    target_mac, e
                );
            }
            self.status_text = format!(
                "BT接続済・HID未確立: {}（キーボードを再接続してください）",
                display
            );
            Err("HID未確立（キーボードを再接続してください）".to_string())
        }
    }

    fn has_live_hid_keyboard(&mut self) -> bool {
        if !has_evdev_keyboard() || !is_wmt_ready() || !self.query_powered() {
            return false;
        }
        self.powered = true;
        self.query_devices().iter().any(|device| device.connected)
    }

    pub(super) fn auto_reconnect_device_inner(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        if self.has_live_hid_keyboard() {
            eprintln!(
                "[bt-mtk] AutoReconnect({}) skipped: live evdev keyboard is connected",
                mac
            );
            return AutoReconnectOutcome::AlreadyActive;
        }
        if has_evdev_keyboard() {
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
            if self.has_live_hid_keyboard() {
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

        match self.connect_device_inner(
            &target_mac,
            AUTO_RECONNECT_CONNECT_TIMEOUT_MS,
            AUTO_RECONNECT_CONNECT_TIMEOUT_MS,
        ) {
            Ok(outcome) => AutoReconnectOutcome::Connected {
                mac: outcome.mac.clone(),
                outcome,
            },
            Err(_) if self.is_cancelled() => AutoReconnectOutcome::Cancelled,
            Err(e) if is_auth_failure(&e) => {
                self.status_text =
                    format!("ペア情報無効 ({})：解除して再ペアしてください", target_mac);
                AutoReconnectOutcome::BondInvalid {
                    mac: target_mac,
                    reason: short_err(&e),
                }
            }
            Err(e) if e.starts_with("HID未確立") => {
                AutoReconnectOutcome::HidNotEstablished { mac: target_mac }
            }
            Err(e) => AutoReconnectOutcome::NotReady(e),
        }
    }

    pub(super) fn disconnect_device_inner(&mut self, mac: &str) -> Result<(), String> {
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);
        dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[])?;
        self.status_text = format!("切断済 ({})", mac);
        Ok(())
    }

    pub(super) fn remove_device_inner(&mut self, mac: &str) -> Result<(), String> {
        if !self.powered {
            self.set_powered_inner(true)?;
        }
        let dev_path = device_path(mac);
        self.ensure_device_introspected(&dev_path);
        let _ = dbus_call(&dev_path, "org.bluez.Device1.Disconnect", &[]);
        let obj_arg = format!("objpath:{}", dev_path);
        dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.RemoveDevice", &[&obj_arg])?;
        self.known_names.remove(&mac.to_ascii_uppercase());
        eprintln!("[bt-mtk] RemoveDevice({}) OK", mac);
        self.status_text = format!("ペア解除済 ({})", mac);
        Ok(())
    }
}
