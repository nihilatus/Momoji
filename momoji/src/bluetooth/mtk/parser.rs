use crate::ui::BtDeviceRow;
use std::collections::HashSet;

pub(super) const UUID_CLASSIC_HID: &str = "00001124-0000-1000-8000-00805f9b34fb";
pub(super) const UUID_BLE_HOGP: &str = "00001812-0000-1000-8000-00805f9b34fb";

#[derive(Debug, Default)]
pub(super) struct DeviceConnectInfo {
    pub(super) paired: bool,
    pub(super) has_ble_hogp: bool,
    pub(super) has_classic_hid: bool,
    pub(super) address_type_random: bool,
}

impl DeviceConnectInfo {
    pub(super) fn is_ble_hid(&self) -> bool {
        self.has_ble_hogp || (self.address_type_random && !self.has_classic_hid)
    }
}

pub(super) fn parse_connect_info(getall_out: &str) -> DeviceConnectInfo {
    let mut info = DeviceConnectInfo::default();
    let mut cur_key: Option<String> = None;
    let mut in_uuids = false;

    for raw in getall_out.lines() {
        let line = raw.trim();
        if in_uuids {
            if line.starts_with(']') {
                in_uuids = false;
            } else if let Some(u) = extract_quoted_string(line) {
                if u.eq_ignore_ascii_case(UUID_BLE_HOGP) {
                    info.has_ble_hogp = true;
                } else if u.eq_ignore_ascii_case(UUID_CLASSIC_HID) {
                    info.has_classic_hid = true;
                }
            }
            continue;
        }
        if let Some(key) = cur_key.take() {
            match key.as_str() {
                "UUIDs" => {
                    if line.contains("array [") && !line.contains(']') {
                        in_uuids = true;
                    }
                }
                "Paired" => {
                    info.paired = line.contains("boolean true");
                }
                "AddressType" => {
                    if let Some(val) = extract_quoted_string(line) {
                        info.address_type_random = val.eq_ignore_ascii_case("random");
                    }
                }
                _ => {}
            }
            continue;
        }
        if line.starts_with("string \"") {
            if let Some(k) = extract_quoted_string(line) {
                cur_key = Some(k);
            }
        }
    }
    info
}

/// Trims long dbus-send error output (`Error org.bluez.Error.Failed: ...`) for the status bar.
pub(super) fn short_err(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e).trim();
    let first = first.strip_prefix("Error ").unwrap_or(first);
    let first = first.strip_prefix("org.bluez.Error.").unwrap_or(first);
    first.chars().take(60).collect()
}

pub(super) fn is_timeout_err(err: &str) -> bool {
    let lo = err.to_ascii_lowercase();
    lo.contains("タイムアウト") || lo.contains("noreply") || lo.contains("timed out")
}

/// Identifies permanent bond/key mismatch errors where retrying auto-reconnect is futile
/// until the user removes the stale bond and pairs again.
pub(crate) fn is_auth_failure(err: &str) -> bool {
    let lo = err.to_ascii_lowercase();
    lo.contains("authenticationfailed")
        || lo.contains("authenticationrejected")
        || lo.contains("authentication failed")
        || lo.contains("authentication rejected")
        || lo.contains("pin or key missing")
        || lo.contains("key missing")
}

/// Finds a paired candidate for auto-reconnect: exact MAC match first, or a unique exact-name
/// fallback. Final connection success is still gated on a matching operational keyboard node.
pub(crate) fn find_reconnect_candidate<'a>(
    devices: &'a [BtDeviceRow],
    mac: &str,
    fallback_name: Option<&str>,
) -> Option<&'a BtDeviceRow> {
    if let Some(dev) = devices
        .iter()
        .find(|d| d.mac.eq_ignore_ascii_case(mac) && d.paired)
    {
        return Some(dev);
    }
    if let Some(target_name) = fallback_name.map(str::trim).filter(|s| !s.is_empty()) {
        let mut candidates = devices
            .iter()
            .filter(|d| d.paired && d.name.trim().eq_ignore_ascii_case(target_name));
        if let Some(candidate) = candidates.next() {
            if candidates.next().is_none() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn find_newly_paired_candidate<'a>(
    devices: &'a [BtDeviceRow],
    original_mac: &str,
    pre_pair_paired: &HashSet<String>,
) -> Option<&'a BtDeviceRow> {
    let mut candidates = devices.iter().filter(|device| {
        device.paired
            && !device.mac.eq_ignore_ascii_case(original_mac)
            && !pre_pair_paired.contains(&device.mac.to_ascii_uppercase())
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

pub(super) fn is_mac_like_name(name: &str, mac: &str) -> bool {
    let norm_name = name.trim().replace('-', ":");
    let norm_mac = mac.trim().replace('-', ":");
    norm_name.eq_ignore_ascii_case(&norm_mac)
}

/// Parses `dbus-send --system --print-reply ... GetManagedObjects` output into `BtDeviceRow`s.
pub fn parse_managed_objects(dbus_output: &str) -> Vec<BtDeviceRow> {
    let mut devices = Vec::new();
    let mut cur_mac: Option<String> = None;
    let mut cur_alias: Option<String> = None;
    let mut cur_name: Option<String> = None;
    let mut cur_address: Option<String> = None;
    let mut cur_paired = false;
    let mut cur_connected = false;
    let mut cur_is_hid_candidate = false;
    let mut cur_is_keyboard_hint = false;
    let mut cur_class: Option<u32> = None;
    let mut in_device1 = false;
    let mut in_uuids = false;
    let mut expecting_prop: Option<&str> = None;

    let flush = |devices: &mut Vec<BtDeviceRow>,
                 mac: &mut Option<String>,
                 alias: &mut Option<String>,
                 name: &mut Option<String>,
                 address: &mut Option<String>,
                 paired: &mut bool,
                 connected: &mut bool,
                 is_hid_candidate: &mut bool,
                 is_keyboard_hint: &mut bool,
                 class: &mut Option<u32>| {
        if let Some(m) = mac.take() {
            let display_name = alias
                .take()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| name.take())
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .or_else(|| address.take())
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| m.clone());
            devices.push(BtDeviceRow {
                mac: m,
                name: display_name,
                paired: *paired,
                connected: *connected,
                is_hid_candidate: *is_hid_candidate,
                is_keyboard_hint: *is_keyboard_hint,
            });
            *paired = false;
            *connected = false;
            *is_hid_candidate = false;
            *is_keyboard_hint = false;
            *class = None;
        }
        alias.take();
        name.take();
        address.take();
        *class = None;
    };

    for raw_line in dbus_output.lines() {
        let line = raw_line.trim();
        if line.starts_with("object path \"") {
            flush(
                &mut devices,
                &mut cur_mac,
                &mut cur_alias,
                &mut cur_name,
                &mut cur_address,
                &mut cur_paired,
                &mut cur_connected,
                &mut cur_is_hid_candidate,
                &mut cur_is_keyboard_hint,
                &mut cur_class,
            );
            in_device1 = false;
            in_uuids = false;
            expecting_prop = None;

            // Only accept top-level device objects: `/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX`
            // (skip adapter `/org/bluez/hci0` and GATT child paths `.../service0001`).
            if let Some(rest) = line.strip_prefix("object path \"/org/bluez/hci0/dev_") {
                if let Some(mac_under) = rest.strip_suffix('"') {
                    if !mac_under.is_empty() && !mac_under.contains('/') {
                        cur_mac = Some(mac_under.replace('_', ":"));
                    }
                }
            }
            continue;
        }
        if cur_mac.is_none() {
            continue;
        }

        if in_uuids {
            if line.starts_with(']') {
                in_uuids = false;
            } else if let Some(u) = extract_quoted_string(line) {
                if u.eq_ignore_ascii_case(UUID_BLE_HOGP) || u.eq_ignore_ascii_case(UUID_CLASSIC_HID)
                {
                    cur_is_hid_candidate = true;
                }
            }
            continue;
        }

        // Track interface boundaries so properties on other interfaces (e.g. MediaControl1)
        // never overwrite org.bluez.Device1 fields.
        if line.starts_with("string \"org.") || line.starts_with("string \"com.") {
            if line == "string \"org.bluez.Device1\"" {
                in_device1 = true;
            } else if expecting_prop.is_none() {
                in_device1 = false;
            }
            expecting_prop = None;
            continue;
        }

        if !in_device1 {
            continue;
        }

        if let Some(prop) = expecting_prop.take() {
            match prop {
                "Name" | "Alias" => {
                    if let Some(val) = extract_quoted_string(line) {
                        if !val.is_empty() {
                            if prop == "Alias" {
                                cur_alias = Some(val);
                            } else {
                                cur_name = Some(val);
                            }
                        }
                    }
                }
                "Address" => {
                    if let Some(val) = extract_quoted_string(line) {
                        if !val.is_empty() {
                            cur_mac = Some(val.clone());
                            cur_address = Some(val);
                        }
                    }
                }
                "Paired" => {
                    cur_paired = line.contains("boolean true");
                }
                "Connected" => {
                    cur_connected = line.contains("boolean true");
                }
                "UUIDs" => {
                    if line.contains("array [") {
                        if line.contains(UUID_BLE_HOGP) || line.contains(UUID_CLASSIC_HID) {
                            cur_is_hid_candidate = true;
                        }
                        if !line.contains(']') {
                            in_uuids = true;
                        }
                    }
                }
                "Icon" => {
                    if let Some(val) = extract_quoted_string(line) {
                        if val == "input-keyboard" {
                            cur_is_hid_candidate = true;
                            cur_is_keyboard_hint = true;
                        } else if val == "input-gaming" {
                            cur_is_hid_candidate = true;
                        }
                    }
                }
                "Appearance" => {
                    if let Some(num) = line
                        .split_whitespace()
                        .last()
                        .and_then(|s| s.parse::<u16>().ok())
                    {
                        if (0x03C0..=0x03FF).contains(&num) {
                            cur_is_hid_candidate = true;
                            if num == 0x03C1 {
                                cur_is_keyboard_hint = true;
                            }
                        }
                    }
                }
                "Class" => {
                    if let Some(num) = line
                        .split_whitespace()
                        .last()
                        .and_then(|s| s.parse::<u32>().ok())
                    {
                        cur_class = Some(num);
                        if (num & 0x1F00) == 0x0500 {
                            cur_is_hid_candidate = true;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        match line {
            "string \"Name\"" => expecting_prop = Some("Name"),
            "string \"Alias\"" => expecting_prop = Some("Alias"),
            "string \"Address\"" => expecting_prop = Some("Address"),
            "string \"Paired\"" => expecting_prop = Some("Paired"),
            "string \"Connected\"" => expecting_prop = Some("Connected"),
            "string \"UUIDs\"" => expecting_prop = Some("UUIDs"),
            "string \"Icon\"" => expecting_prop = Some("Icon"),
            "string \"Appearance\"" => expecting_prop = Some("Appearance"),
            "string \"Class\"" => expecting_prop = Some("Class"),
            _ => {}
        }
    }
    flush(
        &mut devices,
        &mut cur_mac,
        &mut cur_alias,
        &mut cur_name,
        &mut cur_address,
        &mut cur_paired,
        &mut cur_connected,
        &mut cur_is_hid_candidate,
        &mut cur_is_keyboard_hint,
        &mut cur_class,
    );

    // Sort: connected first, then paired, then HID (0x1812/0x1124), then named devices, then alphabetical.
    devices.sort_by(|a, b| {
        let a_named = !is_mac_like_name(&a.name, &a.mac);
        let b_named = !is_mac_like_name(&b.name, &b.mac);
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| b.is_hid_candidate.cmp(&a.is_hid_candidate))
            .then_with(|| b_named.cmp(&a_named))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    devices
}

pub(super) fn extract_quoted_string(line: &str) -> Option<String> {
    let first = line.find('"')?;
    let last = line.rfind('"')?;
    if last > first {
        Some(line[first + 1..last].to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_err_strips_dbus_prefixes() {
        assert_eq!(
            short_err("Error org.bluez.Error.AuthenticationFailed: Authentication Failed\nmore"),
            "AuthenticationFailed: Authentication Failed"
        );
    }

    #[test]
    fn mtm_alias_falls_back_to_name_and_paired_peripheral_is_hid() {
        let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_5A_4A_5D_5D_A6_D8"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Alias"
                     variant string ""
                  )
                  dict entry(
                     string "Name"
                     variant string "WriterDeck KB"
                  )
                  dict entry(
                     string "Address"
                     variant string "5A:4A:5D:5D:A6:D8"
                  )
                  dict entry(
                     string "Paired"
                     variant boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant boolean true
                  )
                  dict entry(
                     string "Class"
                     variant uint32 1280
                  )
                  dict entry(
                     string "UUIDs"
                     variant array [
                     ]
                  )
               ]
            )
         ]
      )
"#;
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].name, "WriterDeck KB");
        assert!(devs[0].paired);
        assert!(devs[0].connected);
        assert!(devs[0].is_hid_candidate);
        assert!(!devs[0].is_keyboard_hint);
    }

    #[test]
    fn gaming_icon_is_candidate_not_keyboard_hint() {
        let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "11:22:33:44:55:66"
                  )
                  dict entry(
                     string "Icon"
                     variant string "input-gaming"
                  )
               ]
            )
         ]
      )
"#;
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 1);
        assert!(devs[0].is_hid_candidate);
        assert!(!devs[0].is_keyboard_hint);
    }

    #[test]
    fn keyboard_icon_is_candidate_and_keyboard_hint() {
        let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "11:22:33:44:55:66"
                  )
                  dict entry(
                     string "Icon"
                     variant string "input-keyboard"
                  )
               ]
            )
         ]
      )
"#;
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 1);
        assert!(devs[0].is_hid_candidate);
        assert!(devs[0].is_keyboard_hint);
    }

    #[test]
    fn classifies_hid_appearance_values_without_overstating_keyboard_hints() {
        let cases = [
            (960, true, false),
            (961, true, true),
            (962, true, false),
            (963, true, false),
            (964, true, false),
        ];

        for (appearance, expected_candidate, expected_keyboard_hint) in cases {
            let sample = format!(
                r#"
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "11:22:33:44:55:66"
                  )
                  dict entry(
                     string "Appearance"
                     variant uint16 {appearance}
                  )
               ]
            )
         ]
      )
"#
            );
            let devices = parse_managed_objects(&sample);
            assert_eq!(devices.len(), 1, "Appearance {appearance}");
            assert_eq!(
                devices[0].is_hid_candidate, expected_candidate,
                "Appearance {appearance}"
            );
            assert_eq!(
                devices[0].is_keyboard_hint, expected_keyboard_hint,
                "Appearance {appearance}"
            );
        }
    }

    #[test]
    fn parses_mtk_bluedroid_managed_objects() {
        let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_E4_17_D8_EC_04_1E"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "E4:17:D8:EC:04:1E"
                  )
                  dict entry(
                     string "Name"
                     variant                         string "HHKB-Hybrid_1"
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
         object path "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Alias"
                     variant                         string "Keychron K3"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean false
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
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].name, "HHKB-Hybrid_1");
        assert_eq!(devs[0].mac, "E4:17:D8:EC:04:1E");
        assert!(devs[0].connected);
        assert!(devs[0].paired);
        assert_eq!(devs[1].name, "Keychron K3");
        assert!(!devs[1].connected);
    }

    #[test]
    fn ignores_adapter_and_gatt_children_and_prioritizes_named_devices() {
        let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "11:22:33:44:55:66"
                  )
                  dict entry(
                     string "Alias"
                     variant                         string "11-22-33-44-55-66"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_11_22_33_44_55_66/service0001"
         array [
            dict entry(
               string "org.bluez.GattService1"
               array [
                  dict entry(
                     string "UUID"
                     variant                         string "00001812-0000-1000-8000-00805f9b34fb"
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Name"
                     variant                         string "MyAndroidKeyboard"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0"
         array [
            dict entry(
               string "org.bluez.Adapter1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "00:00:00:00:00:01"
                  )
                  dict entry(
                     string "Name"
                     variant                         string "KoboClaraBW"
                  )
               ]
            )
         ]
      )
"#;
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 2);
        // Named Android keyboard must sort before unnamed MAC-only device and not be overwritten by hci0
        assert_eq!(devs[0].name, "MyAndroidKeyboard");
        assert_eq!(devs[0].mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(devs[1].mac, "11:22:33:44:55:66");
    }

    #[test]
    fn prioritizes_unnamed_ble_hid_devices_and_preserves_duplicate_names() {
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
                     string "Alias"
                     variant                         string "5A-11-22-33-44-55"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean false
                  )
                  dict entry(
                     string "UUIDs"
                     variant                         array [
                        string "00001812-0000-1000-8000-00805f9b34fb"
                     ]
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_BB_CC_DD_EE_FF_01"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Name"
                     variant                         string "RandomSpeaker"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
"#;
        let devs = parse_managed_objects(sample);
        assert_eq!(devs.len(), 2);
        // Unnamed BLE HOGP (0x1812) must be detected as HID and sort before non-HID named speaker
        assert_eq!(devs[0].mac, "5A:11:22:33:44:55");
        assert!(devs[0].is_hid_candidate);
        assert_eq!(devs[1].name, "RandomSpeaker");
        assert!(!devs[1].is_hid_candidate);

        let dup_sample = r#"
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
                     variant                         boolean false
                  )
               ]
            )
         ]
      )
"#;
        let dup = parse_managed_objects(dup_sample);
        assert_eq!(dup.len(), 2);
        assert_eq!(dup[0].mac, "5A:11:22:33:44:55");
        assert_eq!(dup[0].name, "Momoji JIS KB");
        assert_eq!(dup[1].mac, "6B:11:22:33:AA:BB");
        assert_eq!(dup[1].name, "Momoji JIS KB");
    }

    #[test]
    fn auth_failure_classification_and_rpa_fallback_matching() {
        let wrapped = format!(
            "接続できません: {}",
            short_err("Error org.bluez.Error.AuthenticationFailed: Authentication Failed")
        );
        assert!(is_auth_failure(&wrapped));
        assert!(is_auth_failure("org.bluez.Error.AuthenticationRejected"));
        assert!(is_auth_failure("Pin or Key Missing"));
        assert!(!is_auth_failure("接続できません: タイムアウト"));
        assert!(!is_auth_failure("org.bluez.Error.Failed: Host is down"));

        let devs = vec![
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "Momoji JIS KB".into(),
                paired: false,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "77:88:99:AA:BB:CC".into(),
                name: "Paired peripheral".into(),
                paired: true,
                connected: false,
                is_hid_candidate: false,
                is_keyboard_hint: false,
            },
            BtDeviceRow {
                mac: "DE:AD:BE:EF:00:01".into(),
                name: "Momoji JIS KB".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
        ];
        // Unpaired MAC must not match directly; RPA fallback must pick a unique paired name.
        let cand = find_reconnect_candidate(&devs, "11:22:33:44:55:66", Some("Momoji JIS KB"));
        assert_eq!(cand.map(|d| d.mac.as_str()), Some("DE:AD:BE:EF:00:01"));
        // Without fallback name, unpaired MAC yields None
        assert!(find_reconnect_candidate(&devs, "11:22:33:44:55:66", None).is_none());
        // Exact paired MAC always wins directly
        let exact = find_reconnect_candidate(&devs, "77:88:99:AA:BB:CC", Some("Other"));
        assert_eq!(exact.map(|d| d.mac.as_str()), Some("77:88:99:AA:BB:CC"));

        let class_zero_ble = [BtDeviceRow {
            mac: "AA:BB:CC:DD:EE:FF".into(),
            name: "BLE Keyboard".into(),
            paired: true,
            connected: false,
            is_hid_candidate: false,
            is_keyboard_hint: false,
        }];
        assert_eq!(
            find_reconnect_candidate(&class_zero_ble, "11:22:33:44:55:66", Some("BLE Keyboard"))
                .map(|device| device.mac.as_str()),
            Some("AA:BB:CC:DD:EE:FF")
        );

        let duplicate_name = BtDeviceRow {
            mac: "12:34:56:78:9A:BC".into(),
            name: "Momoji JIS KB".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        };
        let mut ambiguous = devs.clone();
        ambiguous.push(duplicate_name);
        assert!(
            find_reconnect_candidate(&ambiguous, "11:22:33:44:55:66", Some("Momoji JIS KB"))
                .is_none()
        );
    }

    #[test]
    fn newly_paired_rpa_resolution_requires_one_candidate() {
        let devices = vec![
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "RPA".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "AA:BB:CC:DD:EE:FF".into(),
                name: "Keyboard".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
        ];
        let before = HashSet::from(["11:22:33:44:55:66".to_string()]);
        assert_eq!(
            find_newly_paired_candidate(&devices, "11:22:33:44:55:66", &before)
                .map(|device| device.mac.as_str()),
            Some("AA:BB:CC:DD:EE:FF")
        );

        let mut ambiguous = devices.clone();
        ambiguous.push(BtDeviceRow {
            mac: "12:34:56:78:9A:BC".into(),
            name: "Other".into(),
            paired: true,
            connected: false,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        });
        assert!(find_newly_paired_candidate(&ambiguous, "11:22:33:44:55:66", &before).is_none());
    }
}
