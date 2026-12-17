use super::parser::is_auth_failure;
use std::fmt;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const MTK_DBUS_DEST: &str = "com.kobo.mtk.bluedroid";
pub(super) const ADAPTER_PATH: &str = "/org/bluez/hci0";
const DEFAULT_REPLY_TIMEOUT_MS: u32 = 3_000;

/// Typed error for a `dbus-send` subprocess call, replacing control flow that
/// previously pattern-matched on the (possibly truncated) error string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DbusError {
    Cancelled,
    /// `None` for a local deadline/budget expiry before spawning or while
    /// waiting; `Some(raw)` keeps the complete D-Bus stderr (`NoReply` /
    /// `timed out`) classified from the subprocess output.
    Timeout(Option<String>),
    /// Holds the complete, untruncated D-Bus stderr for diagnostics.
    UnknownObject(String),
    AlreadyConnected,
    AlreadyExists,
    /// Authentication / bond-mismatch failure. Holds the complete, untruncated
    /// stderr so callers can classify it before any `short_err` truncation.
    AuthFailed(String),
    /// Spawn/wait failure or any other D-Bus stderr.
    Other(String),
}

impl DbusError {
    /// User-facing wording for outward boundaries only. Diagnostic logging
    /// uses `Display` instead so local timeouts and raw D-Bus failures stay
    /// distinguishable on device.
    pub(super) fn to_user_message(&self) -> String {
        match self {
            DbusError::Cancelled => "キャンセルされました".to_string(),
            DbusError::Timeout(_) => "タイムアウト".to_string(),
            DbusError::UnknownObject(raw) | DbusError::AuthFailed(raw) | DbusError::Other(raw) => {
                raw.clone()
            }
            DbusError::AlreadyConnected => "AlreadyConnected".to_string(),
            DbusError::AlreadyExists => "AlreadyExists".to_string(),
        }
    }
}

impl fmt::Display for DbusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbusError::Cancelled => f.write_str("cancelled"),
            DbusError::Timeout(Some(raw)) => f.write_str(raw),
            DbusError::Timeout(None) => f.write_str("timeout (local deadline)"),
            DbusError::UnknownObject(raw) | DbusError::AuthFailed(raw) | DbusError::Other(raw) => {
                f.write_str(raw)
            }
            DbusError::AlreadyConnected => f.write_str("AlreadyConnected"),
            DbusError::AlreadyExists => f.write_str("AlreadyExists"),
        }
    }
}

/// Classifies raw `dbus-send` stderr on the complete, untruncated text
/// (outer whitespace trimmed only), in the order: `UnknownObject`,
/// `AlreadyConnected`, `AlreadyExists`, reply-timeout wording, then
/// authentication failure via [`is_auth_failure`]; anything else is `Other`.
pub(super) fn classify_dbus_stderr(stderr: &str) -> DbusError {
    let trimmed = stderr.trim();
    if stderr.contains("UnknownObject") {
        return DbusError::UnknownObject(trimmed.to_string());
    }
    if stderr.contains("AlreadyConnected") {
        return DbusError::AlreadyConnected;
    }
    if stderr.contains("AlreadyExists") {
        return DbusError::AlreadyExists;
    }
    let lo = stderr.to_ascii_lowercase();
    if lo.contains("noreply") || lo.contains("timed out") {
        return DbusError::Timeout(Some(trimmed.to_string()));
    }
    if is_auth_failure(stderr) {
        return DbusError::AuthFailed(trimmed.to_string());
    }
    DbusError::Other(trimmed.to_string())
}

/// Kills and reaps `child`, then joins the given pipe-reader threads.
/// Single home for the kill/wait/join sequence used on every early-exit path.
fn kill_and_join(child: &mut Child, readers: &mut [&mut Option<thread::JoinHandle<Vec<u8>>>]) {
    let _ = child.kill();
    let _ = child.wait();
    for reader in readers.iter_mut() {
        if let Some(handle) = reader.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn dbus_call(
    object_path: &str,
    method: &str,
    extra_args: &[&str],
) -> Result<String, DbusError> {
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
) -> Result<String, DbusError> {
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
) -> Result<String, DbusError> {
    dbus_call_cancellable_until(object_path, method, extra_args, timeout_ms, cancel, None).and_then(
        |result| result.ok_or_else(|| DbusError::Other("D-Bus call stopped early".to_string())),
    )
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
) -> Result<Option<String>, DbusError> {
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
        .map_err(|e| DbusError::Other(format!("dbus-send 実行失敗: {}", e)))?;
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
            kill_and_join(&mut child, &mut [&mut stdout_reader, &mut stderr_reader]);
            return Err(DbusError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= next_early_check {
                    if stop_waiting.as_mut().map(|check| check()).unwrap_or(false) {
                        kill_and_join(&mut child, &mut [&mut stdout_reader, &mut stderr_reader]);
                        return Ok(None);
                    }
                    next_early_check = Instant::now() + Duration::from_millis(1_800);
                }
                if Instant::now() >= deadline {
                    kill_and_join(&mut child, &mut [&mut stdout_reader, &mut stderr_reader]);
                    return Err(DbusError::Timeout(None));
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                kill_and_join(&mut child, &mut [&mut stdout_reader, &mut stderr_reader]);
                return Err(DbusError::Other(format!("dbus-send 待機失敗: {}", e)));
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
    } else if stderr_buf.trim().is_empty() {
        Err(DbusError::Other(format!(
            "D-Bus error ({:?})",
            status.code()
        )))
    } else {
        Err(classify_dbus_stderr(&stderr_buf))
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
            kill_and_join(&mut child, &mut [&mut stdout_reader]);
            return false;
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(_) => {
                kill_and_join(&mut child, &mut [&mut stdout_reader]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_detects_auth_failure_on_second_line_untruncated() {
        let stderr = "Error org.bluez.Error.Failed: something went wrong\n\
                      Error org.bluez.Error.AuthenticationFailed: Authentication Failed\n\
                      extra trailing detail";
        match classify_dbus_stderr(stderr) {
            DbusError::AuthFailed(raw) => {
                // Complete payload retained: later lines and markers intact,
                // not cut to the first line / 60 chars.
                assert!(raw.contains("AuthenticationFailed"), "raw={raw:?}");
                assert!(raw.contains("extra trailing detail"), "raw={raw:?}");
            }
            other => panic!("expected AuthFailed, got {other:?}"),
        }
    }

    #[test]
    fn classify_detects_auth_failure_marker_beyond_60_chars() {
        let stderr = format!(
            "Error org.bluez.Error.Failed: {}{}",
            "x".repeat(70),
            " Pin or Key Missing"
        );
        assert!(stderr.find("Pin or Key Missing").unwrap() > 60);
        match classify_dbus_stderr(&stderr) {
            DbusError::AuthFailed(raw) => {
                assert_eq!(raw, stderr.trim());
                assert!(raw.len() > 60, "raw must not be truncated: {raw:?}");
            }
            other => panic!("expected AuthFailed, got {other:?}"),
        }
    }

    #[test]
    fn classify_detects_noreply_and_timed_out_as_timeout() {
        let noreply = "Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. \
                       Possible causes include: the remote application did not send a reply";
        assert_eq!(
            classify_dbus_stderr(noreply),
            DbusError::Timeout(Some(noreply.to_string()))
        );
        let timed_out = "dbus-send: Connection timed out";
        assert_eq!(
            classify_dbus_stderr(timed_out),
            DbusError::Timeout(Some(timed_out.to_string()))
        );
    }

    #[test]
    fn classify_detects_unknown_object_already_connected_already_exists() {
        let unknown = "Error org.freedesktop.DBus.Error.UnknownObject: \
                       No such object path '/org/bluez/hci0/dev_AA_BB'";
        assert_eq!(
            classify_dbus_stderr(unknown),
            DbusError::UnknownObject(unknown.to_string())
        );
        assert_eq!(
            classify_dbus_stderr("Error org.bluez.Error.AlreadyConnected: Already Connected"),
            DbusError::AlreadyConnected
        );
        assert_eq!(
            classify_dbus_stderr("Error org.bluez.Error.AlreadyExists: Already Exists"),
            DbusError::AlreadyExists
        );
    }

    #[test]
    fn classify_priority_order_unknown_then_already_then_timeout_then_auth() {
        // UnknownObject wins over timed out / auth markers, keeping the raw text.
        let unknown_raw = "Error org.freedesktop.DBus.Error.UnknownObject: \
                           No such object path '/org/bluez/hci0/dev_AA_BB' \
                           (timed out, AuthenticationFailed)";
        match classify_dbus_stderr(unknown_raw) {
            DbusError::UnknownObject(raw) => assert_eq!(raw, unknown_raw),
            other => panic!("expected UnknownObject, got {other:?}"),
        }
        // AlreadyConnected wins over AlreadyExists, timeout, and auth.
        assert_eq!(
            classify_dbus_stderr("AlreadyConnected AlreadyExists NoReply AuthenticationFailed"),
            DbusError::AlreadyConnected
        );
        // AlreadyExists wins over timeout and auth.
        assert_eq!(
            classify_dbus_stderr("AlreadyExists timed out Pin or Key Missing"),
            DbusError::AlreadyExists
        );
        // Timeout (D-Bus noreply / timed out) wins over auth failure.
        let noreply_auth = "Error org.freedesktop.DBus.Error.NoReply: \
                            Did not receive a reply (AuthenticationFailed)";
        assert_eq!(
            classify_dbus_stderr(noreply_auth),
            DbusError::Timeout(Some(noreply_auth.to_string()))
        );
        let timed_out_auth = "Connection timed out: Pin or Key Missing";
        assert_eq!(
            classify_dbus_stderr(timed_out_auth),
            DbusError::Timeout(Some(timed_out_auth.to_string()))
        );
    }

    #[test]
    fn classify_falls_back_to_other_and_preserves_message() {
        let stderr = "Error org.bluez.Error.Failed: Host is down";
        assert_eq!(
            classify_dbus_stderr(stderr),
            DbusError::Other(stderr.to_string())
        );
        assert_eq!(
            classify_dbus_stderr("something else entirely"),
            DbusError::Other("something else entirely".to_string())
        );
    }

    #[test]
    fn display_and_to_user_message_split_diagnostics_from_user_wording() {
        // Display is for diagnostic logs; to_user_message is for outward UI text.
        assert_eq!(DbusError::Cancelled.to_string(), "cancelled");
        assert_eq!(
            DbusError::Cancelled.to_user_message(),
            "キャンセルされました"
        );

        // Local deadline/budget expiry: distinguishable in logs, same user wording.
        let local_timeout = DbusError::Timeout(None);
        assert_eq!(local_timeout.to_string(), "timeout (local deadline)");
        assert_eq!(local_timeout.to_user_message(), "タイムアウト");

        // D-Bus reply timeouts keep the full raw stderr in Display.
        for raw in [
            "Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply",
            "dbus-send: Connection timed out",
        ] {
            let err = DbusError::Timeout(Some(raw.to_string()));
            assert_eq!(err.to_string(), raw);
            assert_eq!(err.to_user_message(), "タイムアウト");
        }

        // UnknownObject keeps the full raw stderr, including the object path.
        let unknown_raw = "Error org.freedesktop.DBus.Error.UnknownObject: \
                           No such object path '/org/bluez/hci0/dev_AA_BB'";
        let unknown = DbusError::UnknownObject(unknown_raw.to_string());
        assert_eq!(unknown.to_string(), unknown_raw);
        assert!(unknown.to_string().contains("/org/bluez/hci0/dev_AA_BB"));
        assert_eq!(unknown.to_user_message(), unknown_raw);

        assert_eq!(
            DbusError::AuthFailed("raw auth reason".to_string()).to_string(),
            "raw auth reason"
        );
        assert_eq!(
            DbusError::AuthFailed("raw auth reason".to_string()).to_user_message(),
            "raw auth reason"
        );
        assert_eq!(
            DbusError::Other("raw other".to_string()).to_string(),
            "raw other"
        );
        assert_eq!(
            DbusError::Other("raw other".to_string()).to_user_message(),
            "raw other"
        );
        // Unit variants keep the recognisable D-Bus error token in both views.
        assert_eq!(DbusError::AlreadyConnected.to_string(), "AlreadyConnected");
        assert_eq!(
            DbusError::AlreadyConnected.to_user_message(),
            "AlreadyConnected"
        );
        assert_eq!(DbusError::AlreadyExists.to_string(), "AlreadyExists");
        assert_eq!(DbusError::AlreadyExists.to_user_message(), "AlreadyExists");
    }
}
