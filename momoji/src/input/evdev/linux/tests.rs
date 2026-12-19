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
