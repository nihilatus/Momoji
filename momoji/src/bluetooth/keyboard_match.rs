use crate::kernel::SysfsKeyboardNode;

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

    let reversed_target = reverse_mac(target_address);
    let reversed_target_is_other_device = connected_devices
        .iter()
        .any(|(mac, _)| parse_mac(mac).is_some_and(|address| address == reversed_target));
    if reversed_target != target_address
        && !reversed_target_is_other_device
        && nodes
            .iter()
            .any(|node| node_mac_identity(node) == Ok(Some(reversed_target)))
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

fn reverse_mac(mut address: [u8; 6]) -> [u8; 6] {
    address.reverse();
    address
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
            return (3..6).contains(&octets);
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
mod tests;
