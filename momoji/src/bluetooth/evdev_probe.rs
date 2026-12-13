use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

pub(crate) fn sysfs_key_cap_has_keyboard(cap: &str) -> bool {
    // KEY_Q (16), KEY_ENTER (28), KEY_A (30)
    sysfs_bitmap_has_bits(cap, &[16, 28, 30])
}

fn input_caps_have_keyboard(ev_cap: &str, key_cap: &str) -> bool {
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
    for idx in 3..24 {
        let dev_path = format!("/dev/input/event{}", idx);
        if !Path::new(&dev_path).exists() {
            continue;
        }
        let base = format!("/sys/class/input/event{}", idx);
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        if !uhid {
            continue;
        }
        let ev_path = format!("{}/device/capabilities/ev", base);
        let ev_cap = fs::read_to_string(&ev_path).unwrap_or_default();
        let cap_path = format!("/sys/class/input/event{}/device/capabilities/key", idx);
        if let Ok(cap) = fs::read_to_string(&cap_path) {
            if input_caps_have_keyboard(&ev_cap, &cap) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn wait_evdev_keyboard(total: Duration, cancel: Option<&AtomicBool>) -> bool {
    let step = Duration::from_millis(300);
    let mut waited = Duration::ZERO;
    loop {
        if has_evdev_keyboard() {
            return true;
        }
        if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            return false;
        }
        if waited >= total {
            return false;
        }
        thread::sleep(step);
        waited += step;
    }
}

pub(crate) fn log_input_devices(tag: &str) {
    let mut items = Vec::new();
    for idx in 0..24 {
        let base = format!("/sys/class/input/event{}", idx);
        if !Path::new(&base).exists() {
            continue;
        }
        let name = fs::read_to_string(format!("{}/device/name", base))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "?".to_string());
        let uhid = fs::read_link(&base)
            .map(|p| p.to_string_lossy().contains("uhid"))
            .unwrap_or(false);
        let key_cap =
            fs::read_to_string(format!("{}/device/capabilities/key", base)).unwrap_or_default();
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
    use super::{input_caps_have_keyboard, sysfs_key_cap_has_keyboard};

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
}
