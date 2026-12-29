use crate::kernel::{BtErrorKind, BtStatusKind};
use std::fs;
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WmtLauncherState {
    None,
    Single(u32),
    Duplicate(Vec<u32>),
}

pub(super) struct WifiOffGuard {
    path: PathBuf,
}

impl Drop for WifiOffGuard {
    fn drop(&mut self) {
        if let Err(e) = fs::write(&self.path, "0\n") {
            eprintln!("[bt-mtk] {} write 0 failed: {}", self.path.display(), e);
        }
    }
}

/// Constructs the Wi-Fi-off guard only after the connsys wake write succeeds.
/// A failed `write 1` must never be followed by `write 0` on a wedged WMT driver.
fn enable_wmt_wifi(path: &Path) -> std::io::Result<WifiOffGuard> {
    fs::write(path, "1\n")?;
    Ok(WifiOffGuard {
        path: path.to_path_buf(),
    })
}

/// Cold-boot WMT chipset initialization matching Nickel's `MTK.cpp` sequence
/// when neither Wi-Fi nor Bluetooth has been powered on since boot.
pub(super) fn ensure_wmt_loaded(
    status: &mut BtStatusKind,
) -> Result<Option<WifiOffGuard>, BtErrorKind> {
    if is_wmt_ready() {
        if let WmtLauncherState::Duplicate(pids) = wmt_launcher_state(Path::new("/proc")) {
            eprintln!(
                "[bt-mtk] WARNING: /dev/stpbt exists with duplicate wmt_launcher processes: {:?}",
                pids
            );
        }
        return Ok(None);
    }
    if let WmtLauncherState::Duplicate(pids) = wmt_launcher_state(Path::new("/proc")) {
        eprintln!(
            "[bt-mtk] WARNING: duplicate wmt_launcher processes before cold start: {:?}; refusing WMT initialization",
            pids
        );
        super::diag::log_wmt_kernel_tail();
        return Err(BtErrorKind::WmtDuplicateProcesses);
    }
    eprintln!("[bt-mtk] /dev/stpbt missing; initializing MTK WMT radio stack...");
    *status = BtStatusKind::InitializingRadio;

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
    match wmt_launcher_state(Path::new("/proc")) {
        WmtLauncherState::None => {
            // Let `sh` exit immediately so PID 1 owns and reaps the detached launcher.
            if let Err(e) = Command::new("sh")
                .args([
                    "-c",
                    "/usr/bin/wmt_launcher -p /lib/firmware </dev/null >/dev/null 2>&1 &",
                ])
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                eprintln!("[bt-mtk] failed to launch detached wmt_launcher: {}", e);
            }
        }
        WmtLauncherState::Single(pid) => {
            eprintln!(
                "[bt-mtk] wmt_launcher already running (pid={}); skipping duplicate spawn",
                pid
            );
        }
        WmtLauncherState::Duplicate(pids) => {
            eprintln!(
                "[bt-mtk] WARNING: duplicate wmt_launcher processes before spawn: {:?}; refusing WMT initialization",
                pids
            );
            super::diag::log_wmt_kernel_tail();
            return Err(BtErrorKind::WmtDuplicateProcesses);
        }
    }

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
    let guard = match enable_wmt_wifi(Path::new("/dev/wmtWifi")) {
        Ok(guard) => guard,
        Err(e) => {
            eprintln!(
                "[bt-mtk] /dev/wmtWifi write 1 failed: {} (skipping write 0 to avoid WMT hang)",
                e
            );
            super::diag::log_wmt_kernel_tail();
            return Err(BtErrorKind::WmtWifiStartFailed);
        }
    };
    thread::sleep(Duration::from_millis(400));

    if is_wmt_ready() {
        Ok(Some(guard))
    } else {
        super::diag::log_wmt_kernel_tail();
        drop(guard);
        Err(BtErrorKind::WmtStpbtStartFailed)
    }
}

fn parse_proc_stat_state(stat: &str) -> Option<char> {
    let close = stat.rfind(')')?;
    stat[close + 1..]
        .trim_start_matches(|c: char| c.is_ascii_whitespace())
        .chars()
        .next()
}

/// Lists live PIDs under `proc_root` whose kernel `comm` matches one of `names`.
/// Missing synthetic `stat` fixtures remain alive; real zombies and dead tasks do not.
fn processes_named(proc_root: &Path, names: &[&str]) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut found: Vec<u32> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let process_dir = proc_root.join(pid.to_string());
            if !fs::read_to_string(process_dir.join("comm"))
                .map(|comm| names.contains(&comm.trim_end()))
                .unwrap_or(false)
            {
                return false;
            }
            fs::read_to_string(process_dir.join("stat"))
                .map(|stat| !matches!(parse_proc_stat_state(&stat), Some('Z' | 'X' | 'x')))
                .unwrap_or(true)
        })
        .collect();
    found.sort_unstable();
    found
}

pub(super) fn wmt_launcher_state(proc_root: &Path) -> WmtLauncherState {
    let pids = processes_named(proc_root, &["wmt_launcher"]);
    match pids.len() {
        0 => WmtLauncherState::None,
        1 => WmtLauncherState::Single(pids[0]),
        _ => WmtLauncherState::Duplicate(pids),
    }
}

/// Gracefully stops stale MTK Bluetooth daemons (`mtkbtd` / `btservice`) with SIGTERM,
/// falling back to SIGKILL after 2s so D-Bus activation can start a clean instance.
/// Both polls are bounded by `deadline` when supplied. Returns false for survivors.
pub(super) fn stop_mtk_processes(
    proc_root: &Path,
    names: &[&str],
    deadline: Option<Instant>,
) -> bool {
    enum WaitResult {
        Exited,
        TimedOut(Vec<u32>),
        DeadlineExceeded(Vec<u32>),
    }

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
    let wait_for_exit = |limit: Duration| {
        let started = Instant::now();
        loop {
            let alive = processes_named(proc_root, names);
            if alive.is_empty() {
                return WaitResult::Exited;
            }
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(started);
            let deadline_remaining = deadline.map(|end| end.saturating_duration_since(now));
            if deadline_remaining == Some(Duration::ZERO) {
                return WaitResult::DeadlineExceeded(alive);
            }
            if elapsed >= limit {
                return WaitResult::TimedOut(alive);
            }
            let mut step = Duration::from_millis(100).min(limit.saturating_sub(elapsed));
            if let Some(remaining) = deadline_remaining {
                step = step.min(remaining);
            }
            thread::sleep(step);
        }
    };

    let initial = processes_named(proc_root, names);
    if initial.is_empty() {
        return true;
    }
    eprintln!("[bt-mtk] Stopping stale MTK processes: {:?}", initial);
    send("-TERM", &initial);
    // [DEFAULT] Two seconds for graceful daemon shutdown, polled every 100 ms.
    let remaining = match wait_for_exit(Duration::from_secs(2)) {
        WaitResult::Exited => return true,
        WaitResult::TimedOut(pids) | WaitResult::DeadlineExceeded(pids) => pids,
    };
    eprintln!(
        "[bt-mtk] Force-killing remaining MTK processes: {:?}",
        remaining
    );
    send("-KILL", &remaining);
    // [DEFAULT] 2.5s covers the kernel's 2000ms WMT_open wait; normal exits take <=100ms.
    match wait_for_exit(Duration::from_millis(2_500)) {
        WaitResult::Exited => true,
        WaitResult::TimedOut(still_alive) => {
            eprintln!(
                "[bt-mtk] WARNING: MTK processes survived SIGKILL (kernel D-state?): {:?}",
                still_alive
            );
            false
        }
        WaitResult::DeadlineExceeded(still_alive) => {
            eprintln!(
                "[bt-mtk] WARNING: deadline expired while waiting for MTK processes to exit after SIGKILL: {:?}",
                still_alive
            );
            false
        }
    }
}

#[cfg(test)]
mod tests;
