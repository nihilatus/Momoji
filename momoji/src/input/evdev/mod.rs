use std::fs::File;
use std::io::Read;

mod linux;

pub(in crate::input) use linux::{
    get_abs_range, grab_evdev_device, poll_evdev_readable, probe_caps, read_power_key_pressed,
    stat_evdev_rdev, ungrab_evdev_device,
};

use super::{
    ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_X, ABS_Y, EV_ABS, EV_KEY, EV_SYN, KEY_POWER,
    KEY_SLEEP,
};

mod linux_abi {
    use super::{ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_X, ABS_Y, EV_ABS, KEY_POWER, KEY_SLEEP};
    const EV_MAX: usize = 0x1f;
    const ABS_MAX: usize = 0x3f;
    const KEY_MAX: usize = 0x2ff;
    pub(super) const EV_BITS_LEN: usize = EV_MAX / 8 + 1;
    pub(super) const ABS_BITS_LEN: usize = ABS_MAX / 8 + 1;
    pub(super) const KEY_BITS_LEN: usize = KEY_MAX / 8 + 1;

    #[repr(C)]
    #[derive(Default)]
    #[allow(dead_code)] // kernel UAPI layout parity; fields beyond min/max are padding-accurate
    pub(super) struct InputAbsInfo {
        pub(super) value: i32,
        pub(super) minimum: i32,
        pub(super) maximum: i32,
        pub(super) fuzz: i32,
        pub(super) flat: i32,
        pub(super) resolution: i32,
    }

    // ARMv7 Linux uses the asm-generic ioctl layout: nr/type/size/dir widths are
    // 8/8/14/2 bits, with shifts 0/8/16/30 and READ/WRITE directions 2/1.
    const IOC_NRSHIFT: u32 = 0;
    const IOC_TYPESHIFT: u32 = 8;
    const IOC_SIZESHIFT: u32 = 16;
    const IOC_DIRSHIFT: u32 = 30;
    const IOC_WRITE: u32 = 1;
    const IOC_READ: u32 = 2;

    const fn ioc(direction: u32, kind: u8, number: u8, size: usize) -> u32 {
        (direction << IOC_DIRSHIFT)
            | ((kind as u32) << IOC_TYPESHIFT)
            | ((size as u32) << IOC_SIZESHIFT)
            | ((number as u32) << IOC_NRSHIFT)
    }

    pub(super) const fn ev_iocgbits(event_type: usize, size: usize) -> u32 {
        ioc(IOC_READ, b'E', (0x20 + event_type) as u8, size)
    }

    pub(super) const fn ev_iocgabs(axis: u16) -> u32 {
        ioc(
            IOC_READ,
            b'E',
            (0x40 + axis as usize) as u8,
            std::mem::size_of::<InputAbsInfo>(),
        )
    }

    pub(super) const fn ev_iocgrab() -> u32 {
        ioc(IOC_WRITE, b'E', 0x90, std::mem::size_of::<libc::c_int>())
    }

    pub(super) const fn ev_iocgkey(size: usize) -> u32 {
        ioc(IOC_READ, b'E', 0x18, size)
    }

    pub(super) fn bit_is_set(bits: &[u8], bit: usize) -> bool {
        bits.get(bit / 8)
            .map(|byte| byte & (1 << (bit % 8)) != 0)
            .unwrap_or(false)
    }

    fn touch_axes_present(bits: &[u8]) -> bool {
        (bit_is_set(bits, ABS_MT_POSITION_X as usize)
            && bit_is_set(bits, ABS_MT_POSITION_Y as usize))
            || (bit_is_set(bits, ABS_X as usize) && bit_is_set(bits, ABS_Y as usize))
    }

    pub(super) fn touch_capability(event_bits: &[u8], abs_bits: &[u8]) -> bool {
        bit_is_set(event_bits, EV_ABS as usize) && touch_axes_present(abs_bits)
    }

    pub(super) fn keyboard_keys_present(bits: &[u8]) -> bool {
        super::super::REQUIRED_KEYBOARD_KEYS
            .iter()
            .all(|&key| bit_is_set(bits, key))
    }

    pub(super) fn power_key_present(bits: &[u8]) -> bool {
        bit_is_set(bits, KEY_POWER as usize) || bit_is_set(bits, KEY_SLEEP as usize)
    }
}

use linux_abi::{
    bit_is_set, ev_iocgabs, ev_iocgbits, ev_iocgkey, ev_iocgrab, keyboard_keys_present,
    power_key_present, touch_capability, InputAbsInfo, ABS_BITS_LEN, EV_BITS_LEN, KEY_BITS_LEN,
};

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

#[cfg(test)]
mod tests;
