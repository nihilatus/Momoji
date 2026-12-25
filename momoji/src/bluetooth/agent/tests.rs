use super::{
    register_agent_with_ops, AgentRegisterOps, BroadcastReply, PairingCoordinator, KOBO_AGENT_PATH,
    STALE_AGENT_PATHS,
};
use crate::bluetooth::{PairingSink, PairingUiAction};
use crate::kernel::{PairingPrompt, PairingPromptKind};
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
    let coord =
        PairingCoordinator::with_timeouts(sink.clone(), reply_tx, fallback_delay, confirm_timeout);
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
    let mut fut_to =
        Box::pin(coord_to.on_agent1_request_confirmation(dev_path("AA_00_BB_11_CC_22"), 111_111));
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

struct FakeAgentRegisterOps {
    agent_manager_results: Vec<Result<(), String>>,
    broadcast_result: bool,
    agent_calls: usize,
    calls: Vec<&'static str>,
}

impl AgentRegisterOps for FakeAgentRegisterOps {
    fn register_agent_manager(&mut self, _cap: &str) -> Result<(), String> {
        self.calls.push("agent_manager");
        let res = self
            .agent_manager_results
            .get(self.agent_calls)
            .cloned()
            .unwrap_or(Ok(()));
        self.agent_calls += 1;
        res
    }

    fn unregister_stale(&mut self) {
        self.calls.push("unregister_stale");
    }

    fn request_default_agent(&mut self) -> Result<(), String> {
        self.calls.push("request_default");
        Ok(())
    }

    fn register_broadcast_agent(&mut self, _cap: &str) -> bool {
        self.calls.push("broadcast");
        self.broadcast_result
    }
}

#[test]
fn register_agent_prefers_agent_manager_without_stale_cleanup_on_clean_daemon() {
    let mut ops = FakeAgentRegisterOps {
        agent_manager_results: vec![Ok(())],
        broadcast_result: true,
        agent_calls: 0,
        calls: Vec::new(),
    };
    assert_eq!(register_agent_with_ops(&mut ops), Ok("DisplayYesNo"));
    assert_eq!(ops.calls, ["agent_manager", "request_default", "broadcast"]);
}

#[test]
fn register_agent_clears_stale_slot_once_on_already_exists() {
    let mut ops = FakeAgentRegisterOps {
        agent_manager_results: vec![
            Err("org.bluez.Error.AlreadyExists: call .UnregisterAgent first".to_string()),
            Ok(()),
        ],
        broadcast_result: true,
        agent_calls: 0,
        calls: Vec::new(),
    };
    assert_eq!(register_agent_with_ops(&mut ops), Ok("DisplayYesNo"));
    assert_eq!(
        ops.calls,
        [
            "agent_manager",
            "unregister_stale",
            "agent_manager",
            "request_default",
            "broadcast",
        ]
    );
}

#[test]
fn register_agent_falls_back_to_broadcast_when_agent_manager_fails() {
    let mut ops = FakeAgentRegisterOps {
        agent_manager_results: vec![Err("org.bluez.Error.InvalidArguments".to_string())],
        broadcast_result: true,
        agent_calls: 0,
        calls: Vec::new(),
    };
    assert_eq!(register_agent_with_ops(&mut ops), Ok("DisplayYesNo"));
    assert_eq!(ops.calls, ["agent_manager", "broadcast"]);
}

#[test]
fn zbus_timeout_error_matches_client_and_dbus_timeouts_only() {
    use std::io;

    assert!(super::is_zbus_timeout_error(&zbus::Error::InputOutput(
        Arc::new(io::Error::new(io::ErrorKind::TimedOut, "timed out")),
    )));
    assert!(super::is_zbus_timeout_error(&zbus::Error::FDO(Box::new(
        zbus::fdo::Error::NoReply("did not receive a reply".to_string()),
    ))));
    assert!(super::is_zbus_timeout_error(&zbus::Error::FDO(Box::new(
        zbus::fdo::Error::Timeout("timeout".to_string()),
    ))));
    assert!(super::is_zbus_timeout_error(&zbus::Error::FDO(Box::new(
        zbus::fdo::Error::TimedOut("timed out".to_string()),
    ))));

    assert!(!super::is_zbus_timeout_error(&zbus::Error::InputOutput(
        Arc::new(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe")),
    )));
    assert!(!super::is_zbus_timeout_error(&zbus::Error::FDO(Box::new(
        zbus::fdo::Error::Failed("DoesNotExist".to_string()),
    ))));
}

#[test]
fn unregister_agent_paths_continues_on_non_timeout_and_aborts_on_timeout() {
    let mut visited = Vec::new();
    let completed = super::unregister_agent_paths(
        &[KOBO_AGENT_PATH],
        super::UNREGISTER_IFACES,
        |path, iface| {
            visited.push((path, iface));
            super::UnregisterCallResult::Error { timed_out: false }
        },
    );
    assert!(completed);
    assert_eq!(
        visited,
        [
            (KOBO_AGENT_PATH, super::UNREGISTER_IFACES[0]),
            (KOBO_AGENT_PATH, super::UNREGISTER_IFACES[1]),
        ]
    );

    let mut aborted_single = Vec::new();
    let completed = super::unregister_agent_paths(
        &[KOBO_AGENT_PATH],
        super::UNREGISTER_IFACES,
        |path, iface| {
            aborted_single.push((path, iface));
            super::UnregisterCallResult::Error { timed_out: true }
        },
    );
    assert!(!completed);
    assert_eq!(
        aborted_single,
        [(KOBO_AGENT_PATH, super::UNREGISTER_IFACES[0])]
    );

    let mut aborted_stale = Vec::new();
    let completed = super::unregister_agent_paths(
        STALE_AGENT_PATHS,
        super::STALE_UNREGISTER_IFACES,
        |path, iface| {
            aborted_stale.push((path, iface));
            if aborted_stale.len() == 2 {
                super::UnregisterCallResult::Error { timed_out: true }
            } else {
                super::UnregisterCallResult::Error { timed_out: false }
            }
        },
    );
    assert!(!completed);
    assert_eq!(
        aborted_stale,
        [
            (STALE_AGENT_PATHS[0], super::STALE_UNREGISTER_IFACES[0]),
            (STALE_AGENT_PATHS[0], super::STALE_UNREGISTER_IFACES[1]),
        ]
    );
}
