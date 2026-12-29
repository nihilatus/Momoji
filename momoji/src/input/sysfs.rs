use crate::kernel::{HidProbe, SysfsKeyboardNode};
use std::fs;
use std::path::Path;

/// Sole `/sys/class/input` implementation of [`HidProbe`].
/// On Linux this probes virtual `uhid` keyboard nodes exposed in sysfs.
#[derive(Debug, Default, Clone, Copy)]
pub struct SysfsHidProbe;

impl HidProbe for SysfsHidProbe {
    fn has_external_keyboard(&self) -> bool {
        has_uhid_keyboard()
    }

    fn external_keyboard_nodes(&self) -> Vec<SysfsKeyboardNode> {
        uhid_keyboard_nodes()
    }

    fn describe_sysfs_input_devices(&self) -> String {
        describe_sysfs_input_devices()
    }
}

pub(super) fn parse_event_index(name: &str) -> Option<usize> {
    let suffix = name.strip_prefix("event")?;
    if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

pub(super) fn enumerate_event_indices(sysfs_root: &Path) -> Vec<usize> {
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

pub(super) fn read_sysfs_target(idx: usize) -> Option<String> {
    let sys_link = format!("/sys/class/input/event{}", idx);
    if !Path::new(&sys_link).exists() {
        return None;
    }
    Some(
        fs::read_link(&sys_link)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| format!("event{}", idx)),
    )
}

pub(super) fn read_sysfs_attribute(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn is_uhid_sysfs_node(base: &Path) -> bool {
    fs::read_link(base)
        .map(|p| p.to_string_lossy().contains("uhid"))
        .unwrap_or(false)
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

fn sysfs_key_cap_has_keyboard(cap: &str) -> bool {
    sysfs_bitmap_has_bits(cap, &super::REQUIRED_KEYBOARD_KEYS)
}

pub(super) fn input_caps_have_keyboard(ev_cap: &str, key_cap: &str) -> bool {
    sysfs_bitmap_has_bits(ev_cap, &[super::EV_KEY as usize]) && sysfs_key_cap_has_keyboard(key_cap)
}

pub(super) fn sysfs_probe_keyboard(idx: usize) -> bool {
    sysfs_probe_keyboard_in(Path::new("/sys/class/input"), idx)
}

pub(super) fn sysfs_probe_keyboard_in(class_input: &Path, idx: usize) -> bool {
    let capabilities = class_input
        .join(format!("event{idx}"))
        .join("device/capabilities");
    let ev_cap = fs::read_to_string(capabilities.join("ev")).unwrap_or_default();
    let key_cap = fs::read_to_string(capabilities.join("key")).unwrap_or_default();
    input_caps_have_keyboard(&ev_cap, &key_cap)
}

fn has_uhid_keyboard() -> bool {
    !uhid_keyboard_nodes().is_empty()
}

fn uhid_keyboard_nodes() -> Vec<SysfsKeyboardNode> {
    uhid_keyboard_nodes_from_roots(Path::new("/sys"), Path::new("/dev/input"))
}

fn uhid_keyboard_nodes_from_roots(sysfs_root: &Path, device_root: &Path) -> Vec<SysfsKeyboardNode> {
    let mut nodes = Vec::new();
    for idx in enumerate_event_indices(sysfs_root) {
        let event_path = device_root.join(format!("event{}", idx));
        if !event_path.exists() {
            continue;
        }
        let base = sysfs_root.join("class/input").join(format!("event{}", idx));
        if !is_uhid_sysfs_node(&base) {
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
        nodes.push(SysfsKeyboardNode {
            name: read_sysfs_attribute(&device_path.join("name")).unwrap_or_default(),
            uniq: read_sysfs_attribute(&device_path.join("uniq")),
            phys: read_sysfs_attribute(&device_path.join("phys")),
            sysfs_path,
        });
    }
    nodes
}

fn describe_sysfs_input_devices() -> String {
    describe_sysfs_input_devices_from_sysfs(Path::new("/sys"))
}

fn describe_sysfs_input_devices_from_sysfs(sysfs_root: &Path) -> String {
    let mut items = Vec::new();
    for idx in enumerate_event_indices(sysfs_root) {
        let base = sysfs_root.join("class/input").join(format!("event{}", idx));
        let name = read_sysfs_attribute(&base.join("device/name")).unwrap_or_else(|| "?".into());
        let uhid = is_uhid_sysfs_node(&base);
        let ev_cap = fs::read_to_string(base.join("device/capabilities/ev")).unwrap_or_default();
        let key_cap = fs::read_to_string(base.join("device/capabilities/key")).unwrap_or_default();
        let is_kbd = input_caps_have_keyboard(&ev_cap, &key_cap);
        items.push(format!(
            "event{}({},uhid={},kbd={})",
            idx, name, uhid as u8, is_kbd as u8
        ));
    }
    items.join(", ")
}

#[cfg(test)]
mod tests;
