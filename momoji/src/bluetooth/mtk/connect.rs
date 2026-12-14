use super::dbus_cli::{dbus_call, ADAPTER_PATH};
use super::diag::{bt_debug_enabled, log_bt_kernel_tail, log_device_props, log_input_devices};
use super::parser::{
    find_reconnect_candidate, is_auth_failure, parse_connect_info, parse_managed_objects,
    short_err, DeviceConnectInfo, UUID_BLE_HOGP, UUID_CLASSIC_HID,
};
use super::radio::is_wmt_ready;
use super::{
    device_path, MtkBluedroidBackend, AUTO_RECONNECT_CONNECT_TIMEOUT_MS, COLD_BOOT_DISCOVERY_WAIT,
    COLD_BOOT_POLL_STEP, PAIR_TIMEOUT_MS,
};
use crate::bluetooth::keyboard_match::has_keyboard_for_device;
use crate::bluetooth::{AutoReconnectOutcome, ConnectOutcome};
use crate::input::{has_uhid_keyboard, uhid_keyboard_nodes};
use crate::ui::BtDeviceRow;
use std::thread;
use std::time::{Duration, Instant};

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
    pub(super) fn connect_device_inner(
        &mut self,
        mac: &str,
        connect_timeout_ms: u32,
        ble_connect_timeout_ms: u32,
    ) -> Result<ConnectOutcome, String> {
        self.clear_pairing_prompt();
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
            self.clear_pairing_prompt();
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
            let pair_outcome = self.ensure_paired(&target_mac, &target_path, &pre_pair_paired)?;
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
        }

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
                self.status_text = "接続を中止しました".to_string();
                return Err("キャンセルされました".to_string());
            }
        }

        if let Ok(props) = log_device_props("post-connect", &target_path) {
            let has_hid = props.contains(UUID_CLASSIC_HID) || props.contains(UUID_BLE_HOGP);
            eprintln!("[bt-mtk] post-connect HID UUID present={}", has_hid);
        }
        log_input_devices("post-connect");
        let kbd_ready = self.wait_for_live_hid_keyboard_for(&target_mac, Duration::from_secs(4));
        if !kbd_ready || bt_debug_enabled() {
            log_bt_kernel_tail();
        }

        let paired_now = self.get_device_bool(&target_path, "Paired");
        let devices = self.query_devices();
        let outcome = build_connect_outcome(&devices, &target_mac, paired_now);
        let display = outcome.name.as_deref().unwrap_or(&target_mac).to_string();

        if kbd_ready {
            self.clear_pairing_prompt();
            self.status_text = format!("接続済（入力可能）: {}", display);
            Ok(outcome)
        } else {
            eprintln!(
                "[bt-mtk] WARNING: {} connected on D-Bus, but no associated HID keyboard evdev appeared",
                mac
            );
            self.clear_pairing_prompt();
            if self.is_cancelled() {
                self.status_text = "接続を中止しました".to_string();
                return Err("キャンセルされました".to_string());
            }
            if !has_uhid_keyboard() {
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
            } else {
                eprintln!(
                    "[bt-mtk] Keeping {} connected because another keyboard input is active and device ownership is unverified",
                    target_mac
                );
            }
            self.status_text = format!(
                "BT接続済・対象HID未確認: {}（接続先を確認してください）",
                display
            );
            Err("HID未確立（対象デバイスのキーボード入力を確認できません）".to_string())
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
        let keyboard_nodes = uhid_keyboard_nodes();
        has_keyboard_for_device(mac, &connected_devices, &keyboard_nodes)
    }

    fn wait_for_live_hid_keyboard_for(&mut self, mac: &str, total: Duration) -> bool {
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

    pub(super) fn auto_reconnect_device_inner(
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
        if has_uhid_keyboard() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::reconnect::ReconnectState;
    use crate::input::SysfsKeyboardNode;
    use std::path::PathBuf;

    #[test]
    fn duplicate_name_devices_keep_raw_name_across_query_connect_outcome_rpa_and_adoption() {
        let mut backend = MtkBluedroidBackend::new();
        let sample = r#"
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
        let devices = backend.resolve_managed_devices(sample);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Momoji JIS KB");
        assert_eq!(devices[1].name, "Momoji JIS KB");

        let outcome = build_connect_outcome(&devices, "5A:11:22:33:44:55", true);
        assert_eq!(outcome.mac, "5A:11:22:33:44:55");
        assert_eq!(outcome.name.as_deref(), Some("Momoji JIS KB"));
        assert!(outcome.paired);

        let connected_devices: Vec<(String, String)> = devices
            .iter()
            .filter(|device| device.connected)
            .map(|device| (device.mac.clone(), device.name.clone()))
            .collect();
        let nodes = [SysfsKeyboardNode {
            name: "Momoji JIS KB".to_string(),
            uniq: None,
            phys: None,
            sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
        }];
        assert!(has_keyboard_for_device(
            "5A:11:22:33:44:55",
            &connected_devices,
            &nodes
        ));

        let rpa_rotated = vec![BtDeviceRow {
            mac: "DE:AD:BE:EF:00:01".to_string(),
            name: "Momoji JIS KB".to_string(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        }];
        assert_eq!(
            find_reconnect_candidate(&rpa_rotated, "5A:11:22:33:44:55", outcome.name.as_deref())
                .map(|dev| dev.mac.as_str()),
            Some("DE:AD:BE:EF:00:01")
        );

        let mut reconnect = ReconnectState {
            want_mac: Some("OLD:MAC:00:00:00:01".to_string()),
            want_name: outcome.name.clone(),
            prefer_live_adoption: true,
            evdev_connected: true,
            ..ReconnectState::default()
        };
        let adopted = reconnect.adopt_connected_device(&devices, &nodes);
        assert_eq!(
            adopted
                .as_ref()
                .map(|dev| (dev.mac.as_str(), dev.name.as_str())),
            Some(("5A:11:22:33:44:55", "Momoji JIS KB"))
        );
        assert_eq!(reconnect.want_mac.as_deref(), Some("5A:11:22:33:44:55"));
        assert_eq!(reconnect.want_name.as_deref(), Some("Momoji JIS KB"));
    }
}
