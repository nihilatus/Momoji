use std::fs;
use std::path::Path;

pub(super) fn read_sysfs_int(path: &Path) -> Option<i32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i32>().ok()
}

pub(super) fn read_sysfs_i64(path: &Path) -> Option<i64> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i64>().ok()
}

pub(super) fn write_sysfs_int(path: &Path, val: i32) -> std::io::Result<()> {
    fs::write(path, format!("{}\n", val))
}

/// Puts the Kobo into Linux Suspend-to-RAM ("mem"). Blocks until woken by power button / hardware IRQ.
/// Retries briefly if the kernel temporarily rejects suspend (e.g. EBUSY while EPDC/Wi-Fi settles).
pub fn suspend_to_ram() -> std::io::Result<()> {
    let ext_path = Path::new("/sys/power/state-extended");
    let has_ext = ext_path.exists();
    if has_ext {
        let _ = fs::write(ext_path, "1\n");
    }
    let mut last_err = None;
    for attempt in 0..3 {
        match fs::write("/sys/power/state", "mem\n") {
            Ok(()) => {
                if has_ext {
                    let _ = fs::write(ext_path, "0\n");
                }
                return Ok(());
            }
            Err(e) => {
                eprintln!(
                    "[sleep] /sys/power/state attempt {} failed: {}",
                    attempt + 1,
                    e
                );
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
            }
        }
    }
    if has_ext {
        let _ = fs::write(ext_path, "0\n");
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("suspend failed")))
}
