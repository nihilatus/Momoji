use super::{
    bit_is_set, ev_iocgabs, ev_iocgbits, ev_iocgkey, ev_iocgrab, keyboard_keys_present,
    power_key_present, touch_capability, EvdevCaps, EvdevPollResult, InputAbsInfo, ABS_BITS_LEN,
    EV_ABS, EV_BITS_LEN, EV_KEY, EV_SYN, KEY_BITS_LEN,
};
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

pub(in crate::input) fn probe_caps(file: &File) -> Option<EvdevCaps> {
    let fd = file.as_raw_fd();
    let mut ev_bits = [0u8; EV_BITS_LEN];
    // SAFETY: fd is borrowed from the live File, and ev_bits is writable for the encoded request size.
    if unsafe {
        libc::ioctl(
            fd,
            ev_iocgbits(EV_SYN as usize, EV_BITS_LEN) as libc::Ioctl,
            ev_bits.as_mut_ptr(),
        )
    } < 0
    {
        return None;
    }

    let mut has_touch = false;
    if bit_is_set(&ev_bits, EV_ABS as usize) {
        let mut abs_bits = [0u8; ABS_BITS_LEN];
        // SAFETY: fd is borrowed from the live File, and abs_bits matches the requested capability buffer.
        if unsafe {
            libc::ioctl(
                fd,
                ev_iocgbits(EV_ABS as usize, ABS_BITS_LEN) as libc::Ioctl,
                abs_bits.as_mut_ptr(),
            )
        } >= 0
        {
            has_touch = touch_capability(&ev_bits, &abs_bits);
        }
    }

    let mut has_power = false;
    let mut has_keyboard = false;
    if bit_is_set(&ev_bits, EV_KEY as usize) {
        let mut key_bits = [0u8; KEY_BITS_LEN];
        // SAFETY: fd is borrowed from the live File, and key_bits matches the requested capability buffer.
        if unsafe {
            libc::ioctl(
                fd,
                ev_iocgbits(EV_KEY as usize, KEY_BITS_LEN) as libc::Ioctl,
                key_bits.as_mut_ptr(),
            )
        } >= 0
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

pub(in crate::input) fn get_abs_range(file: &File, axis: u16) -> Option<(i32, i32)> {
    let mut abs = InputAbsInfo::default();
    // SAFETY: fd is borrowed from the live File, and abs has the input_absinfo UAPI layout and size.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            ev_iocgabs(axis) as libc::Ioctl,
            &mut abs as *mut InputAbsInfo,
        )
    } < 0
    {
        return None;
    }
    Some((abs.minimum, abs.maximum))
}

pub(in crate::input) fn stat_evdev_rdev(path: &Path) -> Option<(u32, u32)> {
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

pub(in crate::input) fn grab_evdev_device(file: &File, path: &Path, name: &str) -> bool {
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

pub(in crate::input) fn ungrab_evdev_device(file: &File) {
    let _ = evdev_grab(file.as_fd(), 0);
}

pub(in crate::input) fn poll_evdev_readable(file: &File, timeout_ms: i32) -> EvdevPollResult {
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

pub(in crate::input) fn read_power_key_pressed(file: &File) -> Option<bool> {
    let mut key_state = [0u8; KEY_BITS_LEN];
    // SAFETY: fd is borrowed from the live File, and key_state matches the EVIOCGKEY buffer size.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            ev_iocgkey(KEY_BITS_LEN) as libc::Ioctl,
            key_state.as_mut_ptr(),
        )
    } < 0
    {
        return None;
    }
    Some(power_key_present(&key_state))
}

fn evdev_grab(fd: BorrowedFd<'_>, grab: libc::c_int) -> libc::c_int {
    // SAFETY: `fd` is borrowed from a live `File`; `EVIOCGRAB` takes a 0/1 scalar as its ioctl argument.
    unsafe {
        libc::ioctl(
            fd.as_raw_fd(),
            ev_iocgrab() as libc::Ioctl,
            grab as libc::c_ulong,
        )
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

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
