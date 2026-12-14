use crate::input::SysfsKeyboardNode;

pub(super) fn has_keyboard_for_device(
    target_mac: &str,
    connected_devices: &[(String, String)],
    nodes: &[SysfsKeyboardNode],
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

fn node_identity_fields(node: &SysfsKeyboardNode) -> impl Iterator<Item = &str> {
    node.uniq
        .as_deref()
        .into_iter()
        .chain(node.phys.as_deref())
        .chain(std::iter::once(
            node.sysfs_path.to_str().unwrap_or_default(),
        ))
}

fn node_mac_identity(node: &SysfsKeyboardNode) -> Result<Option<[u8; 6]>, ()> {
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

#[cfg(test)]
mod tests {
    use super::has_keyboard_for_device;
    use crate::input::SysfsKeyboardNode;
    use std::path::PathBuf;

    fn keyboard_node(name: &str, uniq: Option<&str>) -> SysfsKeyboardNode {
        keyboard_node_with_identities(name, uniq, None)
    }

    fn keyboard_node_with_identities(
        name: &str,
        uniq: Option<&str>,
        phys: Option<&str>,
    ) -> SysfsKeyboardNode {
        SysfsKeyboardNode {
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
