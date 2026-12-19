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
    let bits = bitset_with(&[KEY_POWER as usize, KEY_A]);
    assert!(bit_is_set(&bits, KEY_POWER as usize));
    assert!(bit_is_set(&bits, KEY_A));
    assert!(!bit_is_set(&bits, KEY_SLEEP as usize));
    assert!(!bit_is_set(&[], KEY_POWER as usize));
}

#[test]
fn touch_capability_accepts_multitouch_or_single_touch_pair() {
    let mt = bitset_with(&[ABS_MT_POSITION_X as usize, ABS_MT_POSITION_Y as usize]);
    let single = bitset_with(&[ABS_X as usize, ABS_Y as usize]);
    let partial = bitset_with(&[ABS_MT_POSITION_X as usize, ABS_Y as usize]);
    let ev_abs = bitset_with(&[EV_ABS as usize]);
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
    assert!(power_key_present(&bitset_with(&[KEY_POWER as usize])));
    assert!(power_key_present(&bitset_with(&[KEY_SLEEP as usize])));
    assert!(!power_key_present(&bitset_with(&[])));
}

#[test]
fn ioctl_encoding_and_absinfo_layout_match_linux_uapi() {
    assert_eq!(std::mem::size_of::<InputAbsInfo>(), 24);
    assert_eq!(std::mem::align_of::<InputAbsInfo>(), 4);
    assert_eq!(ev_iocgbits(EV_SYN as usize, EV_BITS_LEN), 0x8004_4520);
    assert_eq!(ev_iocgbits(EV_ABS as usize, ABS_BITS_LEN), 0x8008_4523);
    assert_eq!(ev_iocgbits(EV_KEY as usize, KEY_BITS_LEN), 0x8060_4521);
    assert_eq!(ev_iocgabs(ABS_MT_POSITION_X), 0x8018_4575);
    assert_eq!(ev_iocgrab(), 0x4004_4590);
    assert_eq!(ev_iocgkey(KEY_BITS_LEN), 0x8060_4518);
}
