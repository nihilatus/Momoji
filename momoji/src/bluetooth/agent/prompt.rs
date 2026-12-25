use crate::kernel::{PairingPrompt, PairingPromptKind};
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex};
use std::task::Waker;
use std::time::{SystemTime, UNIX_EPOCH};
use zbus::zvariant::OwnedObjectPath;

/// Shared state behind one pending Agent1 confirmation: the async
/// `RequestConfirmation` future polls `result` and registers its
/// `Waker`; UI confirm/cancel, prompt replacement and `Agent1.Cancel()`
/// (via the sink's `Cleared` dispatch) complete it through
/// [`complete_confirm_wait`], and the timeout thread claims `false`
/// under the same lock at its deadline, so the D-Bus dispatch executor
/// is never blocked waiting for the user. The timeout thread waits on
/// `finished`, so any completion notifies it to exit immediately
/// instead of sleeping out the full confirm window while holding the
/// coordinator `Arc`.
#[derive(Default)]
pub(super) struct ConfirmWaitInner {
    pub(super) result: Option<bool>,
    pub(super) waker: Option<Waker>,
}

pub(super) struct ConfirmWaitState {
    pub(super) inner: Mutex<ConfirmWaitInner>,
    pub(super) finished: Condvar,
}

impl ConfirmWaitState {
    pub(super) fn new() -> Self {
        Self {
            inner: Mutex::new(ConfirmWaitInner::default()),
            finished: Condvar::new(),
        }
    }
}

pub(super) type ConfirmWait = Arc<ConfirmWaitState>;

pub(super) fn complete_confirm_wait(wait: &ConfirmWait, accepted: bool) {
    let waker = {
        let mut guard = wait.inner.lock().unwrap();
        if guard.result.is_some() {
            return;
        }
        guard.result = Some(accepted);
        guard.waker.take()
    };
    wait.finished.notify_all();
    if let Some(waker) = waker {
        waker.wake();
    }
}

pub(super) fn make_confirm_prompt(
    id: u64,
    device: &OwnedObjectPath,
    code: String,
    confirmed_by_user: bool,
) -> PairingPrompt {
    let mac = short_dev(device);
    let summary = if confirmed_by_user {
        "確認済：相手側でペアリング完了をお待ちください...".to_string()
    } else {
        format!(
            "確認コード {}：相手側と一致したら「ペア設定（確認）」をタップ",
            code
        )
    };
    PairingPrompt {
        id,
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: mac.clone(),
        device_name: mac,
        code: Some(code),
        entered: None,
        summary,
        confirmed_by_user,
    }
}

pub(super) fn make_enter_prompt(
    id: u64,
    device: &OwnedObjectPath,
    code: String,
    entered: Option<u16>,
) -> PairingPrompt {
    let mac = short_dev(device);
    let summary = match entered {
        Some(n) => format!("キーボードで {} を入力して Enter（{}桁入力済）", code, n),
        None => format!("キーボードで {} を入力して Enter", code),
    };
    PairingPrompt {
        id,
        kind: PairingPromptKind::EnterOnKeyboard,
        device_mac: mac.clone(),
        device_name: mac,
        code: Some(code),
        entered,
        summary,
        confirmed_by_user: false,
    }
}

pub(super) fn short_dev(device: &OwnedObjectPath) -> String {
    let s = device.as_str();
    s.rsplit('/')
        .next()
        .map(|tail| tail.trim_start_matches("dev_").replace('_', ":"))
        .unwrap_or_else(|| s.to_string())
}

pub(super) fn random_six_digits() -> u32 {
    let mut buf = [0u8; 4];
    let from_urandom = File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok();
    let n = if from_urandom {
        u32::from_le_bytes(buf)
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
            .unwrap_or(123_456)
    };
    n % 1_000_000
}
