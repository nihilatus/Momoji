//! Pairing agent (`org.bluez.Agent1` + `com.kobo.bluetooth.BroadcastAgent1`) for the
//! Kobo MTK `com.kobo.mtk.bluedroid` system D-Bus stack.
//!
//! Why this exists:
//! `start_momoji.sh` terminates `nickel` (which normally owns `com.kobo.bluetooth.Agent`).
//! Without an active pairing agent, `Device1.Pair` cannot complete SSP numeric comparison or
//! PIN/passkey prompts and Bluedroid fails pairing.
//!
//! This agent:
//! * claims `com.kobo.bluetooth.Agent` and exports `/com/kobo/bluetooth/Agent` (plus `/com/momoji/agent`);
//! * registers with capability `"DisplayYesNo"` (the only capability MTK Bluedroid accepts) via
//!   both `org.bluez.AgentManager1` and `com.kobo.bluetooth.BroadcastAgentManager1`;
//! * listens for `BroadcastAgentManager1` `RequestConfirmation` / `DisplayPinCode` /
//!   `DisplayPasskey` / `Cancel` signals, drives structured prompts in the E-Ink UI, and emits
//!   `BroadcastAgent1` signals only after user confirmation or after the E-Ink prompt finishes
//!   rendering;
//! * auto-authorizes the HID service.

use crate::bluetooth::{PairingPrompt, PairingPromptKind, PairingSink, PairingUiAction};
use std::fs::File;
use std::future::poll_fn;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::task::{Poll, Waker};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zbus::blocking::{connection, Connection, Proxy};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

pub const AGENT_PATH: &str = "/com/momoji/agent";
pub const KOBO_AGENT_PATH: &str = "/com/kobo/bluetooth/Agent";
/// Kobo MTK Bluedroid only accepts `"DisplayYesNo"`.
const AGENT_CAPABILITIES: &[&str] = &["DisplayYesNo"];
const AGENT_CONFIRM_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_DISPLAY_PIN_FALLBACK_DELAY: Duration = Duration::from_millis(1_500);
const STALE_AGENT_PATHS: &[&str] = &[
    AGENT_PATH,
    "/com/kobo/bluetooth/Agent",
    "/com/kobo/bluetooth/agent",
    "/org/bluez/agent",
    "/com/kobo/agent",
    "/kobo/agent",
    "/agent",
    "/",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum BroadcastReply {
    RequestConfirmed {
        device: OwnedObjectPath,
        accepted: bool,
    },
    DisplayedPinCode {
        device: OwnedObjectPath,
        accepted: bool,
    },
}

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
struct ConfirmWaitInner {
    result: Option<bool>,
    waker: Option<Waker>,
}

struct ConfirmWaitState {
    inner: Mutex<ConfirmWaitInner>,
    finished: Condvar,
}

impl ConfirmWaitState {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ConfirmWaitInner::default()),
            finished: Condvar::new(),
        }
    }
}

type ConfirmWait = Arc<ConfirmWaitState>;

fn complete_confirm_wait(wait: &ConfirmWait, accepted: bool) {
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

struct PendingPrompt {
    id: u64,
    kind: PairingPromptKind,
    device: OwnedObjectPath,
    code: Option<String>,
    entered: Option<u16>,
    broadcast: bool,
    broadcast_replied: bool,
    confirmed: bool,
    agent1_wait: Option<ConfirmWait>,
}

struct PairingCoordinator {
    sink: PairingSink,
    reply_tx: mpsc::Sender<BroadcastReply>,
    pending: Mutex<Option<PendingPrompt>>,
    display_pin_fallback_delay: Duration,
    agent_confirm_timeout: Duration,
}

impl PairingCoordinator {
    fn new(sink: PairingSink, reply_tx: mpsc::Sender<BroadcastReply>) -> Arc<Self> {
        Self::with_timeouts(
            sink,
            reply_tx,
            DEFAULT_DISPLAY_PIN_FALLBACK_DELAY,
            AGENT_CONFIRM_TIMEOUT,
        )
    }

    fn with_timeouts(
        sink: PairingSink,
        reply_tx: mpsc::Sender<BroadcastReply>,
        display_pin_fallback_delay: Duration,
        agent_confirm_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            sink,
            reply_tx,
            pending: Mutex::new(None),
            display_pin_fallback_delay,
            agent_confirm_timeout,
        })
    }

    fn on_broadcast_request_confirmation(&self, device: OwnedObjectPath, code: String) {
        let mut guard = self.pending.lock().unwrap();
        if let Some(existing) = guard.as_mut() {
            if existing.kind == PairingPromptKind::ConfirmPasskey
                && existing.device == device
                && existing.code.as_deref() == Some(code.as_str())
            {
                existing.broadcast = true;
                if existing.confirmed && !existing.broadcast_replied {
                    existing.broadcast_replied = true;
                    let dev = existing.device.clone();
                    drop(guard);
                    let _ = self.reply_tx.send(BroadcastReply::RequestConfirmed {
                        device: dev,
                        accepted: true,
                    });
                }
                return;
            }
        }

        let replaced_wait = guard.take().and_then(|old| old.agent1_wait);
        let id = self.sink.next_prompt_id();
        *guard = Some(PendingPrompt {
            id,
            kind: PairingPromptKind::ConfirmPasskey,
            device: device.clone(),
            code: Some(code.clone()),
            entered: None,
            broadcast: true,
            broadcast_replied: false,
            confirmed: false,
            agent1_wait: None,
        });
        drop(guard);

        if let Some(wait) = replaced_wait {
            complete_confirm_wait(&wait, false);
        }
        self.sink
            .show(make_confirm_prompt(id, &device, code, false));
    }

    fn on_broadcast_display_pin(
        self: &Arc<Self>,
        device: OwnedObjectPath,
        code: String,
        entered: Option<u16>,
    ) {
        let mut guard = self.pending.lock().unwrap();
        if let Some(existing) = guard.as_mut() {
            if existing.kind == PairingPromptKind::EnterOnKeyboard
                && existing.device == device
                && existing.code.as_deref() == Some(code.as_str())
            {
                let was_broadcast = existing.broadcast;
                existing.broadcast = true;
                let should_spawn_fallback = !was_broadcast && !existing.broadcast_replied;
                let entered_changed = entered.is_some() && existing.entered != entered;
                if entered_changed {
                    existing.entered = entered;
                }
                let id = existing.id;
                let effective_entered = existing.entered;
                drop(guard);

                if entered_changed {
                    self.sink
                        .show(make_enter_prompt(id, &device, code, effective_entered));
                }
                if should_spawn_fallback {
                    self.spawn_display_pin_fallback(id);
                }
                return;
            }
        }

        let replaced_wait = guard.take().and_then(|old| old.agent1_wait);
        let id = self.sink.next_prompt_id();
        *guard = Some(PendingPrompt {
            id,
            kind: PairingPromptKind::EnterOnKeyboard,
            device: device.clone(),
            code: Some(code.clone()),
            entered,
            broadcast: true,
            broadcast_replied: false,
            confirmed: false,
            agent1_wait: None,
        });
        drop(guard);

        if let Some(wait) = replaced_wait {
            complete_confirm_wait(&wait, false);
        }
        self.sink
            .show(make_enter_prompt(id, &device, code, entered));
        self.spawn_display_pin_fallback(id);
    }

    fn spawn_display_pin_fallback(self: &Arc<Self>, prompt_id: u64) {
        let coord = Arc::clone(self);
        let delay = self.display_pin_fallback_delay;
        thread::spawn(move || {
            thread::sleep(delay);
            coord.send_display_pin_ack_if_pending(prompt_id, "fallback-timeout");
        });
    }

    fn send_display_pin_ack_if_pending(&self, prompt_id: u64, reason: &str) {
        let mut guard = self.pending.lock().unwrap();
        let Some(pending) = guard.as_mut() else {
            return;
        };
        if pending.id != prompt_id
            || pending.kind != PairingPromptKind::EnterOnKeyboard
            || !pending.broadcast
            || pending.broadcast_replied
        {
            return;
        }
        pending.broadcast_replied = true;
        let device = pending.device.clone();
        drop(guard);

        eprintln!(
            "[bt-agent] DisplayPinCode ack ({}, prompt={}) -> queuing DisplayedPinCode({}, true)",
            reason,
            prompt_id,
            device.as_str()
        );
        let _ = self.reply_tx.send(BroadcastReply::DisplayedPinCode {
            device,
            accepted: true,
        });
    }

    async fn on_agent1_request_confirmation(
        self: &Arc<Self>,
        device: OwnedObjectPath,
        passkey: u32,
    ) -> zbus::fdo::Result<()> {
        let code = format!("{:06}", passkey);
        let mut prompt_to_show: Option<PairingPrompt> = None;
        let mut stale_waits: Vec<ConfirmWait> = Vec::new();
        let wait: ConfirmWait;
        let prompt_id: u64;

        {
            let mut guard = self.pending.lock().unwrap();
            let matching_active = guard.as_ref().is_some_and(|existing| {
                existing.kind == PairingPromptKind::ConfirmPasskey
                    && existing.device == device
                    && existing.code.as_deref() == Some(code.as_str())
            });
            if matching_active {
                let existing = guard.as_mut().unwrap();
                if existing.confirmed {
                    return Ok(());
                }
                wait = Arc::new(ConfirmWaitState::new());
                if let Some(prev_wait) = existing.agent1_wait.replace(Arc::clone(&wait)) {
                    stale_waits.push(prev_wait);
                }
                prompt_id = existing.id;
            } else {
                if let Some(prev_wait) = guard.take().and_then(|old| old.agent1_wait) {
                    stale_waits.push(prev_wait);
                }
                prompt_id = self.sink.next_prompt_id();
                wait = Arc::new(ConfirmWaitState::new());
                *guard = Some(PendingPrompt {
                    id: prompt_id,
                    kind: PairingPromptKind::ConfirmPasskey,
                    device: device.clone(),
                    code: Some(code.clone()),
                    entered: None,
                    broadcast: false,
                    broadcast_replied: false,
                    confirmed: false,
                    agent1_wait: Some(Arc::clone(&wait)),
                });
                prompt_to_show = Some(make_confirm_prompt(prompt_id, &device, code, false));
            }
        }

        for stale_wait in stale_waits {
            complete_confirm_wait(&stale_wait, false);
        }
        if let Some(prompt) = prompt_to_show {
            self.sink.show(prompt);
        }

        // Timeout thread: waits on the completion Condvar so it
        // wakes the future after the confirm window, yet exits
        // immediately when the user (or a replacement/cancel)
        // completes the wait first.
        {
            let coord = Arc::clone(self);
            let timeout_wait = Arc::clone(&wait);
            let timeout = self.agent_confirm_timeout;
            thread::spawn(move || {
                let deadline = Instant::now() + timeout;
                let mut guard = timeout_wait.inner.lock().unwrap();
                while guard.result.is_none() {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    if remaining.is_zero() {
                        break;
                    }
                    guard = timeout_wait
                        .finished
                        .wait_timeout(guard, remaining)
                        .unwrap()
                        .0;
                }
                if guard.result.is_some() {
                    // Completed elsewhere; that path owns pending cleanup.
                    return;
                }
                // Deadline expired, still holding the lock: claim the
                // timeout result atomically against a racing confirm.
                guard.result = Some(false);
                let waker = guard.waker.take();
                drop(guard);
                timeout_wait.finished.notify_all();
                if let Some(waker) = waker {
                    waker.wake();
                }
                let mut timed_out_own = false;
                {
                    let mut pending_guard = coord.pending.lock().unwrap();
                    if pending_guard.as_ref().is_some_and(|p| p.id == prompt_id) {
                        pending_guard.take();
                        timed_out_own = true;
                    }
                }
                if timed_out_own {
                    coord.sink.clear();
                }
            });
        }

        let accepted = poll_fn(|cx| {
            let mut guard = wait.inner.lock().unwrap();
            match guard.result {
                Some(result) => Poll::Ready(result),
                None => {
                    guard.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await;
        if accepted {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed(
                "org.bluez.Error.Rejected".to_string(),
            ))
        }
    }

    fn show_enter_prompt_agent1(
        &self,
        device: &OwnedObjectPath,
        code: String,
        entered: Option<u16>,
    ) {
        let mut guard = self.pending.lock().unwrap();
        if let Some(existing) = guard.as_mut() {
            if existing.kind == PairingPromptKind::EnterOnKeyboard
                && existing.device == *device
                && existing.code.as_deref() == Some(code.as_str())
            {
                existing.entered = entered;
                let id = existing.id;
                drop(guard);
                self.sink.show(make_enter_prompt(id, device, code, entered));
                return;
            }
        }

        let replaced_wait = guard.take().and_then(|old| old.agent1_wait);
        let id = self.sink.next_prompt_id();
        *guard = Some(PendingPrompt {
            id,
            kind: PairingPromptKind::EnterOnKeyboard,
            device: device.clone(),
            code: Some(code.clone()),
            entered,
            broadcast: false,
            broadcast_replied: false,
            confirmed: false,
            agent1_wait: None,
        });
        drop(guard);

        if let Some(wait) = replaced_wait {
            complete_confirm_wait(&wait, false);
        }
        self.sink.show(make_enter_prompt(id, device, code, entered));
    }

    fn on_agent1_display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        let code = format!("{:06}", passkey);
        self.show_enter_prompt_agent1(&device, code, Some(entered));
    }

    fn on_agent1_display_pin(&self, device: OwnedObjectPath, pincode: String) {
        self.show_enter_prompt_agent1(&device, pincode, None);
    }

    fn on_agent1_request_pin_code(&self, device: OwnedObjectPath) -> String {
        let pin = format!("{:06}", random_six_digits());
        self.show_enter_prompt_agent1(&device, pin.clone(), None);
        pin
    }

    fn on_agent1_request_passkey(&self, device: OwnedObjectPath) -> u32 {
        let pk = random_six_digits();
        self.show_enter_prompt_agent1(&device, format!("{:06}", pk), None);
        pk
    }

    fn on_agent1_request_authorization(&self, device: OwnedObjectPath) {
        let mut guard = self.pending.lock().unwrap();
        let replaced_wait = guard.take().and_then(|old| old.agent1_wait);
        let id = self.sink.next_prompt_id();
        let mac = short_dev(&device);
        *guard = Some(PendingPrompt {
            id,
            kind: PairingPromptKind::Authorizing,
            device,
            code: None,
            entered: None,
            broadcast: false,
            broadcast_replied: false,
            confirmed: false,
            agent1_wait: None,
        });
        drop(guard);

        if let Some(wait) = replaced_wait {
            complete_confirm_wait(&wait, false);
        }
        self.sink.show(PairingPrompt {
            id,
            kind: PairingPromptKind::Authorizing,
            device_mac: mac.clone(),
            device_name: mac.clone(),
            code: None,
            entered: None,
            summary: format!("ペアリング承認中 ({})...", mac),
            confirmed_by_user: false,
        });
    }

    fn handle_ui_action(&self, action: PairingUiAction) {
        match action {
            PairingUiAction::Rendered { prompt_id } => {
                self.send_display_pin_ack_if_pending(prompt_id, "rendered");
            }
            PairingUiAction::Confirm { prompt_id } => {
                let mut guard = self.pending.lock().unwrap();
                let Some(pending) = guard.as_mut() else {
                    return;
                };
                if pending.id != prompt_id || pending.kind != PairingPromptKind::ConfirmPasskey {
                    return;
                }
                pending.confirmed = true;
                let broadcast_reply = if pending.broadcast && !pending.broadcast_replied {
                    pending.broadcast_replied = true;
                    Some(BroadcastReply::RequestConfirmed {
                        device: pending.device.clone(),
                        accepted: true,
                    })
                } else {
                    None
                };
                let agent1_wait = pending.agent1_wait.take();
                drop(guard);

                if let Some(reply) = broadcast_reply {
                    let _ = self.reply_tx.send(reply);
                }
                if let Some(wait) = agent1_wait {
                    complete_confirm_wait(&wait, true);
                }
            }
            PairingUiAction::Cancel { prompt_id } => {
                let mut guard = self.pending.lock().unwrap();
                if !guard.as_ref().is_some_and(|p| p.id == prompt_id) {
                    return;
                }
                let removed = guard.take().unwrap();
                drop(guard);

                if removed.broadcast && !removed.broadcast_replied {
                    let reply = match removed.kind {
                        PairingPromptKind::ConfirmPasskey => {
                            Some(BroadcastReply::RequestConfirmed {
                                device: removed.device,
                                accepted: false,
                            })
                        }
                        PairingPromptKind::EnterOnKeyboard => {
                            Some(BroadcastReply::DisplayedPinCode {
                                device: removed.device,
                                accepted: false,
                            })
                        }
                        PairingPromptKind::Authorizing => None,
                    };
                    if let Some(reply) = reply {
                        let _ = self.reply_tx.send(reply);
                    }
                }
                if let Some(wait) = removed.agent1_wait {
                    complete_confirm_wait(&wait, false);
                }
            }
            PairingUiAction::Cleared => {
                let removed = {
                    let mut guard = self.pending.lock().unwrap();
                    guard.take()
                };
                if let Some(pending) = removed {
                    if let Some(wait) = pending.agent1_wait {
                        complete_confirm_wait(&wait, false);
                    }
                }
            }
        }
    }
}

fn make_confirm_prompt(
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

fn make_enter_prompt(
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

struct MomojiAgent {
    coord: Arc<PairingCoordinator>,
}

fn short_dev(device: &OwnedObjectPath) -> String {
    let s = device.as_str();
    s.rsplit('/')
        .next()
        .map(|tail| tail.trim_start_matches("dev_").replace('_', ":"))
        .unwrap_or_else(|| s.to_string())
}

fn random_six_digits() -> u32 {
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

#[interface(name = "org.bluez.Agent1")]
impl MomojiAgent {
    fn release(&self) {
        eprintln!("[bt-agent] Release()");
        self.coord.sink.clear();
    }

    /// Legacy (pre-SSP) keyboards: Kobo picks a PIN, user types it on the keyboard + Enter.
    fn request_pin_code(&self, device: OwnedObjectPath) -> String {
        let pin = self.coord.on_agent1_request_pin_code(device.clone());
        eprintln!("[bt-agent] RequestPinCode({}) -> {}", device.as_str(), pin);
        pin
    }

    fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) {
        eprintln!(
            "[bt-agent] DisplayPinCode({}, {})",
            device.as_str(),
            pincode
        );
        self.coord.on_agent1_display_pin(device, pincode);
    }

    fn request_passkey(&self, device: OwnedObjectPath) -> u32 {
        let pk = self.coord.on_agent1_request_passkey(device.clone());
        eprintln!(
            "[bt-agent] RequestPasskey({}) -> {:06}",
            device.as_str(),
            pk
        );
        pk
    }

    /// SSP passkey entry: Kobo displays, the keyboard types.
    fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        eprintln!(
            "[bt-agent] DisplayPasskey({}, {:06}, entered={})",
            device.as_str(),
            passkey,
            entered
        );
        self.coord
            .on_agent1_display_passkey(device, passkey, entered);
    }

    /// SSP numeric comparison (e.g. Android HID keyboard emulator). Waits for user confirmation
    /// or cancellation in the E-Ink UI. Async so the D-Bus executor
    /// stays free to dispatch `Cancel()` while waiting.
    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
    ) -> zbus::fdo::Result<()> {
        eprintln!(
            "[bt-agent] RequestConfirmation({}, {:06}) -> waiting for user",
            device.as_str(),
            passkey
        );
        let res = self
            .coord
            .on_agent1_request_confirmation(device.clone(), passkey)
            .await;
        eprintln!(
            "[bt-agent] RequestConfirmation({}) -> {:?}",
            device.as_str(),
            res.is_ok()
        );
        res
    }

    fn request_authorization(&self, device: OwnedObjectPath) {
        eprintln!(
            "[bt-agent] RequestAuthorization({}) -> accept",
            device.as_str()
        );
        self.coord.on_agent1_request_authorization(device);
    }

    fn authorize_service(&self, device: OwnedObjectPath, uuid: String) {
        eprintln!(
            "[bt-agent] AuthorizeService({}, {}) -> accept",
            device.as_str(),
            uuid
        );
    }

    fn cancel(&self) {
        eprintln!("[bt-agent] Cancel()");
        self.coord.sink.clear();
    }
}

struct MomojiBroadcastAgent;

#[interface(name = "com.kobo.bluetooth.BroadcastAgent1")]
impl MomojiBroadcastAgent {
    #[zbus(signal)]
    async fn request_confirmed(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn displayed_pin_code(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;
}

/// Keeps the private D-Bus connection (and therefore the exported agent object) alive.
pub struct PairingAgent {
    conn: Connection,
    sink: PairingSink,
    coord: Arc<PairingCoordinator>,
    broadcast_stop: Arc<AtomicBool>,
    broadcast_started: Arc<AtomicBool>,
    broadcast_introspected: AtomicBool,
}

impl Drop for PairingAgent {
    fn drop(&mut self) {
        self.broadcast_stop.store(true, Ordering::SeqCst);
        self.sink.clear_responder();
    }
}

impl PairingAgent {
    /// Opens a dedicated system-bus connection and exports both pairing-agent interfaces.
    pub fn start(sink: PairingSink) -> Result<Self, String> {
        let (reply_tx, reply_rx) = mpsc::channel::<BroadcastReply>();
        let coord = PairingCoordinator::new(sink.clone(), reply_tx);
        let coord_for_ui = Arc::clone(&coord);
        sink.set_responder(Arc::new(move |action| {
            coord_for_ui.handle_ui_action(action);
        }));

        let conn_res = connection::Builder::system()
            .map_err(|e| format!("system bus: {}", e))
            .and_then(|b| {
                b.serve_at(
                    KOBO_AGENT_PATH,
                    MomojiAgent {
                        coord: Arc::clone(&coord),
                    },
                )
                .map_err(|e| format!("serve_at: {}", e))
            })
            .and_then(|b| {
                b.serve_at(KOBO_AGENT_PATH, MomojiBroadcastAgent)
                    .map_err(|e| format!("serve_at BroadcastAgent1: {}", e))
            })
            .and_then(|b| {
                b.serve_at(
                    AGENT_PATH,
                    MomojiAgent {
                        coord: Arc::clone(&coord),
                    },
                )
                .map_err(|e| format!("serve_at: {}", e))
            })
            .and_then(|b| b.build().map_err(|e| format!("D-Bus connect: {}", e)));

        let conn = match conn_res {
            Ok(c) => c,
            Err(e) => {
                sink.clear_responder();
                return Err(e);
            }
        };

        let reply_conn = conn.clone();
        thread::spawn(move || {
            for reply in reply_rx {
                match reply {
                    BroadcastReply::RequestConfirmed { device, accepted } => {
                        match emit_broadcast_confirmation(&reply_conn, &device, accepted) {
                            Ok(()) => eprintln!(
                                "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, {}) -> OK",
                                device.as_str(),
                                accepted
                            ),
                            Err(e) => eprintln!(
                                "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, {}) -> {}",
                                device.as_str(),
                                accepted,
                                e
                            ),
                        }
                    }
                    BroadcastReply::DisplayedPinCode { device, accepted } => {
                        match emit_broadcast_pin_displayed(&reply_conn, &device, accepted) {
                            Ok(()) => eprintln!(
                                "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, {}) -> OK",
                                device.as_str(),
                                accepted
                            ),
                            Err(e) => eprintln!(
                                "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, {}) -> {}",
                                device.as_str(),
                                accepted,
                                e
                            ),
                        }
                    }
                }
            }
        });

        match conn.request_name("com.kobo.bluetooth.Agent") {
            Ok(()) => eprintln!("[bt-agent] Acquired D-Bus name com.kobo.bluetooth.Agent"),
            Err(e) => eprintln!(
                "[bt-agent] Could not acquire com.kobo.bluetooth.Agent (non-fatal): {}",
                e
            ),
        }
        eprintln!(
            "[bt-agent] Exported {} and {} on {}",
            KOBO_AGENT_PATH,
            AGENT_PATH,
            conn.unique_name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".to_string())
        );
        Ok(Self {
            conn,
            sink,
            coord,
            broadcast_stop: Arc::new(AtomicBool::new(false)),
            broadcast_started: Arc::new(AtomicBool::new(false)),
            broadcast_introspected: AtomicBool::new(false),
        })
    }

    /// One-shot compact introspection of `com.kobo.bluetooth.BroadcastAgentManager1` on `/org/bluez`.
    /// Returns the detected input argument count of `RegisterAgent` if found.
    fn inspect_broadcast_agent_manager(&self, dest: &str) -> Option<usize> {
        let reply = match self.conn.call_method(
            Some(dest),
            "/org/bluez",
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        ) {
            Ok(r) => r,
            Err(e) => {
                if !self.broadcast_introspected.swap(true, Ordering::SeqCst) {
                    eprintln!("[bt-agent] Introspect /org/bluez failed: {}", e);
                }
                return None;
            }
        };
        let xml = match reply.body().deserialize::<String>() {
            Ok(s) => s,
            Err(_) => return None,
        };

        let mut in_broadcast_iface = false;
        let mut in_agent_manager_iface = false;
        let mut in_register = false;
        let mut reg_in_args: usize = 0;
        let mut found_register = false;
        let mut broadcast_summary: Vec<&str> = Vec::new();
        let mut agent_manager_summary: Vec<&str> = Vec::new();

        for raw in xml.lines() {
            let line = raw.trim();
            if line.starts_with("<interface name=") {
                in_broadcast_iface = line.contains("com.kobo.bluetooth.BroadcastAgentManager1");
                in_agent_manager_iface = line.contains("org.bluez.AgentManager1");
                continue;
            }
            if line.starts_with("</interface>") {
                in_broadcast_iface = false;
                in_agent_manager_iface = false;
                continue;
            }
            if line.starts_with("<method ")
                || line.starts_with("<signal ")
                || line.starts_with("<arg ")
            {
                if in_broadcast_iface {
                    broadcast_summary.push(line);
                }
                if in_agent_manager_iface {
                    agent_manager_summary.push(line);
                }
            }
            if in_broadcast_iface && line.contains("<method name=\"RegisterAgent\"") {
                in_register = true;
                found_register = true;
            } else if in_broadcast_iface && in_register && line.starts_with("</method>") {
                in_register = false;
            } else if in_broadcast_iface
                && in_register
                && line.starts_with("<arg ")
                && !line.contains("direction=\"out\"")
            {
                reg_in_args += 1;
            }
        }

        if !self.broadcast_introspected.swap(true, Ordering::SeqCst) {
            if broadcast_summary.is_empty() {
                eprintln!("[bt-agent] BroadcastAgentManager1 introspect: (not present)");
            } else {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1 introspect: {}",
                    broadcast_summary.join(" ")
                );
            }
            if agent_manager_summary.is_empty() {
                eprintln!("[bt-agent] AgentManager1 introspect: (not present)");
            } else {
                eprintln!(
                    "[bt-agent] AgentManager1 introspect: {}",
                    agent_manager_summary.join(" ")
                );
            }
        }

        if found_register {
            Some(reg_in_args)
        } else {
            None
        }
    }

    fn register_broadcast_agent(&self, dest: &str, path: &ObjectPath<'_>, cap: &str) -> bool {
        let reg_args = self.inspect_broadcast_agent_manager(dest);
        let res = match reg_args {
            Some(1) => self
                .conn
                .call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                    "RegisterAgent",
                    path,
                )
                .map(|_| "(o)")
                .map_err(|e| e.to_string()),
            _ => match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                "RegisterAgent",
                &(path.clone(), cap),
            ) {
                Ok(_) => Ok("(os)"),
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains("InvalidArgs") || msg.contains("signature") {
                        self.conn
                            .call_method(
                                Some(dest),
                                "/org/bluez",
                                Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                                "RegisterAgent",
                                path,
                            )
                            .map(|_| "(o)")
                            .map_err(|e2| e2.to_string())
                    } else {
                        Err(msg)
                    }
                }
            },
        };
        let registered = match res {
            Ok(sig) => {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1.RegisterAgent {} -> OK",
                    sig
                );
                true
            }
            Err(e) if e.contains("AlreadyExists") => {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)"
                );
                true
            }
            Err(e) => {
                eprintln!("[bt-agent] BroadcastAgentManager1.RegisterAgent -> {}", e);
                false
            }
        };
        self.start_broadcast_listener(dest);
        registered
    }

    fn start_broadcast_listener(&self, dest: &str) {
        if self.broadcast_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let conn = self.conn.clone();
        let sink = self.sink.clone();
        let coord = Arc::clone(&self.coord);
        let stop = Arc::clone(&self.broadcast_stop);
        let started = Arc::clone(&self.broadcast_started);
        let dest_owned = dest.to_string();
        thread::spawn(move || {
            struct ClearOnExit(Arc<AtomicBool>);
            impl Drop for ClearOnExit {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _guard = ClearOnExit(started);

            let proxy = match Proxy::new(
                &conn,
                dest_owned.as_str(),
                "/org/bluez",
                "com.kobo.bluetooth.BroadcastAgentManager1",
            ) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[bt-agent] BroadcastAgentManager1 proxy failed: {}", e);
                    return;
                }
            };
            let signals = match proxy.receive_all_signals() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!(
                        "[bt-agent] BroadcastAgentManager1 receive_all_signals failed: {}",
                        e
                    );
                    return;
                }
            };
            eprintln!("[bt-agent] Listening for BroadcastAgentManager1 signals on /org/bluez");
            for msg in signals {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let member = msg.header().member().map(|m| m.as_str().to_string());
                match member.as_deref() {
                    Some("RequestConfirmation") => {
                        if let Ok((device, passkey)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast RequestConfirmation({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_request_confirmation(device, code);
                        } else if let Ok((device, code)) =
                            msg.body().deserialize::<(OwnedObjectPath, String)>()
                        {
                            eprintln!(
                                "[bt-agent] Broadcast RequestConfirmation({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_request_confirmation(device, code);
                        } else {
                            eprintln!("[bt-agent] Broadcast RequestConfirmation (unparsed body)");
                        }
                    }
                    Some("DisplayPinCode") => {
                        if let Ok((device, pincode)) =
                            msg.body().deserialize::<(OwnedObjectPath, String)>()
                        {
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPinCode({}, {})",
                                device.as_str(),
                                pincode
                            );
                            coord.on_broadcast_display_pin(device, pincode, None);
                        } else if let Ok((device, pincode_num)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            let pincode = format!("{:06}", pincode_num);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPinCode({}, {})",
                                device.as_str(),
                                pincode
                            );
                            coord.on_broadcast_display_pin(device, pincode, None);
                        } else {
                            eprintln!("[bt-agent] Broadcast DisplayPinCode (unparsed body)");
                        }
                    }
                    Some("DisplayPasskey") => {
                        if let Ok((device, passkey, entered)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32, u16)>()
                        {
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPasskey({}, {}, entered={})",
                                device.as_str(),
                                code,
                                entered
                            );
                            coord.on_broadcast_display_pin(device, code, Some(entered));
                        } else if let Ok((device, passkey)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPasskey({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_display_pin(device, code, None);
                        } else {
                            eprintln!("[bt-agent] Broadcast DisplayPasskey (unparsed body)");
                        }
                    }
                    Some("Cancel") => {
                        eprintln!("[bt-agent] Broadcast Cancel");
                        sink.clear();
                    }
                    Some(other) => {
                        eprintln!("[bt-agent] Broadcast signal: {}", other);
                    }
                    None => {}
                }
            }
        });
    }

    fn try_unregister_stale(&self, dest: &str) {
        for &p in STALE_AGENT_PATHS {
            let Ok(obj) = ObjectPath::try_from(p) else {
                continue;
            };
            for iface in [
                "org.bluez.AgentManager1",
                "com.kobo.bluetooth.BroadcastAgentManager1",
            ] {
                match self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some(iface),
                    "UnregisterAgent",
                    &obj,
                ) {
                    Ok(_) => eprintln!("[bt-agent] Cleared stale agent {} via {}", p, iface),
                    Err(e) => {
                        let msg = e.to_string();
                        if !msg.contains("DoesNotExist") && !msg.contains("NotFound") {
                            eprintln!("[bt-agent] UnregisterAgent({}, {}) -> {}", p, iface, msg);
                        }
                    }
                }
            }
        }
    }

    pub fn register(&self, dest: &str) -> Result<&'static str, String> {
        let path = ObjectPath::try_from(KOBO_AGENT_PATH).map_err(|e| e.to_string())?;
        let mut broadcast_registered =
            self.register_broadcast_agent(dest, &path, AGENT_CAPABILITIES[0]);
        let mut last_err = String::new();
        for &cap in AGENT_CAPABILITIES {
            let first_err = match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RegisterAgent",
                &(path.clone(), cap),
            ) {
                Ok(_) => None,
                Err(e) => Some(e.to_string()),
            };
            let final_res = match first_err {
                None => Ok(()),
                Some(msg) => {
                    eprintln!("[bt-agent] RegisterAgent ({}) first try -> {}", cap, msg);
                    if msg.contains("AlreadyExists") {
                        self.try_unregister_stale(dest);
                        broadcast_registered = false;
                        self.conn
                            .call_method(
                                Some(dest),
                                "/org/bluez",
                                Some("org.bluez.AgentManager1"),
                                "RegisterAgent",
                                &(path.clone(), cap),
                            )
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    } else {
                        Err(msg)
                    }
                }
            };
            match final_res {
                Ok(()) => {
                    eprintln!("[bt-agent] AgentManager1.RegisterAgent ({}) -> OK", cap);
                }
                Err(msg) => {
                    eprintln!(
                        "[bt-agent] AgentManager1.RegisterAgent ({}) failed: {}",
                        cap, msg
                    );
                    last_err = msg;
                    continue;
                }
            }
            if let Err(e) = self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RequestDefaultAgent",
                &path,
            ) {
                eprintln!("[bt-agent] RequestDefaultAgent failed: {}", e);
            }
            if !broadcast_registered {
                self.register_broadcast_agent(dest, &path, cap);
            }
            eprintln!(
                "[bt-agent] Registered {} (capability=\"{}\") via {}/org/bluez",
                KOBO_AGENT_PATH, cap, dest
            );
            return Ok(cap);
        }
        if broadcast_registered {
            eprintln!(
                "[bt-agent] Registered {} (capability=\"{}\") via BroadcastAgentManager1",
                KOBO_AGENT_PATH, AGENT_CAPABILITIES[0]
            );
            Ok(AGENT_CAPABILITIES[0])
        } else {
            Err(last_err)
        }
    }

    pub fn unregister(&self, dest: &str) {
        for agent_path in [KOBO_AGENT_PATH, AGENT_PATH] {
            if let Ok(path) = ObjectPath::try_from(agent_path) {
                let _ = self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                    "UnregisterAgent",
                    &path,
                );
                let _ = self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("org.bluez.AgentManager1"),
                    "UnregisterAgent",
                    &path,
                );
            }
        }
    }
}

fn emit_broadcast_confirmation(
    conn: &Connection,
    device: &OwnedObjectPath,
    accepted: bool,
) -> zbus::Result<()> {
    conn.emit_signal(
        None::<&str>,
        KOBO_AGENT_PATH,
        "com.kobo.bluetooth.BroadcastAgent1",
        "RequestConfirmed",
        &(device, accepted),
    )
}

fn emit_broadcast_pin_displayed(
    conn: &Connection,
    device: &OwnedObjectPath,
    accepted: bool,
) -> zbus::Result<()> {
    conn.emit_signal(
        None::<&str>,
        KOBO_AGENT_PATH,
        "com.kobo.bluetooth.BroadcastAgent1",
        "DisplayedPinCode",
        &(device, accepted),
    )
}

#[cfg(test)]
mod tests {
    use super::{BroadcastReply, PairingCoordinator, KOBO_AGENT_PATH, STALE_AGENT_PATHS};
    use crate::bluetooth::{PairingPrompt, PairingPromptKind, PairingSink, PairingUiAction};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;
    use zbus::zvariant::OwnedObjectPath;

    fn dev_path(suffix: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(format!("/org/bluez/hci0/dev_{}", suffix)).unwrap()
    }

    fn setup_coordinator(
        fallback_delay: Duration,
        confirm_timeout: Duration,
    ) -> (
        PairingSink,
        mpsc::Receiver<Option<PairingPrompt>>,
        mpsc::Receiver<BroadcastReply>,
        Arc<PairingCoordinator>,
    ) {
        let (prompt_tx, prompt_rx) = mpsc::channel();
        let (reply_tx, reply_rx) = mpsc::channel();
        let sink = PairingSink::new(prompt_tx);
        let coord = PairingCoordinator::with_timeouts(
            sink.clone(),
            reply_tx,
            fallback_delay,
            confirm_timeout,
        );
        let coord_for_ui = Arc::clone(&coord);
        sink.set_responder(Arc::new(move |action| {
            coord_for_ui.handle_ui_action(action);
        }));
        (sink, prompt_rx, reply_rx, coord)
    }

    /// Waker that records every `wake()` call, so tests can prove the
    /// completion path actually wakes the waiting future (a plain
    /// `Waker::noop()` + re-poll would pass even if `wake()` were lost).
    struct CountingWaker(Arc<AtomicUsize>);

    impl std::task::Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn counting_waker() -> (std::task::Waker, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let waker = std::task::Waker::from(Arc::new(CountingWaker(Arc::clone(&count))));
        (waker, count)
    }

    #[test]
    fn kobo_agent_path_uses_native_case_and_cleans_legacy_path() {
        assert_eq!(KOBO_AGENT_PATH, "/com/kobo/bluetooth/Agent");
        assert!(STALE_AGENT_PATHS.contains(&"/com/kobo/bluetooth/Agent"));
        assert!(STALE_AGENT_PATHS.contains(&"/com/kobo/bluetooth/agent"));
    }

    #[test]
    fn broadcast_request_confirmation_waits_for_user_confirm_or_cancel() {
        let (sink, prompt_rx, reply_rx, coord) =
            setup_coordinator(Duration::from_millis(200), Duration::from_secs(5));
        let dev = dev_path("AA_BB_CC_DD_EE_FF");

        coord.on_broadcast_request_confirmation(dev.clone(), "042815".to_string());
        let prompt = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("confirm prompt");
        assert_eq!(prompt.kind, PairingPromptKind::ConfirmPasskey);
        assert_eq!(prompt.formatted_code().as_deref(), Some("042 815"));

        // Regression guard: must NOT auto-accept after 200ms/350ms.
        assert!(reply_rx.recv_timeout(Duration::from_millis(350)).is_err());

        sink.dispatch_ui_action(PairingUiAction::Confirm {
            prompt_id: prompt.id,
        });
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(200)).unwrap(),
            BroadcastReply::RequestConfirmed {
                device: dev.clone(),
                accepted: true,
            }
        );

        // A new confirmation prompt that is cancelled must send accepted=false.
        sink.clear();
        let _ = prompt_rx.recv_timeout(Duration::from_millis(200)).unwrap();
        coord.on_broadcast_request_confirmation(dev.clone(), "654321".to_string());
        let prompt2 = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("second prompt");
        sink.dispatch_ui_action(PairingUiAction::Cancel {
            prompt_id: prompt2.id,
        });
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(200)).unwrap(),
            BroadcastReply::RequestConfirmed {
                device: dev,
                accepted: false,
            }
        );
    }

    #[test]
    fn broadcast_display_pin_waits_for_render_ack_and_cancels_cleanly() {
        let (sink, prompt_rx, reply_rx, coord) =
            setup_coordinator(Duration::from_millis(250), Duration::from_secs(5));
        let dev = dev_path("11_22_33_44_55_66");

        // 1. Rendered ack sends DisplayedPinCode(true) once without waiting for fallback.
        coord.on_broadcast_display_pin(dev.clone(), "839201".to_string(), None);
        let prompt = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("pin prompt");
        assert_eq!(prompt.kind, PairingPromptKind::EnterOnKeyboard);
        assert_eq!(prompt.formatted_code().as_deref(), Some("839 201"));

        assert!(reply_rx.recv_timeout(Duration::from_millis(80)).is_err());
        sink.dispatch_ui_action(PairingUiAction::Rendered {
            prompt_id: prompt.id,
        });
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(200)).unwrap(),
            BroadcastReply::DisplayedPinCode {
                device: dev.clone(),
                accepted: true,
            }
        );
        // Fallback timer expires later and must NOT emit a duplicate true.
        assert!(reply_rx.recv_timeout(Duration::from_millis(300)).is_err());

        // 2. Cancelling before Rendered emits false and prevents fallback from emitting true.
        sink.clear();
        let _ = prompt_rx.recv_timeout(Duration::from_millis(200)).unwrap();
        coord.on_broadcast_display_pin(dev.clone(), "112233".to_string(), None);
        let prompt2 = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("pin prompt 2");
        sink.dispatch_ui_action(PairingUiAction::Cancel {
            prompt_id: prompt2.id,
        });
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(200)).unwrap(),
            BroadcastReply::DisplayedPinCode {
                device: dev.clone(),
                accepted: false,
            }
        );
        assert!(reply_rx.recv_timeout(Duration::from_millis(350)).is_err());

        // 3. If Rendered never arrives, fallback timer sends DisplayedPinCode(true).
        sink.clear();
        let _ = prompt_rx.recv_timeout(Duration::from_millis(200)).unwrap();
        coord.on_broadcast_display_pin(dev.clone(), "445566".to_string(), None);
        let _prompt3 = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("pin prompt 3");
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(500)).unwrap(),
            BroadcastReply::DisplayedPinCode {
                device: dev,
                accepted: true,
            }
        );
    }

    #[test]
    fn agent1_request_confirmation_merges_with_broadcast_and_unblocks_on_user_action() {
        let (sink, prompt_rx, reply_rx, coord) =
            setup_coordinator(Duration::from_millis(250), Duration::from_secs(5));
        let dev = dev_path("AA_11_BB_22_CC_33");

        coord.on_broadcast_request_confirmation(dev.clone(), "012345".to_string());
        let prompt = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("confirm prompt");

        use std::future::Future;
        use std::task::{Context, Poll};

        let (waker, wakes) = counting_waker();
        let mut fut = Box::pin(coord.on_agent1_request_confirmation(dev.clone(), 12_345));
        assert!(matches!(
            fut.as_mut().poll(&mut Context::from_waker(&waker)),
            Poll::Pending
        ));
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        // Merged with existing broadcast prompt, so no duplicate prompt was emitted.
        assert!(prompt_rx.try_recv().is_err());

        sink.dispatch_ui_action(PairingUiAction::Confirm {
            prompt_id: prompt.id,
        });
        assert!(
            wakes.load(Ordering::SeqCst) >= 1,
            "confirm must wake the waiting future"
        );
        assert!(matches!(
            fut.as_mut().poll(&mut Context::from_waker(&waker)),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(
            reply_rx.recv_timeout(Duration::from_millis(200)).unwrap(),
            BroadcastReply::RequestConfirmed {
                device: dev.clone(),
                accepted: true,
            }
        );

        // Standalone Agent1 confirmation rejects when cancelled or cleared.
        sink.clear();
        let _ = prompt_rx.recv_timeout(Duration::from_millis(200)).unwrap();
        let (waker2, wakes2) = counting_waker();
        let mut fut2 = Box::pin(coord.on_agent1_request_confirmation(dev.clone(), 999_999));
        assert!(matches!(
            fut2.as_mut().poll(&mut Context::from_waker(&waker2)),
            Poll::Pending
        ));
        assert_eq!(wakes2.load(Ordering::SeqCst), 0);
        let prompt2 = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("agent1 confirm prompt");
        sink.dispatch_ui_action(PairingUiAction::Cancel {
            prompt_id: prompt2.id,
        });
        assert!(
            wakes2.load(Ordering::SeqCst) >= 1,
            "cancel must wake the waiting future"
        );
        // Ready on the very next poll: cancellation wakes the waiter
        // immediately instead of waiting out the 5s confirm timeout.
        assert!(matches!(
            fut2.as_mut().poll(&mut Context::from_waker(&waker2)),
            Poll::Ready(Err(_))
        ));

        // `Agent1.Cancel()` clears the sink, which must likewise wake
        // a pending confirmation immediately.
        let (waker3, wakes3) = counting_waker();
        let mut fut3 = Box::pin(coord.on_agent1_request_confirmation(dev, 888_888));
        assert!(matches!(
            fut3.as_mut().poll(&mut Context::from_waker(&waker3)),
            Poll::Pending
        ));
        assert_eq!(wakes3.load(Ordering::SeqCst), 0);
        let _prompt3 = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("agent1 confirm prompt 3");
        sink.clear();
        assert!(
            wakes3.load(Ordering::SeqCst) >= 1,
            "Agent1.Cancel (sink clear) must wake the waiting future"
        );
        assert!(matches!(
            fut3.as_mut().poll(&mut Context::from_waker(&waker3)),
            Poll::Ready(Err(_))
        ));

        // Timeout path: with no user action, the Condvar timeout
        // thread claims the result at the deadline and wakes the future.
        let (_sink_to, prompt_rx_to, _reply_to, coord_to) =
            setup_coordinator(Duration::from_millis(250), Duration::from_millis(50));
        let (waker_to, wakes_to) = counting_waker();
        let mut fut_to = Box::pin(
            coord_to.on_agent1_request_confirmation(dev_path("AA_00_BB_11_CC_22"), 111_111),
        );
        assert!(matches!(
            fut_to.as_mut().poll(&mut Context::from_waker(&waker_to)),
            Poll::Pending
        ));
        let _prompt_to = prompt_rx_to
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("timeout confirm prompt");
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            wakes_to.load(Ordering::SeqCst) >= 1,
            "timeout must wake the waiting future"
        );
        assert!(matches!(
            fut_to.as_mut().poll(&mut Context::from_waker(&waker_to)),
            Poll::Ready(Err(_))
        ));
    }

    #[test]
    fn display_passkey_updates_entered_digits_without_changing_prompt_id() {
        let (_sink, prompt_rx, _reply_rx, coord) =
            setup_coordinator(Duration::from_millis(250), Duration::from_secs(5));
        let dev = dev_path("77_88_99_AA_BB_CC");

        coord.on_agent1_display_passkey(dev.clone(), 5_432, 0);
        let first = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("initial passkey");
        assert_eq!(first.code.as_deref(), Some("005432"));
        assert_eq!(first.entered, Some(0));

        coord.on_agent1_display_passkey(dev, 5_432, 3);
        let updated = prompt_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("updated passkey");
        assert_eq!(updated.id, first.id);
        assert_eq!(updated.entered, Some(3));
    }
}
