use std::fs::File;
use std::io::Read;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod stub;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(not(target_os = "linux"))]
use stub as platform;

pub(in crate::input) use platform::{
    get_abs_range, grab_evdev_device, poll_evdev_readable, probe_caps, read_power_key_pressed,
    stat_evdev_rdev, ungrab_evdev_device,
};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const EV_SYN: usize = 0x00;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const EV_KEY: usize = 0x01;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const EV_ABS: usize = 0x03;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const EV_MAX: usize = 0x1f;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const ABS_MAX: usize = 0x3f;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const KEY_MAX: usize = 0x2ff;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability tests
const ABS_X: usize = 0x00;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability tests
const ABS_Y: usize = 0x01;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability tests
const ABS_MT_POSITION_X: usize = 0x35;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability tests
const ABS_MT_POSITION_Y: usize = 0x36;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability helpers
const KEY_POWER: usize = 116;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by capability helpers
const KEY_SLEEP: usize = 142;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const EV_BITS_LEN: usize = EV_MAX / 8 + 1;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const ABS_BITS_LEN: usize = ABS_MAX / 8 + 1;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const KEY_BITS_LEN: usize = KEY_MAX / 8 + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvdevEvent {
    pub ev_type: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EvdevCaps {
    pub has_touch: bool,
    pub has_power: bool,
    pub has_keyboard: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EvdevPollResult {
    Ready,
    Timeout,
    Hangup(i32),
}

pub fn parse_input_event_16(buf: &[u8; 16]) -> RawEvdevEvent {
    RawEvdevEvent {
        ev_type: u16::from_le_bytes([buf[8], buf[9]]),
        code: u16::from_le_bytes([buf[10], buf[11]]),
        value: i32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
    }
}

pub fn parse_input_event_24(buf: &[u8; 24]) -> RawEvdevEvent {
    RawEvdevEvent {
        ev_type: u16::from_le_bytes([buf[16], buf[17]]),
        code: u16::from_le_bytes([buf[18], buf[19]]),
        value: i32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
    }
}

pub(super) fn read_next_evdev_event(file: &mut File) -> std::io::Result<RawEvdevEvent> {
    if cfg!(target_pointer_width = "32") {
        let mut buf = [0u8; 16];
        file.read_exact(&mut buf)?;
        Ok(parse_input_event_16(&buf))
    } else {
        let mut buf = [0u8; 24];
        file.read_exact(&mut buf)?;
        Ok(parse_input_event_24(&buf))
    }
}

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // kernel UAPI layout parity; fields beyond min/max are padding-accurate
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

// ARMv7 Linux uses the asm-generic ioctl layout: nr/type/size/dir widths are
// 8/8/14/2 bits, with shifts 0/8/16/30 and READ/WRITE directions 2/1.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_NRSHIFT: u32 = 0;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_TYPESHIFT: u32 = 8;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_SIZESHIFT: u32 = 16;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_DIRSHIFT: u32 = 30;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_WRITE: u32 = 1;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const IOC_READ: u32 = 2;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const fn ioc(direction: u32, kind: u8, number: u8, size: usize) -> u32 {
    (direction << IOC_DIRSHIFT)
        | ((kind as u32) << IOC_TYPESHIFT)
        | ((size as u32) << IOC_SIZESHIFT)
        | ((number as u32) << IOC_NRSHIFT)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const fn ev_iocgbits(event_type: usize, size: usize) -> u32 {
    ioc(IOC_READ, b'E', (0x20 + event_type) as u8, size)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const fn ev_iocgabs(axis: u16) -> u32 {
    ioc(
        IOC_READ,
        b'E',
        (0x40 + axis as usize) as u8,
        std::mem::size_of::<InputAbsInfo>(),
    )
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const fn ev_iocgrab() -> u32 {
    ioc(IOC_WRITE, b'E', 0x90, std::mem::size_of::<libc::c_int>())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
const fn ev_iocgkey(size: usize) -> u32 {
    ioc(IOC_READ, b'E', 0x18, size)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
fn bit_is_set(bits: &[u8], bit: usize) -> bool {
    bits.get(bit / 8)
        .map(|byte| byte & (1 << (bit % 8)) != 0)
        .unwrap_or(false)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
fn touch_axes_present(bits: &[u8]) -> bool {
    (bit_is_set(bits, ABS_MT_POSITION_X) && bit_is_set(bits, ABS_MT_POSITION_Y))
        || (bit_is_set(bits, ABS_X) && bit_is_set(bits, ABS_Y))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
fn touch_capability(event_bits: &[u8], abs_bits: &[u8]) -> bool {
    bit_is_set(event_bits, EV_ABS) && touch_axes_present(abs_bits)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
fn keyboard_keys_present(bits: &[u8]) -> bool {
    super::REQUIRED_KEYBOARD_KEYS
        .iter()
        .all(|&key| bit_is_set(bits, key))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // used by Linux wrappers and cross-platform tests
fn power_key_present(bits: &[u8]) -> bool {
    bit_is_set(bits, KEY_POWER) || bit_is_set(bits, KEY_SLEEP)
}

#[cfg(test)]
mod tests {
    use super::super::{KEY_A, KEY_ENTER, KEY_SPACE, KEY_Z, REQUIRED_KEYBOARD_KEYS};
    use super::*;

    fn bitset_with(bits: &[usize]) -> [u8; KEY_BITS_LEN] {
        let mut result = [0u8; KEY_BITS_LEN];
        for bit in bits {
            result[bit / 8] |= 1 << (bit % 8);
        }
        result
    }

    #[test]
    fn capability_bitset_checks_requested_bits() {
        let bits = bitset_with(&[KEY_POWER, KEY_A]);
        assert!(bit_is_set(&bits, KEY_POWER));
        assert!(bit_is_set(&bits, KEY_A));
        assert!(!bit_is_set(&bits, KEY_SLEEP));
        assert!(!bit_is_set(&[], KEY_POWER));
    }

    #[test]
    fn touch_capability_accepts_multitouch_or_single_touch_pair() {
        let mt = bitset_with(&[ABS_MT_POSITION_X, ABS_MT_POSITION_Y]);
        let single = bitset_with(&[ABS_X, ABS_Y]);
        let partial = bitset_with(&[ABS_MT_POSITION_X, ABS_Y]);
        let ev_abs = bitset_with(&[EV_ABS]);
        let no_abs = bitset_with(&[]);
        assert!(touch_capability(&ev_abs, &mt));
        assert!(touch_capability(&ev_abs, &single));
        assert!(!touch_capability(&ev_abs, &partial));
        assert!(!touch_capability(&no_abs, &mt));
    }

    #[test]
    fn keyboard_requires_all_four_keys() {
        assert_eq!(REQUIRED_KEYBOARD_KEYS, [KEY_A, KEY_Z, KEY_SPACE, KEY_ENTER]);
        let all = bitset_with(&REQUIRED_KEYBOARD_KEYS);
        assert!(keyboard_keys_present(&all));
        for missing in REQUIRED_KEYBOARD_KEYS {
            let remaining = REQUIRED_KEYBOARD_KEYS
                .iter()
                .copied()
                .filter(|key| *key != missing)
                .collect::<Vec<_>>();
            assert!(!keyboard_keys_present(&bitset_with(&remaining)));
        }
    }

    #[test]
    fn either_power_key_is_sufficient() {
        assert!(power_key_present(&bitset_with(&[KEY_POWER])));
        assert!(power_key_present(&bitset_with(&[KEY_SLEEP])));
        assert!(!power_key_present(&bitset_with(&[])));
    }

    #[test]
    fn ioctl_encoding_and_absinfo_layout_match_linux_uapi() {
        assert_eq!(std::mem::size_of::<InputAbsInfo>(), 24);
        assert_eq!(std::mem::align_of::<InputAbsInfo>(), 4);
        assert_eq!(ev_iocgbits(EV_SYN, EV_BITS_LEN), 0x8004_4520);
        assert_eq!(ev_iocgbits(EV_ABS, ABS_BITS_LEN), 0x8008_4523);
        assert_eq!(ev_iocgbits(EV_KEY, KEY_BITS_LEN), 0x8060_4521);
        assert_eq!(ev_iocgabs(ABS_MT_POSITION_X as u16), 0x8018_4575);
        assert_eq!(ev_iocgrab(), 0x4004_4590);
        assert_eq!(ev_iocgkey(KEY_BITS_LEN), 0x8060_4518);
    }
}
