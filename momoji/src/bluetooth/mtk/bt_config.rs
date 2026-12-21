use super::diag::bt_debug_enabled;
use super::radio::MTK_STATE_DIR;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const BT_CONFIG_FILENAME: &str = "bt_config.conf";
/// [DEFAULT] 256 KiB cap (real Kobo `bt_config.conf` is ~1.4 KiB) to avoid unbounded allocation
/// on 32-bit ARMv7 (~304 MiB RAM, no swap) if the file is corrupted.
pub(super) const MAX_BT_CONFIG_BYTES: usize = 256 * 1024;

pub(super) fn default_bt_config_path() -> PathBuf {
    Path::new(MTK_STATE_DIR).join(BT_CONFIG_FILENAME)
}

/// Reads remote device `Name` entries from Bluedroid's `bt_config.conf` (strictly read-only).
/// Keys are canonical uppercase colon-separated MAC addresses (`AA:BB:CC:DD:EE:FF`).
/// Missing, unreadable, oversized, or malformed files return an empty map.
pub(super) fn load_bt_config_names(path: &Path) -> HashMap<String, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            if err.kind() != ErrorKind::NotFound && bt_debug_enabled() {
                eprintln!(
                    "[bt-mtk] Skipping bt_config fallback ({}): {:?}",
                    path.display(),
                    err.kind()
                );
            }
            return HashMap::new();
        }
    };

    let mut buf = Vec::new();
    let cap = (MAX_BT_CONFIG_BYTES as u64) + 1;
    if let Err(err) = file.take(cap).read_to_end(&mut buf) {
        if bt_debug_enabled() {
            eprintln!(
                "[bt-mtk] Skipping bt_config fallback ({}): {:?}",
                path.display(),
                err.kind()
            );
        }
        return HashMap::new();
    }
    if buf.len() > MAX_BT_CONFIG_BYTES {
        if bt_debug_enabled() {
            eprintln!(
                "[bt-mtk] Skipping bt_config fallback ({}): size cap exceeded",
                path.display()
            );
        }
        return HashMap::new();
    }

    parse_bt_config_names(&buf)
}

/// Parses remote device `Name` values from valid `[xx:xx:xx:xx:xx:xx]` sections.
/// Non-MAC sections (`[Info]`, `[Adapter]`) and malformed headers reset the active section so
/// lines never bleed across sections. Secret keys (`LinkKey`, `LE_LOCAL_KEY_*`, etc.) are never
/// stored or logged.
pub(super) fn parse_bt_config_names(bytes: &[u8]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut current_mac: Option<String> = None;

    for (idx, raw_line) in bytes.split(|&b| b == b'\n').enumerate() {
        let line = if idx == 0 {
            raw_line
                .strip_prefix(&[0xEF, 0xBB, 0xBF])
                .unwrap_or(raw_line)
        } else {
            raw_line
        };
        let trimmed = trim_ascii_whitespace(line);
        if trimmed.is_empty() || trimmed[0] == b'#' || trimmed[0] == b';' {
            continue;
        }
        if trimmed[0] == b'[' {
            current_mac = std::str::from_utf8(trimmed)
                .ok()
                .and_then(|s| s.strip_prefix('['))
                .and_then(|s| s.strip_suffix(']'))
                .map(str::trim)
                .filter(|section| is_colon_mac(section))
                .map(str::to_ascii_uppercase);
            continue;
        }

        let Some(mac) = current_mac.as_deref() else {
            continue;
        };
        let Ok(line_str) = std::str::from_utf8(trimmed) else {
            continue;
        };
        let Some((key, value)) = line_str.split_once('=') else {
            continue;
        };
        if key.trim() != "Name" {
            continue;
        }
        let name = value.trim();
        if name.is_empty() || name.chars().any(char::is_control) || is_same_mac_label(mac, name) {
            continue;
        }
        names.insert(mac.to_string(), name.to_string());
    }

    names
}

fn trim_ascii_whitespace(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = slice.split_last() {
        if last.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

fn is_colon_mac(section: &str) -> bool {
    let bytes = section.as_bytes();
    bytes.len() == 17
        && bytes.iter().enumerate().all(|(idx, &b)| {
            if idx % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn is_same_mac_label(canonical_upper_mac: &str, name: &str) -> bool {
    name.trim()
        .replace('-', ":")
        .eq_ignore_ascii_case(canonical_upper_mac)
}

#[cfg(test)]
mod tests;
