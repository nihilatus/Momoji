use crate::bluetooth::BtDeviceRow;
use std::collections::HashSet;

pub(super) const UUID_CLASSIC_HID: &str = "00001124-0000-1000-8000-00805f9b34fb";
pub(super) const UUID_BLE_HOGP: &str = "00001812-0000-1000-8000-00805f9b34fb";

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct DeviceConnectInfo {
    pub(super) paired: bool,
    pub(super) trusted: bool,
    pub(super) has_ble_hogp: bool,
    pub(super) has_classic_hid: bool,
    pub(super) address_type_random: bool,
    pub(super) appearance: u16,
    pub(super) has_keyboard_icon: bool,
    pub(super) has_classic_keyboard_class: bool,
}

impl DeviceConnectInfo {
    pub(super) fn is_ble_hid(&self) -> bool {
        self.has_ble_hogp || (self.address_type_random && !self.has_classic_hid)
    }

    /// Classic BR/EDR HID keyboard candidate safe for direct `Device1.Connect()` before `Pair()`.
    /// Strictly excludes BLE devices (`is_ble_hid()`, non-zero BLE `Appearance`) and generic
    /// `Class == 0` / `0x0500` (without minor keyboard bit `0x0040`) so unadvertised Android
    /// BLE RPAs never enter the direct-connect path.
    pub(super) fn is_classic_hid_direct_connect(&self) -> bool {
        !self.is_ble_hid()
            && self.appearance == 0
            && (self.has_classic_hid || self.has_classic_keyboard_class)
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
                    if line.contains("array [") {
                        let lower = line.to_ascii_lowercase();
                        if lower.contains(UUID_BLE_HOGP) {
                            info.has_ble_hogp = true;
                        }
                        if lower.contains(UUID_CLASSIC_HID) {
                            info.has_classic_hid = true;
                        }
                        if !line.contains(']') {
                            in_uuids = true;
                        }
                    }
                }
                "Paired" => {
                    info.paired = line.contains("boolean true");
                }
                "Trusted" => {
                    info.trusted = line.contains("boolean true");
                }
                "AddressType" => {
                    if let Some(val) = extract_quoted_string(line) {
                        info.address_type_random = val.eq_ignore_ascii_case("random");
                    }
                }
                "Appearance" => {
                    if let Some(num) = line
                        .split_whitespace()
                        .last()
                        .and_then(|s| s.parse::<u16>().ok())
                    {
                        info.appearance = num;
                    }
                }
                "Class" => {
                    if let Some(num) = line
                        .split_whitespace()
                        .last()
                        .and_then(|s| s.parse::<u32>().ok())
                    {
                        info.has_classic_keyboard_class =
                            ((num & 0x1F00) == 0x0500) && ((num & 0x0040) != 0);
                    }
                }
                "Icon" => {
                    info.has_keyboard_icon =
                        extract_quoted_string(line).is_some_and(|v| v == "input-keyboard");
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
/// The MTK Bluedroid first line is almost entirely ASCII (error name, English message,
/// object path), so a 60-scalar budget effectively equals 60 graphemes here. Classification
/// always happens on the untruncated stderr before this boundary-only truncation.
pub(super) fn short_err(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e).trim();
    let first = first.strip_prefix("Error ").unwrap_or(first);
    let first = first.strip_prefix("org.bluez.Error.").unwrap_or(first);
    first.chars().take(60).collect()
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

    sort_managed_devices(&mut devices);
    devices
}

/// Sorts devices: connected first, then paired, then HID (0x1812/0x1124), then named devices, then alphabetical.
pub(super) fn sort_managed_devices(devices: &mut [BtDeviceRow]) {
    devices.sort_by(|a, b| {
        let a_named = !a.has_mac_like_name();
        let b_named = !b.has_mac_like_name();
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| b.is_hid_candidate.cmp(&a.is_hid_candidate))
            .then_with(|| b_named.cmp(&a_named))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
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
mod tests;
