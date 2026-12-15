use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SysfsKeyboardNode {
    pub name: String,
    pub uniq: Option<String>,
    pub phys: Option<String>,
    pub sysfs_path: PathBuf,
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

pub(crate) fn has_uhid_keyboard() -> bool {
    !uhid_keyboard_nodes().is_empty()
}

pub(crate) fn uhid_keyboard_nodes() -> Vec<SysfsKeyboardNode> {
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

pub(crate) fn describe_sysfs_input_devices() -> String {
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
mod tests {
    #[cfg(unix)]
    use super::{describe_sysfs_input_devices_from_sysfs, uhid_keyboard_nodes_from_roots};
    use super::{
        enumerate_event_indices, input_caps_have_keyboard, parse_event_index,
        sysfs_key_cap_has_keyboard,
    };
    use crate::input::{KEY_A, KEY_ENTER, KEY_SPACE, KEY_Z, REQUIRED_KEYBOARD_KEYS};
    use momoji_test_support::{
        input_capabilities, input_capability, materialize_sysfs_event_entries, TestSandbox,
    };

    fn sysfs_bitmap_32_with_bits(bits: &[usize]) -> String {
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

    fn sysfs_bitmap_64_with_bits(bits: &[usize]) -> String {
        let last_word = bits.iter().copied().max().unwrap_or(0) / 64;
        let mut words = vec![0u64; last_word + 1];
        for &bit in bits {
            words[bit / 64] |= 1u64 << (bit % 64);
        }
        words
            .iter()
            .rev()
            .map(|word| format!("{word:016x}"))
            .collect::<Vec<_>>()
            .join(" ")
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
        let sandbox = TestSandbox::new("sysfs_enum");
        materialize_sysfs_event_entries(&sandbox, "sysfs_full_enum");
        assert_eq!(
            enumerate_event_indices(sandbox.root()),
            vec![0, 3, 23, 24, 31, 128]
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovers_only_present_uhid_keyboard_nodes_including_high_indices() {
        let sandbox = TestSandbox::new("sysfs_uhid_evdev");
        momoji_test_support::materialize_sysfs_device_tree(&sandbox, "uhid_discovery_mixed");

        let nodes =
            uhid_keyboard_nodes_from_roots(&sandbox.path("sys"), &sandbox.path("dev/input"));
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "UHID Keyboard");
        assert!(nodes[0].sysfs_path.to_string_lossy().contains("uhid"));
    }

    #[test]
    fn detects_keyboard_across_32_and_64_bit_sysfs_bitmaps() {
        for case in [
            // 32-bit ARMv7 (Kobo Clara BW): KEY_Z (44) & KEY_SPACE (57) in word 1, KEY_ENTER (28) & KEY_A (30) in word 0
            "kbd_32bit_padded",
            "kbd_32bit_compact",
            "kbd_32bit_leading_zero",
            "full_keyboard_120013",
            // 64-bit Linux: all 4 keys fall in word 0 (0x0200100050000000)
            "kbd_64bit_compact",
            "kbd_64bit_padded",
            "kbd_64bit_leading_zero",
            "kbd_64bit_high_word",
        ] {
            let cap = input_capability(case);
            assert!(
                input_caps_have_keyboard(&cap.ev, &cap.key),
                "capability case {case} should detect keyboard"
            );
        }
    }

    #[test]
    fn requires_all_four_keys_in_both_32_and_64_bit_bitmaps() {
        assert_eq!(REQUIRED_KEYBOARD_KEYS, [KEY_A, KEY_Z, KEY_SPACE, KEY_ENTER]);
        let full_32 = sysfs_bitmap_32_with_bits(&REQUIRED_KEYBOARD_KEYS);
        let full_64 = sysfs_bitmap_64_with_bits(&REQUIRED_KEYBOARD_KEYS);
        assert_eq!(full_32, input_capability("kbd_32bit_padded").key);
        assert_eq!(full_64, input_capability("kbd_64bit_padded").key);
        assert!(input_caps_have_keyboard("2", &full_32));
        assert!(input_caps_have_keyboard("2", &full_64));

        for missing in REQUIRED_KEYBOARD_KEYS {
            let remaining: Vec<usize> = REQUIRED_KEYBOARD_KEYS
                .iter()
                .copied()
                .filter(|&key| key != missing)
                .collect();
            let partial_32 = sysfs_bitmap_32_with_bits(&remaining);
            let partial_64 = sysfs_bitmap_64_with_bits(&remaining);
            assert!(
                !input_caps_have_keyboard("2", &partial_32),
                "32-bit bitmap missing key {missing} should be rejected"
            );
            assert!(
                !input_caps_have_keyboard("2", &partial_64),
                "64-bit bitmap missing key {missing} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_legacy_three_key_mask_without_z_and_space() {
        // Legacy KEY_Q (16) + KEY_ENTER (28) + KEY_A (30) = 0x50010000
        for case in [
            "legacy_3key_single",
            "legacy_3key_32bit_2words",
            "legacy_3key_64bit_2words",
        ] {
            let cap = input_capability(case);
            assert!(
                !sysfs_key_cap_has_keyboard(&cap.key),
                "legacy case {case} should be rejected"
            );
            assert!(!input_caps_have_keyboard(&cap.ev, &cap.key));
        }
    }

    #[test]
    fn rejects_non_keyboard_and_shifted_or_malformed_capabilities() {
        for case in [
            "mouse_btn_left_right",
            "controller_buttons",
            "power_keys",
            "zero_key",
            "zero_ev",
            "empty_ev",
            "empty_key",
            "malformed_nonhex_key",
            "malformed_multiword_ev",
        ] {
            let cap = input_capability(case);
            assert!(
                !input_caps_have_keyboard(&cap.ev, &cap.key),
                "capability case {case} should be rejected"
            );
        }

        // Shifted words (bits moved into higher words) must not match
        for case in ["shifted_32bit", "shifted_64bit"] {
            let cap = input_capability(case);
            assert!(
                !sysfs_key_cap_has_keyboard(&cap.key),
                "shifted capability case {case} should be rejected"
            );
        }

        for cap in input_capabilities() {
            assert_eq!(
                input_caps_have_keyboard(&cap.ev, &cap.key),
                cap.expect_keyboard,
                "capability fixture {} expectation mismatch",
                cap.case
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn describe_sysfs_input_devices_checks_ev_key_and_four_keys() {
        let sandbox = TestSandbox::new("sysfs_describe");
        momoji_test_support::materialize_sysfs_device_tree(&sandbox, "describe_mixed_devices");

        let desc = describe_sysfs_input_devices_from_sysfs(&sandbox.path("sys"));
        assert_eq!(
            desc,
            "event2(NoEvKey,uhid=0,kbd=0), event3(WriterDeck KB,uhid=1,kbd=1), event4(Legacy3Key,uhid=1,kbd=0)"
        );
    }
}
