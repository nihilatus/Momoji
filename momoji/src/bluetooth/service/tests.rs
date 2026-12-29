use super::*;
use crate::bluetooth::{ConnectOutcome, WakeHealthReport};
use crate::kernel::{BtErrorKind, BtNoticeKind, NoopHidProbe, PairingSummaryKind};
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

struct Gate {
    entered_tx: Option<mpsc::Sender<()>>,
    release_rx: Option<mpsc::Receiver<()>>,
}

struct FakeBackend {
    powered: bool,
    scanning: bool,
    reconnect_calls: Arc<AtomicUsize>,
    wake_calls: Arc<AtomicUsize>,
    suspend_calls: Arc<AtomicUsize>,
    refresh_calls: Arc<AtomicUsize>,
    connect_calls: Arc<AtomicUsize>,
    next_outcome: Arc<Mutex<AutoReconnectOutcome>>,
    connect_mac: Option<String>,
    connect_error: Option<BtErrorKind>,
    reconnect_mac: Arc<Mutex<Option<String>>>,
    devices: Vec<BtDeviceRow>,
    cancel_flag: Option<Arc<AtomicBool>>,
    refresh_gate: Option<Gate>,
    refresh_gate_skip: usize,
    gated_refresh_snapshot: Option<BtStatusSnapshot>,
    connect_gate: Option<Gate>,
    reconnect_gate: Option<Gate>,
    ensure_discoverable_calls: Arc<AtomicUsize>,
    dropped: Option<Arc<AtomicBool>>,
}

impl Drop for FakeBackend {
    fn drop(&mut self) {
        if let Some(ref dropped) = self.dropped {
            dropped.store(true, Ordering::SeqCst);
        }
    }
}

impl FakeBackend {
    fn new(
        outcome: AutoReconnectOutcome,
    ) -> (Self, Arc<AtomicUsize>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let reconnect_calls = Arc::new(AtomicUsize::new(0));
        let wake_calls = Arc::new(AtomicUsize::new(0));
        let suspend_calls = Arc::new(AtomicUsize::new(0));
        let backend = Self {
            powered: true,
            scanning: false,
            reconnect_calls: Arc::clone(&reconnect_calls),
            wake_calls: Arc::clone(&wake_calls),
            suspend_calls: Arc::clone(&suspend_calls),
            refresh_calls: Arc::new(AtomicUsize::new(0)),
            connect_calls: Arc::new(AtomicUsize::new(0)),
            next_outcome: Arc::new(Mutex::new(outcome)),
            connect_mac: None,
            connect_error: None,
            reconnect_mac: Arc::new(Mutex::new(None)),
            devices: Vec::new(),
            cancel_flag: None,
            refresh_gate: None,
            refresh_gate_skip: 0,
            gated_refresh_snapshot: None,
            connect_gate: None,
            reconnect_gate: None,
            ensure_discoverable_calls: Arc::new(AtomicUsize::new(0)),
            dropped: None,
        };
        (backend, reconnect_calls, wake_calls, suspend_calls)
    }
}

fn test_worker(outcome: AutoReconnectOutcome) -> (BtWorker, Arc<AtomicUsize>) {
    let (backend, reconnect_calls, _, _) = FakeBackend::new(outcome);
    let (_, cmd_rx) = mpsc::channel();
    let (evt_tx, _) = mpsc::channel();
    (
        BtWorker {
            backend: Box::new(backend),
            cmd_rx,
            evt_tx,
            ctrl: Arc::new(SharedControl::new()),
            suspended: false,
            done_tx: None,
            scanning: false,
            scan_started: None,
            scan_poll_interval: SCAN_POLL_INTERVAL,
            last_devices: Vec::new(),
            reconnect: ReconnectState::default(),
            keyboard_nodes_fn: Box::new(Vec::new),
        },
        reconnect_calls,
    )
}

impl BluetoothBackend for FakeBackend {
    fn attach_cancel_flag(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel_flag = Some(cancel);
    }
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        self.refresh_calls.fetch_add(1, Ordering::SeqCst);
        if self.refresh_gate_skip > 0 {
            self.refresh_gate_skip -= 1;
        } else if let Some(mut gate) = self.refresh_gate.take() {
            if let Some(tx) = gate.entered_tx.take() {
                let _ = tx.send(());
            }
            if let Some(rx) = gate.release_rx.take() {
                let _ = rx.recv();
            }
            if let Some(snap) = self.gated_refresh_snapshot.take() {
                return snap;
            }
        }
        BtStatusSnapshot {
            powered: self.powered,
            scanning: self.scanning,
            devices: self.devices.clone(),
            ..BtStatusSnapshot::default()
        }
    }
    fn set_powered(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        self.powered = enabled;
        Ok(())
    }
    fn set_scanning(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        self.scanning = enabled;
        Ok(())
    }
    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, BtErrorKind> {
        self.connect_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(mut gate) = self.connect_gate.take() {
            if let Some(tx) = gate.entered_tx.take() {
                let _ = tx.send(());
            }
            if let Some(rx) = gate.release_rx.take() {
                let _ = rx.recv();
            }
        }
        if let Some(ref err) = self.connect_error {
            return Err(err.clone());
        }
        let mac = self.connect_mac.clone().unwrap_or_else(|| mac.to_string());
        Ok(ConnectOutcome {
            mac: mac.clone(),
            name: Some(mac),
            paired: true,
        })
    }
    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        _fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        self.reconnect_calls.fetch_add(1, Ordering::SeqCst);
        *self.reconnect_mac.lock().unwrap() = Some(mac.to_string());
        if let Some(mut gate) = self.reconnect_gate.take() {
            if let Some(tx) = gate.entered_tx.take() {
                let _ = tx.send(());
            }
            if let Some(rx) = gate.release_rx.take() {
                let _ = rx.recv();
            }
        }
        self.next_outcome.lock().unwrap().clone()
    }
    fn ensure_discoverable_for_reconnect(&mut self) {
        self.ensure_discoverable_calls
            .fetch_add(1, Ordering::SeqCst);
    }
    fn disconnect_device(&mut self, _mac: &str) -> Result<(), BtErrorKind> {
        Ok(())
    }
    fn prepare_suspend(&mut self) {
        self.scanning = false;
        self.suspend_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn on_wake_health_check(&mut self) -> WakeHealthReport {
        self.wake_calls.fetch_add(1, Ordering::SeqCst);
        WakeHealthReport {
            powered: self.powered,
            any_connected: false,
            agent_re_registered: true,
        }
    }
}

#[test]
fn connect_publishes_resolved_mac_instead_of_requested_mac() {
    let (mut backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend.connect_mac = Some("11:22:33:44:55:66".into());
    let reconnect_mac = Arc::clone(&backend.reconnect_mac);
    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::Connect("AA:BB:CC:DD:EE:FF".into()));

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut connected_mac = None;
    while Instant::now() < deadline {
        for ev in svc.poll_events() {
            if let BtEvent::DeviceConnected { mac, .. } = ev {
                connected_mac = Some(mac);
                break;
            }
        }
        if connected_mac.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    assert_eq!(connected_mac.as_deref(), Some("11:22:33:44:55:66"));

    svc.notify_wake(false);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && reconnect_mac.lock().unwrap().is_none() {
        let _ = svc.poll_events();
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        reconnect_mac.lock().unwrap().as_deref(),
        Some("11:22:33:44:55:66")
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn bond_invalid_stops_auto_reconnect_and_emits_event() {
    let (backend, calls, _, _) = FakeBackend::new(AutoReconnectOutcome::BondInvalid {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        reason: "AuthenticationFailed".into(),
    });
    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::AutoReconnect {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        fallback_name: Some("Momoji JIS KB".into()),
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut got_bond_invalid = false;
    while Instant::now() < deadline {
        for ev in svc.poll_events() {
            if let BtEvent::BondInvalid { mac, .. } = ev {
                assert_eq!(mac, "AA:BB:CC:DD:EE:FF");
                got_bond_invalid = true;
            }
        }
        if got_bond_invalid {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(got_bond_invalid);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn hid_not_established_follows_finite_wake_schedule() {
    let (mut worker, calls) = test_worker(AutoReconnectOutcome::HidNotEstablished {
        mac: "AA:BB:CC:DD:EE:FF".into(),
    });
    worker.reconnect.want_mac = Some("AA:BB:CC:DD:EE:FF".into());
    worker.reconnect.begin_schedule(RetrySchedule::Wake);

    worker.run_auto_reconnect(0, "AA:BB:CC:DD:EE:FF", None);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(worker.reconnect.retry_step, 1);
    assert!(worker.reconnect.next_retry_at.is_some());

    worker.reconnect.next_retry_at = None;
    worker.run_auto_reconnect(0, "AA:BB:CC:DD:EE:FF", None);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(worker.reconnect.retry_step, 2);
    assert!(worker.reconnect.next_retry_at.is_some());

    worker.reconnect.next_retry_at = None;
    worker.run_auto_reconnect(0, "AA:BB:CC:DD:EE:FF", None);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(worker.reconnect.next_retry_at.is_none());
    assert_eq!(
        worker.reconnect.want_mac.as_deref(),
        Some("AA:BB:CC:DD:EE:FF")
    );
}

#[test]
fn on_wake_schedules_two_seconds_and_prepare_suspend_preserves_target() {
    let (mut worker, _) = test_worker(AutoReconnectOutcome::NotReady(BtErrorKind::Raw(
        "offline".into(),
    )));
    worker.reconnect.want_mac = Some("AA:BB:CC:DD:EE:FF".into());

    let (ack_tx, _ack_rx) = mpsc::channel();
    let sleep_epoch = worker.ctrl.sleep_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    let cmd_epoch = worker.ctrl.current_cancel_epoch();
    worker.prepare_suspend(
        cmd_epoch,
        sleep_epoch,
        Instant::now() + Duration::from_secs(2),
        ack_tx,
    );
    assert_eq!(
        worker.reconnect.want_mac.as_deref(),
        Some("AA:BB:CC:DD:EE:FF")
    );
    assert!(worker.reconnect.next_retry_at.is_none());

    let wake_epoch = worker.ctrl.sleep_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    worker.on_wake(cmd_epoch, wake_epoch, false);
    let scheduled_at = Instant::now();
    let delay = worker
        .reconnect
        .next_retry_at
        .unwrap()
        .saturating_duration_since(scheduled_at);
    assert!(delay <= Duration::from_secs(2));
    assert!(delay > Duration::from_millis(1_500));
    assert_eq!(worker.reconnect.retry_step, 1);
}

#[test]
fn prepare_suspend_acknowledges_and_on_wake_runs_health_check() {
    let (backend, _, wake_calls, suspend_calls) =
        FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);

    svc.notify_wake(true);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && wake_calls.load(Ordering::SeqCst) == 0 {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn pairing_prompt_enriches_device_name_confirms_cancels_and_clears_on_connect() {
    let (mut backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend.devices = vec![BtDeviceRow {
        mac: "5A:4A:5D:5D:A6:D8".into(),
        name: "WriterDeck KB".into(),
        paired: false,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::Refresh);

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && svc.latest().devices.is_empty() {
        let _ = svc.poll_events();
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(svc.latest().devices.len(), 1);

    let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_cb = Arc::clone(&actions);
    let sink = svc.pairing_sink();
    sink.set_responder(Arc::new(move |action| {
        actions_cb.lock().unwrap().push(action);
    }));

    let prompt_id = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("writerdeck_service_confirm_042815");
    sink.show(PairingPrompt {
        id: prompt_id,
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });

    let events = svc.poll_events();
    assert!(!events.iter().any(|ev| matches!(ev, BtEvent::Notice(_))));
    let changed = events.iter().find_map(|ev| match ev {
        BtEvent::PairingPromptChanged(Some(p)) => Some(p.clone()),
        _ => None,
    });
    let changed = changed.expect("PairingPromptChanged(Some)");
    assert_eq!(changed.device_name, "WriterDeck KB");
    assert!(!changed.confirmed_by_user);

    assert!(svc.confirm_pairing_prompt(prompt_id));
    assert!(!svc.confirm_pairing_prompt(prompt_id));
    assert!(svc.active_pairing_prompt().unwrap().confirmed_by_user);

    assert!(svc.cancel_pairing_prompt(prompt_id));
    assert!(svc.active_pairing_prompt().is_none());
    assert!(!sink.is_active());
    assert!(svc.ctrl().current_cancel_epoch() > 0);
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[
            PairingUiAction::Confirm { prompt_id },
            PairingUiAction::Cancel { prompt_id },
        ]
    );

    // DeviceConnected clears an active prompt and emits PairingPromptChanged(None).
    let prompt_id_2 = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("writerdeck_enter_112233");
    sink.show(PairingPrompt {
        id: prompt_id_2,
        kind: PairingPromptKind::EnterOnKeyboard,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });
    let _ = svc.poll_events();
    assert!(svc.active_pairing_prompt().is_some());

    svc.send(BtCommand::Connect("5A:4A:5D:5D:A6:D8".into()));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_cleared = false;
    let mut saw_connected = false;
    while Instant::now() < deadline && (!saw_cleared || !saw_connected) {
        for ev in svc.poll_events() {
            match ev {
                BtEvent::PairingPromptChanged(None) => saw_cleared = true,
                BtEvent::DeviceConnected { .. } => saw_connected = true,
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(saw_cleared);
    assert!(saw_connected);
    assert!(svc.active_pairing_prompt().is_none());
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn prepare_suspend_ack_timeout_drops_stale_suspend_after_wake() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, wake_calls, suspend_calls) =
        FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::Refresh);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered refresh");

    let ack = svc.prepare_suspend(Duration::from_millis(40));
    assert_eq!(ack, SuspendAck::TimedOut);

    svc.notify_wake(true);
    release_tx.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && wake_calls.load(Ordering::SeqCst) == 0 {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        suspend_calls.load(Ordering::SeqCst),
        0,
        "stale PrepareSuspend from before wake must be skipped"
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn prepare_suspend_cancels_queued_connect_and_skips_stale_error_notice() {
    // Part A: queued Connect behind a busy Refresh is cancelled when PrepareSuspend runs.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, suspend_calls) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let connect_calls = Arc::clone(&backend.connect_calls);
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    let ctrl = Arc::clone(svc.ctrl());
    svc.send(BtCommand::Refresh);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered refresh");

    svc.send(BtCommand::Connect("AA:BB:CC:DD:EE:FF".into()));
    let unblocker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && ctrl.current_sleep_epoch() == 0 {
            thread::sleep(Duration::from_millis(2));
        }
        let _ = release_tx.send(());
    });

    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    unblocker.join().unwrap();
    assert_eq!(connect_calls.load(Ordering::SeqCst), 0);
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);
    let events = svc.poll_events();
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            BtEvent::Notice(
                BtNoticeKind::Connecting { .. }
                    | BtNoticeKind::Connected { .. }
                    | BtNoticeKind::ConnectFailed(_)
                    | BtNoticeKind::ConnectCancelled
            )
        )),
        "unexpected queued connect notice: {:?}",
        events
    );
    svc.shutdown(Duration::from_secs(2));

    // Part B: an in-flight failing Connect interrupted by PrepareSuspend emits no error notice.
    let (c_entered_tx, c_entered_rx) = mpsc::channel();
    let (c_release_tx, c_release_rx) = mpsc::channel();
    let (mut backend2, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend2.connect_error = Some(BtErrorKind::Raw("simulated timeout".into()));
    backend2.connect_gate = Some(Gate {
        entered_tx: Some(c_entered_tx),
        release_rx: Some(c_release_rx),
    });

    let mut svc2 = BluetoothService::spawn(Box::new(backend2), Arc::new(NoopHidProbe));
    let ctrl2 = Arc::clone(svc2.ctrl());
    svc2.send(BtCommand::Connect("AA:BB:CC:DD:EE:FF".into()));
    c_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered connect");

    let unblocker2 = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && ctrl2.current_sleep_epoch() == 0 {
            thread::sleep(Duration::from_millis(2));
        }
        let _ = c_release_tx.send(());
    });

    assert_eq!(
        svc2.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    unblocker2.join().unwrap();
    let events2 = svc2.poll_events();
    assert!(
        !events2
            .iter()
            .any(|ev| matches!(ev, BtEvent::Notice(BtNoticeKind::ConnectFailed(_)))),
        "unexpected stale failure notice after prepare_suspend: {:?}",
        events2
    );
    svc2.shutdown(Duration::from_secs(2));
}

#[test]
fn cancel_op_supersedes_queued_connect_even_while_worker_busy() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let refresh_calls = Arc::clone(&backend.refresh_calls);
    let connect_calls = Arc::clone(&backend.connect_calls);
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::Refresh);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered refresh");

    svc.send(BtCommand::Connect("AA:BB:CC:DD:EE:FF".into()));
    svc.send(BtCommand::CancelOp);
    svc.send(BtCommand::Refresh);
    release_tx.send(()).unwrap();

    // Refresh #1 (1) + skipped Connect (0) + CancelOp status refresh (2) + Refresh #2 (3).
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 3 {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 3);
    assert_eq!(connect_calls.load(Ordering::SeqCst), 0);
    let events = svc.poll_events();
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, BtEvent::Notice(BtNoticeKind::ConnectCancelled))),
        "expected CancelOp notice: {:?}",
        events
    );
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            BtEvent::DeviceConnected { .. }
                | BtEvent::Notice(
                    BtNoticeKind::Connecting { .. }
                        | BtNoticeKind::ConnectFailed(_)
                        | BtNoticeKind::Connected { .. },
                )
        )),
        "queued connect after CancelOp must not run: {:?}",
        events
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn suspended_worker_ignores_stray_evdev_disconnect_until_wake() {
    let (backend, reconnect_calls, wake_calls, suspend_calls) =
        FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let refresh_calls = Arc::clone(&backend.refresh_calls);

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::SetReconnectTarget {
        mac: Some("AA:BB:CC:DD:EE:FF".into()),
        name: Some("KB".into()),
        prefer_live_adoption: false,
    });
    svc.send(BtCommand::NotifyEvdevState { connected: true });
    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);

    // Stray commands arriving while suspended must not call backend or schedule work.
    svc.send(BtCommand::NotifyEvdevState { connected: true });
    svc.send(BtCommand::NotifyEvdevState { connected: false });
    svc.send(BtCommand::Refresh);
    svc.send(BtCommand::AutoReconnect {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        fallback_name: None,
    });

    // Second prepare_suspend serializes through cmd_rx behind the stray commands.
    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert_eq!(reconnect_calls.load(Ordering::SeqCst), 0);
    assert_eq!(wake_calls.load(Ordering::SeqCst), 0);

    svc.notify_wake(false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline
        && (wake_calls.load(Ordering::SeqCst) == 0 || refresh_calls.load(Ordering::SeqCst) == 0)
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
    assert!(refresh_calls.load(Ordering::SeqCst) >= 1);
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn prepare_suspend_is_idempotent_and_cancels_pairing_prompt_without_losing_target() {
    let (backend, _, wake_calls, suspend_calls) =
        FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let reconnect_mac = Arc::clone(&backend.reconnect_mac);

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_cb = Arc::clone(&actions);
    let sink = svc.pairing_sink();
    sink.set_responder(Arc::new(move |action| {
        actions_cb.lock().unwrap().push(action);
    }));

    svc.send(BtCommand::SetReconnectTarget {
        mac: Some("AA:BB:CC:DD:EE:FF".into()),
        name: Some("KB".into()),
        prefer_live_adoption: false,
    });

    let prompt_id = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("kb_suspend_enter_123456");
    sink.show(PairingPrompt {
        id: prompt_id,
        kind: PairingPromptKind::EnterOnKeyboard,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });
    let _ = svc.poll_events();
    assert!(svc.active_pairing_prompt().is_some());
    assert!(sink.is_active());

    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    assert!(svc.active_pairing_prompt().is_none());
    assert!(!sink.is_active());
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[PairingUiAction::Cancel { prompt_id }]
    );
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);

    // Idempotent second call must not re-run backend.prepare_suspend_until.
    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);

    // Reconnect target want_mac was preserved across sleep+prompt cancel and triggers after wake.
    svc.notify_wake(false);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && reconnect_mac.lock().unwrap().is_none() {
        let _ = svc.poll_events();
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        reconnect_mac.lock().unwrap().as_deref(),
        Some("AA:BB:CC:DD:EE:FF")
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn scan_poll_cancelled_by_cancel_op_does_not_publish_stale_snapshot() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend.devices = vec![BtDeviceRow {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        name: "KB".into(),
        paired: false,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    // Skip the ToggleScan publish refresh so the gate fires on the
    // first scan-poll refresh, which returns the cancelled snapshot.
    backend.refresh_gate_skip = 1;
    backend.gated_refresh_snapshot = Some(BtStatusSnapshot {
        powered: false,
        scanning: false,
        devices: Vec::new(),
        ..BtStatusSnapshot::default()
    });
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn_with_scan_poll_interval_for_test(
        Box::new(backend),
        Duration::from_millis(10),
    );
    svc.send(BtCommand::ToggleScan);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered scan-poll refresh");
    // Drain the ToggleScan StatusUpdated so only post-gate events are asserted on.
    let _ = svc.poll_events();

    svc.send(BtCommand::CancelOp);
    release_tx.send(()).unwrap();

    let mut events = Vec::new();
    let mut saw_cancel_notice = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !saw_cancel_notice {
        for ev in svc.poll_events() {
            if matches!(ev, BtEvent::Notice(BtNoticeKind::ConnectCancelled)) {
                saw_cancel_notice = true;
            }
            events.push(ev);
        }
        if !saw_cancel_notice {
            thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(
        saw_cancel_notice,
        "CancelOp must be processed after the gated scan poll: {:?}",
        events
    );
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            BtEvent::StatusUpdated(snap) if !snap.powered && snap.devices.is_empty()
        )),
        "cancelled scan-poll snapshot must not be published: {:?}",
        events
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn scan_poll_cancelled_by_prepare_suspend_does_not_publish_stale_snapshot() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, suspend_calls) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    backend.devices = vec![BtDeviceRow {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        name: "KB".into(),
        paired: false,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    // Skip the ToggleScan publish refresh so the gate fires on the
    // first scan-poll refresh, which returns the cancelled snapshot.
    backend.refresh_gate_skip = 1;
    backend.gated_refresh_snapshot = Some(BtStatusSnapshot {
        powered: false,
        scanning: false,
        devices: Vec::new(),
        ..BtStatusSnapshot::default()
    });
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn_with_scan_poll_interval_for_test(
        Box::new(backend),
        Duration::from_millis(10),
    );
    let ctrl = Arc::clone(svc.ctrl());
    svc.send(BtCommand::ToggleScan);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered scan-poll refresh");
    // Drain the ToggleScan StatusUpdated so only post-gate events are asserted on.
    let _ = svc.poll_events();

    let unblocker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && ctrl.current_sleep_epoch() == 0 {
            thread::sleep(Duration::from_millis(2));
        }
        let _ = release_tx.send(());
    });

    assert_eq!(
        svc.prepare_suspend(Duration::from_secs(2)),
        SuspendAck::Acked
    );
    unblocker.join().unwrap();
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);
    let events = svc.poll_events();
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            BtEvent::StatusUpdated(snap) if !snap.powered && snap.devices.is_empty()
        )),
        "cancelled scan-poll snapshot must not be published: {:?}",
        events
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn shutdown_waits_for_worker_exit() {
    let (mut backend, _, _, suspend_calls) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let dropped = Arc::new(AtomicBool::new(false));
    backend.dropped = Some(Arc::clone(&dropped));

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    let ack = svc.shutdown(Duration::from_secs(2));
    assert_eq!(ack, SuspendAck::Acked);
    assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);
    assert!(
        dropped.load(Ordering::SeqCst),
        "shutdown must wait until worker drops backend (and PairingAgent)"
    );
}

#[test]
fn auto_reconnect_publishes_powered_and_connecting_status_before_blocking_connect() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, _) =
        FakeBackend::new(AutoReconnectOutcome::NotReady(BtErrorKind::Timeout));
    backend.powered = false;
    backend.reconnect_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::AutoReconnect {
        mac: "AA:BB:CC:DD:EE:FF".into(),
        fallback_name: Some("MOBO KB".into()),
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered auto_reconnect_device");

    let events = svc.poll_events();
    let saw_powered_connecting = events.iter().any(|ev| match ev {
        BtEvent::StatusUpdated(snap) => {
            snap.powered && snap.connecting_mac.as_deref() == Some("AA:BB:CC:DD:EE:FF")
        }
        _ => false,
    });
    assert!(
        saw_powered_connecting,
        "expected powered+connecting StatusUpdated before gate release: {:?}",
        events
    );
    release_tx.send(()).unwrap();
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn late_reader_attached_set_reconnect_target_preserves_freshly_connected_mac() {
    let (backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let reconnect_mac = Arc::clone(&backend.reconnect_mac);

    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));
    svc.send(BtCommand::Connect("AA:BB:CC:DD:EE:FF".into()));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut connected = false;
    while Instant::now() < deadline && !connected {
        for ev in svc.poll_events() {
            if matches!(ev, BtEvent::DeviceConnected { .. }) {
                connected = true;
            }
        }
        if !connected {
            thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(connected);

    svc.send(BtCommand::SetReconnectTarget {
        mac: None,
        name: Some("KB".into()),
        prefer_live_adoption: true,
    });
    svc.notify_wake(false);

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && reconnect_mac.lock().unwrap().is_none() {
        let _ = svc.poll_events();
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        reconnect_mac.lock().unwrap().as_deref(),
        Some("AA:BB:CC:DD:EE:FF")
    );
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn unexpected_evdev_disconnect_re_enables_discoverable_for_reconnect() {
    let (backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    let disc_calls = Arc::clone(&backend.ensure_discoverable_calls);
    let mut svc = BluetoothService::spawn(Box::new(backend), Arc::new(NoopHidProbe));

    svc.send(BtCommand::SetReconnectTarget {
        mac: Some("AA:BB:CC:DD:EE:FF".into()),
        name: Some("KB".into()),
        prefer_live_adoption: false,
    });
    svc.send(BtCommand::NotifyEvdevState { connected: true });
    svc.send(BtCommand::NotifyEvdevState { connected: false });
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && disc_calls.load(Ordering::SeqCst) == 0 {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(disc_calls.load(Ordering::SeqCst), 1);

    // Explicit Disconnect clears want_mac, so a subsequent evdev drop must not re-enable.
    svc.send(BtCommand::NotifyEvdevState { connected: true });
    svc.send(BtCommand::Disconnect("AA:BB:CC:DD:EE:FF".into()));
    svc.send(BtCommand::NotifyEvdevState { connected: false });
    let _ = svc.prepare_suspend(Duration::from_secs(2));
    assert_eq!(disc_calls.load(Ordering::SeqCst), 1);
    svc.shutdown(Duration::from_secs(2));
}

#[test]
fn scan_poll_publishes_external_power_off_even_with_empty_device_list() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (mut backend, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
    // Empty device list throughout: only powered/scanning change on the scan poll.
    backend.refresh_gate_skip = 1;
    backend.gated_refresh_snapshot = Some(BtStatusSnapshot {
        powered: false,
        scanning: false,
        devices: Vec::new(),
        ..BtStatusSnapshot::default()
    });
    backend.refresh_gate = Some(Gate {
        entered_tx: Some(entered_tx),
        release_rx: Some(release_rx),
    });

    let mut svc = BluetoothService::spawn_with_scan_poll_interval_for_test(
        Box::new(backend),
        Duration::from_millis(10),
    );
    svc.send(BtCommand::ToggleScan);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered scan-poll refresh");
    // Drain the initial ToggleScan StatusUpdated so we only assert on the poll update.
    let _ = svc.poll_events();
    assert!(svc.latest().powered);
    assert!(svc.latest().scanning);

    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_power_off_update = false;
    while Instant::now() < deadline && !saw_power_off_update {
        for ev in svc.poll_events() {
            if matches!(
                ev,
                BtEvent::StatusUpdated(ref snap)
                    if !snap.powered && !snap.scanning && snap.devices.is_empty()
            ) {
                saw_power_off_update = true;
            }
        }
        if !saw_power_off_update {
            thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(saw_power_off_update);
    assert!(!svc.latest().powered);
    assert!(!svc.latest().scanning);
    svc.shutdown(Duration::from_secs(2));
}
