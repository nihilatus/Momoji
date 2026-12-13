use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct EvdevKeyboardNode {
    pub(crate) name: String,
    pub(crate) uniq: Option<String>,
    pub(crate) phys: Option<String>,
    pub(crate) sysfs_path: PathBuf,
}

pub(crate) fn sysfs_key_cap_has_keyboard(cap: &str) -> bool {
    // KEY_Q (16), KEY_ENTER (28), KEY_A (30)
    sysfs_bitmap_has_bits(cap, &[16, 28, 30])
}

pub(crate) fn input_caps_have_keyboard(ev_cap: &str, key_cap: &str) -> bool {
    sysfs_bitmap_has_bits(ev_cap, &[1]) && sysfs_key_cap_has_keyboard(key_cap)
}

fn sysfs_bitmap_has_bits(cap: &str, required_bits: &[usize]) -> bool {
    let words: Vec<&str> = cap.split_whitespace().collect();
    if words.is_empty()
        || words
            .iter()
            .any(|word| word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return false;
    }

    if words.len() == 1 {
        let bitmap = words[0].as_bytes();
        return required_bits.iter().all(|&bit| {
            let nibble = bit / 4;
            let Some(&byte) = bitmap.iter().rev().nth(nibble) else {
                return false;
            };
            let value = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return false,
            };
            value & (1 << (bit % 4)) != 0
        });
    }

    // Linux sysfs prints multiword bitmaps from most-significant to least-significant.
    // Words are 32 bits on Kobo's ARMv7 kernel and 64 bits on 64-bit kernels.
    let max_word_len = words.iter().map(|word| word.len()).max().unwrap_or(0);
    let word_bits = if max_word_len <= 8 {
        32
    } else if max_word_len <= 16 {
        64
    } else {
        return false;
    };
    let parsed_words: Option<Vec<u64>> = words
        .iter()
        .map(|word| {
            if word.len() > word_bits / 4 {
                None
            } else {
                u64::from_str_radix(word, 16).ok()
            }
        })
        .collect();
    let Some(parsed_words) = parsed_words else {
        return false;
    };

    required_bits.iter().all(|&bit| {
        parsed_words
            .iter()
            .rev()
            .nth(bit / word_bits)
            .is_some_and(|word| word & (1u64 << (bit % word_bits)) != 0)
    })
}

pub(crate) fn has_evdev_keyboard() -> bool {
    !evdev_keyboard_nodes().is_empty()
}

pub(crate) fn evdev_keyboard_nodes() -> Vec<EvdevKeyboardNode> {
    evdev_keyboard_nodes_from_roots(Path::new("/sys"), Path::new("/dev/input"))
}

pub(crate) fn parse_event_index(name: &str) -> Option<usize> {
    let suffix = name.strip_prefix("event")?;
    if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

pub(crate) fn enumerate_event_indices(sysfs_root: &Path) -> Vec<usize> {
    let mut indices = fs::read_dir(sysfs_root.join("class/input"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| parse_event_index(entry.file_name().to_string_lossy().as_ref()))
        .collect::<Vec<_>>();
    indices.sort_unstable();
    indices.dedup();
    indices
}

fn evdev_keyboard_nodes_from_roots(
    sysfs_root: &Path,
    device_root: &Path,
) -> Vec<EvdevKeyboardNode> {
    let mut nodes = Vec::new();
    for idx in enumerate_event_indices(sysfs_root) {
        let event_path = device_root.join(format!("event{}", idx));
        if !event_path.exists() {
            continue;
        }
        let base = sysfs_root.join("class/input").join(format!("event{}", idx));
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        if !uhid {
            continue;
        }
        let ev_path = base.join("device/capabilities/ev");
        let ev_cap = fs::read_to_string(&ev_path).unwrap_or_default();
        let cap_path = base.join("device/capabilities/key");
        let Ok(key_cap) = fs::read_to_string(&cap_path) else {
            continue;
        };
        if !input_caps_have_keyboard(&ev_cap, &key_cap) {
            continue;
        }
        let device_path = base.join("device");
        let sysfs_path = fs::canonicalize(&base).unwrap_or_else(|_| base.clone());
        nodes.push(EvdevKeyboardNode {
            name: read_sysfs_attribute_path(&device_path.join("name")).unwrap_or_default(),
            uniq: read_sysfs_attribute_path(&device_path.join("uniq")),
            phys: read_sysfs_attribute_path(&device_path.join("phys")),
            sysfs_path,
        });
    }
    nodes
}

pub(crate) fn has_keyboard_for_device(
    target_mac: &str,
    connected_devices: &[(String, String)],
    nodes: &[EvdevKeyboardNode],
) -> bool {
    let Some(target_address) = parse_mac(target_mac) else {
        return false;
    };
    let mut targets = connected_devices
        .iter()
        .filter(|(mac, _)| parse_mac(mac).is_some_and(|address| address == target_address));
    let Some((_, target_name)) = targets.next() else {
        return false;
    };
    if targets.next().is_some() {
        return false;
    }

    if nodes
        .iter()
        .any(|node| node_mac_identity(node) == Ok(Some(target_address)))
    {
        return true;
    }

    let target_name = target_name.trim();
    if target_name.is_empty()
        || connected_devices
            .iter()
            .filter(|(_, name)| name.trim() == target_name)
            .count()
            != 1
    {
        return false;
    }

    let mut matching_nodes = nodes.iter().filter(|node| node.name.trim() == target_name);
    let Some(node) = matching_nodes.next() else {
        return false;
    };
    matching_nodes.next().is_none() && node_mac_identity(node) == Ok(None)
}

fn read_sysfs_attribute_path(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_mac(value: &str) -> Option<[u8; 6]> {
    let mut nibbles = Vec::with_capacity(12);
    for byte in value.bytes() {
        if let Some(value) = hex_nibble(byte) {
            nibbles.push(value);
        } else if !matches!(byte, b':' | b'-' | b'_') {
            return None;
        }
    }
    if nibbles.len() != 12 {
        return None;
    }
    Some(std::array::from_fn(|index| {
        (nibbles[index * 2] << 4) | nibbles[index * 2 + 1]
    }))
}

fn node_identity_fields(node: &EvdevKeyboardNode) -> impl Iterator<Item = &str> {
    node.uniq
        .as_deref()
        .into_iter()
        .chain(node.phys.as_deref())
        .chain(std::iter::once(
            node.sysfs_path.to_str().unwrap_or_default(),
        ))
}

fn node_mac_identity(node: &EvdevKeyboardNode) -> Result<Option<[u8; 6]>, ()> {
    let mut address = None;
    for field in node_identity_fields(node) {
        for field_address in identity_contains_mac(field)? {
            if address.is_some_and(|address| address != field_address) {
                return Err(());
            }
            address = Some(field_address);
        }
    }
    Ok(address)
}

fn identity_contains_mac(identity: &str) -> Result<Vec<[u8; 6]>, ()> {
    let bytes = identity.as_bytes();
    let mut addresses = Vec::new();
    for start in 0..bytes.len() {
        if start > 0 {
            if bytes[start - 1].is_ascii_alphanumeric() {
                continue;
            }
            if start >= 3
                && matches!(bytes[start - 1], b':' | b'-' | b'_')
                && bytes[start - 3..start - 1]
                    .iter()
                    .all(|byte| hex_nibble(*byte).is_some())
            {
                continue;
            }
        }
        for separator in [None, Some(b':'), Some(b'-'), Some(b'_')] {
            let mut cursor = start;
            let mut address = [0; 6];
            let mut valid = true;
            for index in 0..address.len() {
                let Some(high) = bytes.get(cursor).and_then(|byte| hex_nibble(*byte)) else {
                    valid = false;
                    break;
                };
                let Some(low) = bytes.get(cursor + 1).and_then(|byte| hex_nibble(*byte)) else {
                    valid = false;
                    break;
                };
                address[index] = (high << 4) | low;
                cursor += 2;
                if index < address.len() - 1 {
                    match separator {
                        Some(separator) if bytes.get(cursor) == Some(&separator) => cursor += 1,
                        Some(_) => {
                            valid = false;
                            break;
                        }
                        None if bytes
                            .get(cursor)
                            .is_some_and(|byte| matches!(byte, b':' | b'-' | b'_')) =>
                        {
                            valid = false;
                            break;
                        }
                        None => {}
                    }
                }
            }
            if !valid {
                if looks_like_malformed_mac(bytes, start) {
                    return Err(());
                }
                continue;
            }

            if bytes.get(cursor).is_some_and(|byte| {
                byte.is_ascii_alphanumeric()
                    || (matches!(byte, b':' | b'-' | b'_')
                        && bytes
                            .get(cursor + 1)
                            .is_some_and(|next| next.is_ascii_alphanumeric()))
            }) {
                return Err(());
            }
            if !addresses.contains(&address) {
                addresses.push(address);
                if addresses.len() > 1 {
                    return Err(());
                }
            }
        }
    }
    Ok(addresses)
}

fn looks_like_malformed_mac(bytes: &[u8], start: usize) -> bool {
    let mut cursor = start;
    let mut octets = 0;
    let mut first_separator = None;
    let mut has_mixed_separators = false;
    loop {
        let Some(pair) = bytes.get(cursor..cursor + 2) else {
            return octets >= 3;
        };
        if !pair.iter().all(|byte| hex_nibble(*byte).is_some()) {
            return octets >= 3;
        }
        cursor += 2;
        octets += 1;

        let Some(separator @ (b':' | b'-' | b'_')) = bytes.get(cursor).copied() else {
            return octets >= 3 && octets < 6;
        };
        if octets == 6 {
            return false;
        }
        if first_separator.is_some_and(|first| first != separator) {
            has_mixed_separators = true;
        }
        if has_mixed_separators && octets >= 3 {
            return true;
        }
        first_separator.get_or_insert(separator);
        cursor += 1;
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn log_input_devices(tag: &str) {
    log_input_devices_from_sysfs(tag, Path::new("/sys"));
}

fn log_input_devices_from_sysfs(tag: &str, sysfs_root: &Path) {
    let mut items = Vec::new();
    for idx in enumerate_event_indices(sysfs_root) {
        let base = sysfs_root.join("class/input").join(format!("event{}", idx));
        let name = fs::read_to_string(base.join("device/name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "?".to_string());
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        let key_cap = fs::read_to_string(base.join("device/capabilities/key")).unwrap_or_default();
        let is_kbd = sysfs_key_cap_has_keyboard(&key_cap);
        items.push(format!(
            "event{}({},uhid={},kbd={})",
            idx, name, uhid as u8, is_kbd as u8
        ));
    }
    eprintln!("[bt-mtk] {} inputs: [{}]", tag, items.join(", "));
}

#[cfg(test)]
mod tests {
    use super::{
        enumerate_event_indices, evdev_keyboard_nodes_from_roots, has_keyboard_for_device,
        input_caps_have_keyboard, parse_event_index, sysfs_key_cap_has_keyboard, EvdevKeyboardNode,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn keyboard_node(name: &str, uniq: Option<&str>) -> EvdevKeyboardNode {
        keyboard_node_with_identities(name, uniq, None)
    }

    fn keyboard_node_with_identities(
        name: &str,
        uniq: Option<&str>,
        phys: Option<&str>,
    ) -> EvdevKeyboardNode {
        EvdevKeyboardNode {
            name: name.to_string(),
            uniq: uniq.map(str::to_string),
            phys: phys.map(str::to_string),
            sysfs_path: PathBuf::from(
                "/sys/devices/virtual/misc/uhid/0005:1D6B:0101.0001/input/input3/event3",
            ),
        }
    }

    fn connected_devices(devices: &[(&str, &str)]) -> Vec<(String, String)> {
        devices
            .iter()
            .map(|(mac, name)| (mac.to_string(), name.to_string()))
            .collect()
    }

    fn sysfs_bitmap_with_bits(bits: &[usize]) -> String {
        let last_word = bits.iter().copied().max().unwrap_or(0) / 32;
        let mut words = vec![0u32; last_word + 1];
        for &bit in bits {
            words[bit / 32] |= 1 << (bit % 32);
        }
        words
            .iter()
            .rev()
            .map(|word| format!("{word:08x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn temp_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("momoji-{label}-{nonce}"))
    }

    fn add_event_fixture(
        root: &Path,
        index: usize,
        target: &str,
        device_node_exists: bool,
        ev_cap: &str,
        key_cap: &str,
        name: &str,
    ) {
        let class_input = root.join("sys/class/input");
        let target_path = root.join("sys/devices").join(target);
        fs::create_dir_all(target_path.join("device/capabilities")).unwrap();
        fs::create_dir_all(&class_input).unwrap();
        std::os::unix::fs::symlink(&target_path, class_input.join(format!("event{index}")))
            .unwrap();
        fs::write(target_path.join("device/capabilities/ev"), ev_cap).unwrap();
        fs::write(target_path.join("device/capabilities/key"), key_cap).unwrap();
        fs::write(target_path.join("device/name"), name).unwrap();
        if device_node_exists {
            let device_input = root.join("dev/input");
            fs::create_dir_all(&device_input).unwrap();
            fs::write(device_input.join(format!("event{index}")), []).unwrap();
        }
    }

    #[test]
    fn parses_only_exact_event_names() {
        for (name, expected) in [
            ("event0", Some(0)),
            ("event3", Some(3)),
            ("event23", Some(23)),
            ("event24", Some(24)),
            ("event31", Some(31)),
            ("event128", Some(128)),
        ] {
            assert_eq!(parse_event_index(name), expected);
        }
        for name in ["event", "eventfoo", "event2x", "mouse0", "mice", "input0"] {
            assert_eq!(parse_event_index(name), None);
        }
    }

    #[test]
    fn enumerates_all_valid_events_numerically_without_a_fixed_maximum() {
        let root = temp_root("sysfs");
        let input = root.join("class/input");
        fs::create_dir_all(&input).unwrap();
        for name in [
            "event128", "event24", "event3", "event23", "event31", "event0", "event", "eventfoo",
            "event2x", "mouse0", "mice", "input0",
        ] {
            fs::create_dir(input.join(name)).unwrap();
        }
        assert_eq!(
            enumerate_event_indices(Path::new(&root)),
            vec![0, 3, 23, 24, 31, 128]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn discovers_only_present_uhid_keyboard_nodes_including_high_indices() {
        let root = temp_root("evdev");
        let mouse_keys = sysfs_bitmap_with_bits(&[0x110, 0x111]);
        add_event_fixture(
            &root,
            128,
            "virtual/misc/uhid/keyboard/input/input1/event128",
            true,
            "2",
            "50010000",
            "UHID Keyboard",
        );
        add_event_fixture(
            &root,
            129,
            "devices/platform/physical-keyboard/input/input2/event129",
            true,
            "2",
            "50010000",
            "Physical Keyboard",
        );
        add_event_fixture(
            &root,
            130,
            "virtual/misc/uhid/mouse/input/input3/event130",
            true,
            "2",
            &mouse_keys,
            "UHID Mouse",
        );
        add_event_fixture(
            &root,
            131,
            "virtual/misc/uhid/missing-node/input/input4/event131",
            false,
            "2",
            "50010000",
            "Missing Device Node",
        );

        let nodes = evdev_keyboard_nodes_from_roots(&root.join("sys"), &root.join("dev/input"));
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "UHID Keyboard");
        assert!(nodes[0].sysfs_path.to_string_lossy().contains("uhid"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detects_keyboard_from_keyboard_specific_capabilities() {
        assert!(input_caps_have_keyboard("2", "50010000"));
    }

    #[test]
    fn rejects_mouse_buttons() {
        let mouse_keys = sysfs_bitmap_with_bits(&[0x110, 0x111]);
        assert!(!input_caps_have_keyboard("2", &mouse_keys));
    }

    #[test]
    fn rejects_game_controller_buttons() {
        let controller_keys = sysfs_bitmap_with_bits(&[0x130, 0x131]);
        assert!(!input_caps_have_keyboard("2", &controller_keys));
    }

    #[test]
    fn rejects_ev_key_without_keyboard_keys() {
        assert!(!input_caps_have_keyboard("2", "0"));
        assert!(!input_caps_have_keyboard("0", "50010000"));
    }

    #[test]
    fn rejects_empty_or_malformed_capabilities() {
        assert!(!input_caps_have_keyboard("", "50010000"));
        assert!(!input_caps_have_keyboard("2", ""));
        assert!(!input_caps_have_keyboard("2", "5001000g"));
        assert!(!input_caps_have_keyboard("2 malformed", "50010000"));
    }

    #[test]
    fn parses_compact_and_32_or_64_bit_sysfs_bitmaps() {
        assert!(sysfs_key_cap_has_keyboard("50010000"));
        assert!(sysfs_key_cap_has_keyboard("00000000 50010000"));
        assert!(sysfs_key_cap_has_keyboard(
            "0000000000000000 0000000050010000"
        ));
    }

    #[test]
    fn checks_bits_at_their_bitmap_positions() {
        assert!(!sysfs_key_cap_has_keyboard("50010000 00000000"));
    }

    #[test]
    fn unrelated_keyboard_does_not_confirm_direct_ble_target() {
        let connected = connected_devices(&[("AA:AA:AA:AA:AA:AA", "Keyboard A")]);
        let nodes = [keyboard_node("Keyboard A", None)];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn connected_non_keyboard_peripheral_is_not_operational_keyboard() {
        let connected = connected_devices(&[
            ("AA:AA:AA:AA:AA:AA", "Keyboard A"),
            ("BB:BB:BB:BB:BB:BB", "Mouse B"),
        ]);
        let nodes = [keyboard_node("Keyboard A", None)];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn matching_unique_keyboard_name_confirms_target() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node("Keyboard B", None)];
        assert!(has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn target_without_input_node_fails_while_another_keyboard_is_active() {
        let connected = connected_devices(&[
            ("AA:AA:AA:AA:AA:AA", "Keyboard A"),
            ("BB:BB:BB:BB:BB:BB", "Keyboard B"),
        ]);
        let nodes = [keyboard_node("Keyboard A", None)];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn duplicate_names_fail_closed_without_mac_identity() {
        let connected = connected_devices(&[
            ("AA:AA:AA:AA:AA:AA", "Twin Keyboard"),
            ("BB:BB:BB:BB:BB:BB", "Twin Keyboard"),
        ]);
        let nodes = [keyboard_node("Twin Keyboard", None)];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn explicit_sysfs_mac_identity_resolves_duplicate_names() {
        let connected = connected_devices(&[
            ("AA:AA:AA:AA:AA:AA", "Twin Keyboard"),
            ("BB:BB:BB:BB:BB:BB", "Twin Keyboard"),
        ]);
        let nodes = [keyboard_node("Twin Keyboard", Some("bb:bb:bb:bb:bb:bb"))];
        assert!(has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn conflicting_uniq_target_and_phys_other_reject_node() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node_with_identities(
            "Keyboard B",
            Some("BB:BB:BB:BB:BB:BB"),
            Some("AA:AA:AA:AA:AA:AA"),
        )];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn conflicting_uniq_other_and_phys_target_reject_node() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node_with_identities(
            "Keyboard B",
            Some("AA:AA:AA:AA:AA:AA"),
            Some("BB:BB:BB:BB:BB:BB"),
        )];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn consistent_identity_fields_accept_target() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node_with_identities(
            "Keyboard B",
            Some("BB:BB:BB:BB:BB:BB"),
            Some("bb-bb-bb-bb-bb-bb"),
        )];
        assert!(has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn a_single_explicit_target_identity_is_sufficient() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node("Keyboard B", Some("bb_bb_bb_bb_bb_bb"))];
        assert!(has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
        let unseparated = [keyboard_node("Keyboard B", Some("bbbbbbbbbbbb"))];
        assert!(has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &unseparated
        ));
    }

    #[test]
    fn unrelated_node_mac_cannot_match_by_name() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node("Keyboard B", Some("AA:AA:AA:AA:AA:AA"))];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn longer_identity_with_target_mac_prefix_is_rejected() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node("Keyboard B", Some("BB:BB:BB:BB:BB:BB:00"))];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn multiple_addresses_in_one_identity_field_are_rejected() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let nodes = [keyboard_node(
            "Keyboard B",
            Some("BB:BB:BB:BB:BB:BB/AA:AA:AA:AA:AA:AA"),
        )];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }

    #[test]
    fn malformed_mac_like_identity_blocks_name_fallback() {
        let connected = connected_devices(&[("BB:BB:BB:BB:BB:BB", "Keyboard B")]);
        let invalid_octet = [keyboard_node(
            "Keyboard B",
            Some("BB:BB:BB:BB:BB:BB/AA:AA:AA:AA:EE:GG"),
        )];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &invalid_octet
        ));
        let mixed_separators = [keyboard_node("Keyboard B", Some("BB:BB-BB:BB:BB:BB"))];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &mixed_separators
        ));
        for truncated in ["BB:BB:BB:BB:BB:G", "BB:BB:BB:BB:BB"] {
            let nodes = [keyboard_node("Keyboard B", Some(truncated))];
            assert!(!has_keyboard_for_device(
                "BB:BB:BB:BB:BB:BB",
                &connected,
                &nodes
            ));
        }
    }

    #[test]
    fn auto_reconnect_is_not_suppressed_by_an_unrelated_peripheral() {
        let connected = connected_devices(&[("AA:AA:AA:AA:AA:AA", "Mouse A")]);
        let nodes = [keyboard_node("Keyboard A", None)];
        assert!(!has_keyboard_for_device(
            "BB:BB:BB:BB:BB:BB",
            &connected,
            &nodes
        ));
    }
}
