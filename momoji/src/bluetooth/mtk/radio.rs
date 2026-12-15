use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Bluedroid's persistent state directory created on first Bluetooth use under Nickel.
pub(super) const MTK_STATE_DIR: &str = "/data/misc/bluedroid";
/// Vendor daemon and its helper process (the helper can outlive a crashed mtkbtd and leave
/// BluedroidManager1.On returning success while Adapter1.Powered stays false).
pub(super) const MTK_PROCESSES: [&str; 2] = ["mtkbtd", "btservice"];

pub(super) fn is_wmt_ready() -> bool {
    Path::new("/dev/stpbt").exists()
}

/// Cold-boot WMT chipset initialization matching Nickel's `MTK.cpp` sequence
/// when neither Wi-Fi nor Bluetooth has been powered on since boot.
pub(super) fn ensure_wmt_loaded(status_text: &mut String) -> Result<(), String> {
    if is_wmt_ready() {
        return Ok(());
    }
    eprintln!("[bt-mtk] /dev/stpbt missing; initializing MTK WMT radio stack...");
    *status_text = "MTK 無線チップを初期化中...".to_string();

    // Find wmt_drv.ko under /drivers/*/mt66xx/wmt_drv.ko
    if let Ok(entries) = fs::read_dir("/drivers") {
        for entry in entries.flatten() {
            let ko = entry.path().join("mt66xx/wmt_drv.ko");
            if ko.exists() {
                let _ = Command::new("insmod").arg(&ko).status();
                break;
            }
        }
    }
    let _ = Command::new("/usr/bin/wmt_loader").status();
    let _ = Command::new("/usr/bin/wmt_launcher")
        .args(["-p", "/lib/firmware"])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    for _ in 0..20 {
        if is_wmt_ready() {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }

    // WMT power-on handshake (briefly wakes connsys, then Wi-Fi function is turned off)
    let _ = fs::write("/proc/driver/wmt_dbg", "0xDB9DB9\n");
    let _ = fs::write("/proc/driver/wmt_dbg", "7 9 0\n");
    thread::sleep(Duration::from_millis(800));
    let _ = fs::write("/proc/driver/wmt_dbg", "0xDB9DB9\n");
    let _ = fs::write("/proc/driver/wmt_dbg", "7 9 1\n");
    let _ = fs::write("/dev/wmtWifi", "1\n");
    thread::sleep(Duration::from_millis(400));

    if is_wmt_ready() {
        Ok(())
    } else {
        let _ = fs::write("/dev/wmtWifi", "0\n");
        Err("WMT ドライバ (/dev/stpbt) を起動できません".to_string())
    }
}

/// Lists PIDs under `proc_root` whose kernel `comm` matches one of `names`.
fn processes_named(proc_root: &Path, names: &[&str]) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut found: Vec<u32> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            fs::read_to_string(proc_root.join(pid.to_string()).join("comm"))
                .map(|comm| names.contains(&comm.trim_end()))
                .unwrap_or(false)
        })
        .collect();
    found.sort_unstable();
    found
}

/// Gracefully stops stale MTK Bluetooth daemons (`mtkbtd` / `btservice`) with SIGTERM,
/// falling back to SIGKILL after 2s so D-Bus activation can start a clean instance.
pub(super) fn stop_mtk_processes(proc_root: &Path, names: &[&str]) {
    let send = |sig: &str, pids: &[u32]| {
        if pids.is_empty() {
            return;
        }
        let mut cmd = Command::new("kill");
        cmd.arg(sig)
            .args(pids.iter().map(u32::to_string))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = cmd.status();
    };
    let initial = processes_named(proc_root, names);
    if initial.is_empty() {
        return;
    }
    eprintln!("[bt-mtk] Stopping stale MTK processes: {:?}", initial);
    send("-TERM", &initial);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        if processes_named(proc_root, names).is_empty() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let remaining = processes_named(proc_root, names);
    if !remaining.is_empty() {
        eprintln!(
            "[bt-mtk] Force-killing remaining MTK processes: {:?}",
            remaining
        );
        send("-KILL", &remaining);
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_named_matches_only_numeric_mtk_daemons() {
        let root = std::env::temp_dir().join(format!("momoji-mtk-procs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (entry, comm) in [
            ("4101", "mtkbtd\n"),
            ("4102", "btservice\n"),
            ("4103", "nickel\n"),
            ("self", "mtkbtd\n"),
        ] {
            let dir = root.join(entry);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("comm"), comm).unwrap();
        }
        assert_eq!(processes_named(&root, &MTK_PROCESSES), vec![4101, 4102]);
        let _ = fs::remove_dir_all(&root);
    }
}
