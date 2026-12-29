use super::prompt::{
    complete_confirm_wait, make_confirm_prompt, make_enter_prompt, random_six_digits, short_dev,
    ConfirmWait, ConfirmWaitState,
};
use super::{AGENT_CONFIRM_TIMEOUT, DEFAULT_DISPLAY_PIN_FALLBACK_DELAY};
use crate::bluetooth::{PairingSink, PairingUiAction};
use crate::kernel::{PairingPrompt, PairingPromptKind};
use std::future::poll_fn;
use std::sync::{mpsc, Arc, Mutex};
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};
use zbus::zvariant::OwnedObjectPath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BroadcastReply {
    RequestConfirmed {
        device: OwnedObjectPath,
        accepted: bool,
    },
    DisplayedPinCode {
        device: OwnedObjectPath,
        accepted: bool,
    },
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

pub(super) struct PairingCoordinator {
    pub(super) sink: PairingSink,
    reply_tx: mpsc::Sender<BroadcastReply>,
    pending: Mutex<Option<PendingPrompt>>,
    display_pin_fallback_delay: Duration,
    agent_confirm_timeout: Duration,
}

impl PairingCoordinator {
    pub(super) fn new(sink: PairingSink, reply_tx: mpsc::Sender<BroadcastReply>) -> Arc<Self> {
        Self::with_timeouts(
            sink,
            reply_tx,
            DEFAULT_DISPLAY_PIN_FALLBACK_DELAY,
            AGENT_CONFIRM_TIMEOUT,
        )
    }

    pub(super) fn with_timeouts(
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

    pub(super) fn on_broadcast_request_confirmation(&self, device: OwnedObjectPath, code: String) {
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

    pub(super) fn on_broadcast_display_pin(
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

    pub(super) async fn on_agent1_request_confirmation(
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

    pub(super) fn on_agent1_display_passkey(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        entered: u16,
    ) {
        let code = format!("{:06}", passkey);
        self.show_enter_prompt_agent1(&device, code, Some(entered));
    }

    pub(super) fn on_agent1_display_pin(&self, device: OwnedObjectPath, pincode: String) {
        self.show_enter_prompt_agent1(&device, pincode, None);
    }

    pub(super) fn on_agent1_request_pin_code(&self, device: OwnedObjectPath) -> String {
        let pin = format!("{:06}", random_six_digits());
        self.show_enter_prompt_agent1(&device, pin.clone(), None);
        pin
    }

    pub(super) fn on_agent1_request_passkey(&self, device: OwnedObjectPath) -> u32 {
        let pk = random_six_digits();
        self.show_enter_prompt_agent1(&device, format!("{:06}", pk), None);
        pk
    }

    pub(super) fn on_agent1_request_authorization(&self, device: OwnedObjectPath) {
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
            summary: crate::kernel::PairingSummaryKind::Authorizing { mac: mac.clone() },
            confirmed_by_user: false,
        });
    }

    pub(super) fn handle_ui_action(&self, action: PairingUiAction) {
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
