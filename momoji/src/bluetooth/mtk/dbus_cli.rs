use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const MTK_DBUS_DEST: &str = "com.kobo.mtk.bluedroid";
pub(super) const ADAPTER_PATH: &str = "/org/bluez/hci0";
const DEFAULT_REPLY_TIMEOUT_MS: u32 = 3_000;

pub(super) fn dbus_call(
    object_path: &str,
    method: &str,
    extra_args: &[&str],
) -> Result<String, String> {
    dbus_call_timeout(
        object_path,
        method,
        extra_args,
        Some(DEFAULT_REPLY_TIMEOUT_MS),
    )
}

pub(super) fn dbus_call_timeout(
    object_path: &str,
    method: &str,
    extra_args: &[&str],
    timeout_ms: Option<u32>,
) -> Result<String, String> {
    dbus_call_cancellable(
        object_path,
        method,
        extra_args,
        timeout_ms.unwrap_or(DEFAULT_REPLY_TIMEOUT_MS),
        None,
    )
}

/// Spawns `dbus-send` for slow calls (`Pair`/`Connect`) with a hard wall-clock deadline,
/// cooperative cancellation via `cancel`, and background pipe draining so large replies
/// can never deadlock on a full pipe buffer.
pub(super) fn dbus_call_cancellable(
    object_path: &str,
    method: &str,
    extra_args: &[&str],
    timeout_ms: u32,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    dbus_call_cancellable_until(object_path, method, extra_args, timeout_ms, cancel, None)
        .and_then(|result| result.ok_or_else(|| "D-Bus call stopped early".to_string()))
}

/// Like `dbus_call_cancellable`, but allows a caller to stop waiting for the client process
/// when an independently observed condition makes the method reply unnecessary.
pub(super) fn dbus_call_cancellable_until(
    object_path: &str,
    method: &str,
    extra_args: &[&str],
    timeout_ms: u32,
    cancel: Option<&AtomicBool>,
    mut stop_waiting: Option<&mut dyn FnMut() -> bool>,
) -> Result<Option<String>, String> {
    let mut cmd = Command::new("dbus-send");
    cmd.arg("--system")
        .arg("--print-reply")
        .arg(format!("--reply-timeout={}", timeout_ms))
        .arg(format!("--dest={}", MTK_DBUS_DEST))
        .arg(object_path)
        .arg(method)
        .args(extra_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("dbus-send 実行失敗: {}", e))?;
    let mut stdout_reader = child.stdout.take().map(|mut out| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        })
    });
    let mut stderr_reader = child.stderr.take().map(|mut err| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            buf
        })
    });
    let grace_ms = u64::from(timeout_ms).clamp(400, 2_000);
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms) + grace_ms);
    let mut next_early_check = Instant::now() + Duration::from_millis(1_800);

    let status = loop {
        if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_reader.take() {
                let _ = h.join();
            }
            if let Some(h) = stderr_reader.take() {
                let _ = h.join();
            }
            return Err("キャンセルされました".to_string());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= next_early_check {
                    if stop_waiting.as_mut().map(|check| check()).unwrap_or(false) {
                        let _ = child.kill();
                        let _ = child.wait();
                        if let Some(h) = stdout_reader.take() {
                            let _ = h.join();
                        }
                        if let Some(h) = stderr_reader.take() {
                            let _ = h.join();
                        }
                        return Ok(None);
                    }
                    next_early_check = Instant::now() + Duration::from_millis(1_800);
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_reader.take() {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_reader.take() {
                        let _ = h.join();
                    }
                    return Err("タイムアウト".to_string());
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stdout_reader.take() {
                    let _ = h.join();
                }
                if let Some(h) = stderr_reader.take() {
                    let _ = h.join();
                }
                return Err(format!("dbus-send 待機失敗: {}", e));
            }
        }
    };

    let stdout_bytes = stdout_reader
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_reader
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout_buf = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr_buf = String::from_utf8_lossy(&stderr_bytes).into_owned();

    if status.success() {
        Ok(Some(stdout_buf))
    } else {
        let err = stderr_buf.trim().to_string();
        Err(if err.is_empty() {
            format!("D-Bus error ({:?})", status.code())
        } else {
            err
        })
    }
}

/// Checks whether `com.kobo.mtk.bluedroid` is already running without triggering D-Bus
/// activation (avoids accidentally starting `mtkbtd` during read-only status checks).
pub(super) fn is_mtk_bus_running_bounded(timeout_ms: u32, cancel: Option<&AtomicBool>) -> bool {
    if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
        return false;
    }
    let name_arg = format!("string:{}", MTK_DBUS_DEST);
    let timeout_arg = format!("--reply-timeout={}", timeout_ms);
    let mut cmd = Command::new("dbus-send");
    cmd.args([
        "--system",
        "--print-reply",
        &timeout_arg,
        "--type=method_call",
        "--dest=org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus.NameHasOwner",
        &name_arg,
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let mut stdout_reader = child.stdout.take().map(|mut out| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        })
    });
    let grace_ms = u64::from(timeout_ms).clamp(400, 2_000);
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms) + grace_ms);

    let status = loop {
        if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) || Instant::now() >= deadline
        {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_reader.take() {
                let _ = h.join();
            }
            return false;
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stdout_reader.take() {
                    let _ = h.join();
                }
                return false;
            }
        }
    };

    let stdout_bytes = stdout_reader
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    status.success() && String::from_utf8_lossy(&stdout_bytes).contains("boolean true")
}
