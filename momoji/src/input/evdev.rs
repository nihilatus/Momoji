#[cfg(target_os = "linux")]
use std::ffi::CString;
use std::fs::File;
use std::io::Read;
#[cfg(target_os = "linux")]
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const EV_SYN: usize = 0x00;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const EV_KEY: usize = 0x01;
#[cfg(any(target_os = "linux", test))]
const EV_ABS: usize = 0x03;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const EV_MAX: usize = 0x1f;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const ABS_MAX: usize = 0x3f;
#[cfg(any(target_os = "linux", test))]
const KEY_MAX: usize = 0x2ff;

#[cfg(any(target_os = "linux", test))]
const ABS_X: usize = 0x00;
#[cfg(any(target_os = "linux", test))]
const ABS_Y: usize = 0x01;
#[cfg(any(target_os = "linux", test))]
const ABS_MT_POSITION_X: usize = 0x35;
#[cfg(any(target_os = "linux", test))]
const ABS_MT_POSITION_Y: usize = 0x36;

#[cfg(any(target_os = "linux", test))]
const KEY_POWER: usize = 116;
#[cfg(any(target_os = "linux", test))]
const KEY_SLEEP: usize = 142;

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const EV_BITS_LEN: usize = EV_MAX / 8 + 1;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const ABS_BITS_LEN: usize = ABS_MAX / 8 + 1;
#[cfg(any(target_os = "linux", test))]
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

#[cfg(target_os = "linux")]
pub(super) fn probe_caps(file: &File) -> Option<EvdevCaps> {
    let fd = file.as_raw_fd();
    let mut ev_bits = [0u8; EV_BITS_LEN];
    // SAFETY: fd is borrowed from the live File, and ev_bits is writable for the encoded request size.
    if unsafe { libc::ioctl(fd, ev_iocgbits(EV_SYN, EV_BITS_LEN), ev_bits.as_mut_ptr()) } < 0 {
        return None;
    }

    let mut has_touch = false;
    if bit_is_set(&ev_bits, EV_ABS) {
        let mut abs_bits = [0u8; ABS_BITS_LEN];
        // SAFETY: fd is borrowed from the live File, and abs_bits matches the requested capability buffer.
        if unsafe { libc::ioctl(fd, ev_iocgbits(EV_ABS, ABS_BITS_LEN), abs_bits.as_mut_ptr()) } >= 0
        {
            has_touch = touch_capability(&ev_bits, &abs_bits);
        }
    }

    let mut has_power = false;
    let mut has_keyboard = false;
    if bit_is_set(&ev_bits, EV_KEY) {
        let mut key_bits = [0u8; KEY_BITS_LEN];
        // SAFETY: fd is borrowed from the live File, and key_bits matches the requested capability buffer.
        if unsafe { libc::ioctl(fd, ev_iocgbits(EV_KEY, KEY_BITS_LEN), key_bits.as_mut_ptr()) } >= 0
        {
            has_power = power_key_present(&key_bits);
            has_keyboard = keyboard_keys_present(&key_bits);
        }
    }

    Some(EvdevCaps {
        has_touch,
        has_power,
        has_keyboard,
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn probe_caps(_file: &File) -> Option<EvdevCaps> {
    None
}

#[cfg(target_os = "linux")]
pub(super) fn get_abs_range(file: &File, axis: u16) -> Option<(i32, i32)> {
    let mut abs = InputAbsInfo::default();
    // SAFETY: fd is borrowed from the live File, and abs has the input_absinfo UAPI layout and size.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            ev_iocgabs(axis),
            &mut abs as *mut InputAbsInfo,
        )
    } < 0
    {
        return None;
    }
    Some((abs.minimum, abs.maximum))
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn get_abs_range(_file: &File, axis: u16) -> Option<(i32, i32)> {
    Some((0, if axis == 53 || axis == 0 { 1071 } else { 1447 }))
}

#[cfg(not(unix))]
pub(super) fn get_abs_range(_file: &File, _axis: u16) -> Option<(i32, i32)> {
    None
}

#[cfg(target_os = "linux")]
pub(super) fn stat_evdev_rdev(path: &Path) -> Option<(u32, u32)> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: c_path is NUL-terminated and stat points to writable storage for libc::stat.
    if unsafe { libc::stat(c_path.as_ptr(), stat.as_mut_ptr()) } < 0 {
        return None;
    }

    // SAFETY: stat() returned success and initialized the complete libc::stat structure.
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFCHR {
        return None;
    }
    Some((
        libc::major(stat.st_rdev) as u32,
        libc::minor(stat.st_rdev) as u32,
    ))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn stat_evdev_rdev(_path: &Path) -> Option<(u32, u32)> {
    None
}

#[cfg(target_os = "linux")]
pub(super) fn grab_evdev_device(file: &File, path: &Path, name: &str) -> bool {
    let fd = file.as_fd();
    let rc = evdev_grab(fd, 1);
    if rc == 0 {
        eprintln!(
            "[input] Exclusive EVIOCGRAB acquired on {} ({})",
            path.display(),
            name
        );
        return true;
    }
    let err = std::io::Error::last_os_error();
    // On fast hotplug replacement, the previous reader may still be releasing its fd; retry once on EBUSY.
    if err.raw_os_error() == Some(libc::EBUSY) {
        thread::sleep(Duration::from_millis(100));
        if evdev_grab(fd, 1) == 0 {
            eprintln!(
                "[input] Exclusive EVIOCGRAB acquired on retry for {} ({})",
                path.display(),
                name
            );
            return true;
        }
    }
    let final_err = std::io::Error::last_os_error();
    eprintln!(
        "[input] Warning: EVIOCGRAB failed (rc={}, err={:?}) on {} ({})",
        rc,
        final_err.raw_os_error(),
        path.display(),
        name
    );
    false
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn grab_evdev_device(_file: &File, path: &Path, name: &str) -> bool {
    eprintln!(
        "[input] Exclusive EVIOCGRAB acquired on {} ({})",
        path.display(),
        name
    );
    true
}

#[cfg(not(unix))]
pub(super) fn grab_evdev_device(_file: &File, _path: &Path, _name: &str) -> bool {
    false
}

#[cfg(target_os = "linux")]
pub(super) fn ungrab_evdev_device(file: &File) {
    let _ = evdev_grab(file.as_fd(), 0);
}

#[cfg(not(target_os = "linux"))]
pub(super) fn ungrab_evdev_device(_file: &File) {}

#[cfg(target_os = "linux")]
pub(super) fn poll_evdev_readable(file: &File, timeout_ms: i32) -> EvdevPollResult {
    let mut poll_fd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll_fd is a valid one-element pollfd array and its fd is borrowed from the live File.
    let rc = unsafe { libc::poll(&mut poll_fd, 1, timeout_ms) };
    let errno = (rc < 0).then(|| std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    map_poll_result(rc, poll_fd.revents, errno)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn poll_evdev_readable(_file: &File, _timeout_ms: i32) -> EvdevPollResult {
    EvdevPollResult::Ready
}

#[cfg(target_os = "linux")]
pub(super) fn read_power_key_pressed(file: &File) -> Option<bool> {
    let mut key_state = [0u8; KEY_BITS_LEN];
    // SAFETY: fd is borrowed from the live File, and key_state matches the EVIOCGKEY buffer size.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            ev_iocgkey(KEY_BITS_LEN),
            key_state.as_mut_ptr(),
        )
    } < 0
    {
        return None;
    }
    Some(power_key_present(&key_state))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn read_power_key_pressed(_file: &File) -> Option<bool> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn bit_is_set(bits: &[u8], bit: usize) -> bool {
    bits.get(bit / 8)
        .map(|byte| byte & (1 << (bit % 8)) != 0)
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Default)]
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
#[cfg(target_os = "linux")]
const IOC_NRSHIFT: u32 = 0;
#[cfg(target_os = "linux")]
const IOC_TYPESHIFT: u32 = 8;
#[cfg(target_os = "linux")]
const IOC_SIZESHIFT: u32 = 16;
#[cfg(target_os = "linux")]
const IOC_DIRSHIFT: u32 = 30;
#[cfg(target_os = "linux")]
const IOC_WRITE: u32 = 1;
#[cfg(target_os = "linux")]
const IOC_READ: u32 = 2;

#[cfg(target_os = "linux")]
const fn ioc(direction: u32, kind: u8, number: u8, size: usize) -> libc::Ioctl {
    ((direction << IOC_DIRSHIFT)
        | ((kind as u32) << IOC_TYPESHIFT)
        | ((size as u32) << IOC_SIZESHIFT)
        | ((number as u32) << IOC_NRSHIFT)) as libc::Ioctl
}

#[cfg(target_os = "linux")]
const fn ev_iocgbits(event_type: usize, size: usize) -> libc::Ioctl {
    ioc(IOC_READ, b'E', (0x20 + event_type) as u8, size)
}

#[cfg(target_os = "linux")]
const fn ev_iocgabs(axis: u16) -> libc::Ioctl {
    ioc(
        IOC_READ,
        b'E',
        (0x40 + axis as usize) as u8,
        std::mem::size_of::<InputAbsInfo>(),
    )
}

#[cfg(target_os = "linux")]
const fn ev_iocgrab() -> libc::Ioctl {
    ioc(IOC_WRITE, b'E', 0x90, std::mem::size_of::<libc::c_int>())
}

#[cfg(target_os = "linux")]
const fn ev_iocgkey(size: usize) -> libc::Ioctl {
    ioc(IOC_READ, b'E', 0x18, size)
}

#[cfg(target_os = "linux")]
fn evdev_grab(fd: BorrowedFd<'_>, grab: libc::c_int) -> libc::c_int {
    // SAFETY: `fd` is borrowed from a live `File`; `EVIOCGRAB` takes a 0/1 scalar as its ioctl argument.
    unsafe { libc::ioctl(fd.as_raw_fd(), ev_iocgrab(), grab as libc::c_ulong) }
}

#[cfg(target_os = "linux")]
fn map_poll_result(rc: libc::c_int, revents: libc::c_short, errno: Option<i32>) -> EvdevPollResult {
    if rc < 0 {
        return if errno == Some(libc::EINTR) {
            EvdevPollResult::Timeout
        } else {
            EvdevPollResult::Hangup(revents as i32)
        };
    }
    if rc == 0 {
        return EvdevPollResult::Timeout;
    }
    if revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return EvdevPollResult::Hangup(revents as i32);
    }
    if revents & libc::POLLIN != 0 {
        EvdevPollResult::Ready
    } else {
        EvdevPollResult::Timeout
    }
}

#[cfg(any(target_os = "linux", test))]
fn touch_axes_present(bits: &[u8]) -> bool {
    (bit_is_set(bits, ABS_MT_POSITION_X) && bit_is_set(bits, ABS_MT_POSITION_Y))
        || (bit_is_set(bits, ABS_X) && bit_is_set(bits, ABS_Y))
}

#[cfg(any(target_os = "linux", test))]
fn touch_capability(event_bits: &[u8], abs_bits: &[u8]) -> bool {
    bit_is_set(event_bits, EV_ABS) && touch_axes_present(abs_bits)
}

#[cfg(any(target_os = "linux", test))]
fn keyboard_keys_present(bits: &[u8]) -> bool {
    super::REQUIRED_KEYBOARD_KEYS
        .iter()
        .all(|&key| bit_is_set(bits, key))
}

#[cfg(any(target_os = "linux", test))]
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

    #[cfg(target_os = "linux")]
    #[test]
    fn poll_result_maps_timeout_ready_and_error_priority() {
        assert_eq!(map_poll_result(0, 0, None), EvdevPollResult::Timeout);
        assert_eq!(
            map_poll_result(1, libc::POLLIN, None),
            EvdevPollResult::Ready
        );
        assert_eq!(
            map_poll_result(1, libc::POLLERR | libc::POLLIN, None),
            EvdevPollResult::Hangup((libc::POLLERR | libc::POLLIN) as i32)
        );
        assert_eq!(
            map_poll_result(-1, 0, Some(libc::EINTR)),
            EvdevPollResult::Timeout
        );
        assert_eq!(
            map_poll_result(1, libc::POLLNVAL, None),
            EvdevPollResult::Hangup(libc::POLLNVAL as i32)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ioctl_encoding_and_absinfo_layout_match_linux_uapi() {
        assert_eq!(std::mem::size_of::<InputAbsInfo>(), 24);
        assert_eq!(std::mem::align_of::<InputAbsInfo>(), 4);
        assert_eq!(ev_iocgbits(EV_SYN, EV_BITS_LEN) as u32, 0x8004_4520);
        assert_eq!(ev_iocgbits(EV_ABS, ABS_BITS_LEN) as u32, 0x8008_4523);
        assert_eq!(ev_iocgbits(EV_KEY, KEY_BITS_LEN) as u32, 0x8060_4521);
        assert_eq!(ev_iocgabs(ABS_MT_POSITION_X as u16) as u32, 0x8018_4575);
        assert_eq!(ev_iocgrab() as u32, 0x4004_4590);
        assert_eq!(ev_iocgkey(KEY_BITS_LEN) as u32, 0x8060_4518);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_rdev_rejects_missing_paths_and_regular_files() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let path = std::env::temp_dir().join(format!(
            "momoji-evdev-stat-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert_eq!(stat_evdev_rdev(&path), None);
        std::fs::write(&path, b"not a device").unwrap();
        assert_eq!(stat_evdev_rdev(&path), None);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn poll_pipe_reports_timeout_ready_and_hangup() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;

        let (reader, mut writer) = UnixStream::pair().unwrap();
        let reader = File::from(std::os::fd::OwnedFd::from(reader));
        assert_eq!(poll_evdev_readable(&reader, 0), EvdevPollResult::Timeout);
        writer.write_all(b"x").unwrap();
        assert_eq!(poll_evdev_readable(&reader, 0), EvdevPollResult::Ready);
        drop(writer);
        assert!(matches!(
            poll_evdev_readable(&reader, 0),
            EvdevPollResult::Hangup(_)
        ));
    }
}
