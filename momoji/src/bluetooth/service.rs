use super::evdev_probe::evdev_keyboard_nodes;
use super::reconnect::{ReconnectState, RetrySchedule};
use super::{
    AutoReconnectOutcome, BluetoothBackend, BtCommand, BtEvent, BtStatusSnapshot, PairingSink,
};
use crate::ui::BtDeviceRow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How often the worker re-reads discovered devices while a scan is running.
const SCAN_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Discovery is stopped automatically after this long to save battery.
const SCAN_MAX_DURATION: Duration = Duration::from_secs(60);
struct BtWorker {
    backend: Box<dyn BluetoothBackend>,
    cmd_rx: mpsc::Receiver<BtCommand>,
    evt_tx: mpsc::Sender<BtEvent>,
    worker_cancel: Arc<AtomicBool>,
    scanning: bool,
    scan_started: Option<Instant>,
    last_devices: Vec<BtDeviceRow>,
    reconnect: ReconnectState,
}

impl BtWorker {
    fn prepare_suspend(&mut self) {
        self.worker_cancel.store(false, Ordering::SeqCst);
        self.reconnect.clear_timer();
        self.scanning = false;
        self.scan_started = None;
        self.backend.prepare_suspend();
    }

    fn on_wake(&mut self, evdev_connected: bool) {
        self.worker_cancel.store(false, Ordering::SeqCst);
        self.reconnect.evdev_connected = evdev_connected;
        let report = self.backend.on_wake_health_check();
        eprintln!(
            "[bt-wake] health: powered={} any_connected={} agent_re_registered={} evdev={}",
            report.powered, report.any_connected, report.agent_re_registered, evdev_connected
        );
        let mut snap = self.backend.refresh_status();
        snap.connecting_mac = None;
        self.publish(snap);
        if evdev_connected && report.powered {
            self.reconnect.clear_timer();
            if !report.any_connected {
                eprintln!(
                    "[bt-wake] uhid active while D-Bus Connected=false (BLE RPA lag?); keeping existing uhid"
                );
            }
        } else if evdev_connected && !report.powered {
            eprintln!(
                "[bt-wake] WARNING: uhid node present while BT Powered=false; scheduling reconnect"
            );
            self.reconnect.evdev_connected = false;
            self.reconnect.begin_schedule(RetrySchedule::Wake);
            self.reconnect.schedule_next(Instant::now());
        } else if self.reconnect.want_mac.is_some() && !self.scanning {
            self.reconnect.begin_schedule(RetrySchedule::Wake);
            if let Some(delay) = self.reconnect.schedule_next(Instant::now()) {
                eprintln!(
                    "[bt-wake] No uhid keyboard on wake; scheduling host reconnect in {}s",
                    delay.as_secs()
                );
            }
        }
    }

    fn publish(&mut self, snap: BtStatusSnapshot) {
        self.scanning = snap.scanning;
        if !self.scanning {
            self.scan_started = None;
        }
        let keyboard_nodes = evdev_keyboard_nodes();
        if let Some(device) = self
            .reconnect
            .adopt_connected_device(&snap.devices, &keyboard_nodes)
        {
            let _ = self.evt_tx.send(BtEvent::DeviceConnected {
                mac: device.mac,
                name: device.name,
                paired: true,
            });
        }
        self.last_devices = snap.devices.clone();
        let _ = self.evt_tx.send(BtEvent::StatusUpdated(snap));
    }

    fn run_auto_reconnect(&mut self, mac: &str, fallback_name: Option<&str>) {
        self.worker_cancel.store(false, Ordering::SeqCst);
        let outcome = self.backend.auto_reconnect_device(mac, fallback_name);
        match outcome {
            AutoReconnectOutcome::Connected {
                mac: resolved_mac,
                outcome,
            } => {
                let name = outcome.name.unwrap_or_else(|| resolved_mac.clone());
                self.reconnect.evdev_connected = true;
                if outcome.paired {
                    self.reconnect.want_mac = Some(resolved_mac.clone());
                    self.reconnect.want_name = Some(name.clone());
                }
                self.reconnect.clear_timer();
                let _ = self.evt_tx.send(BtEvent::DeviceConnected {
                    mac: resolved_mac,
                    name,
                    paired: outcome.paired,
                });
            }
            AutoReconnectOutcome::AlreadyActive => {
                self.reconnect.evdev_connected = true;
                self.reconnect.clear_timer();
            }
            AutoReconnectOutcome::BondInvalid {
                mac: bad_mac,
                reason,
            } => {
                eprintln!(
                    "[bt-retry] Bond invalid for {} ({}); stopping auto-reconnect",
                    bad_mac, reason
                );
                self.reconnect.clear_target();
                let _ = self.evt_tx.send(BtEvent::BondInvalid {
                    mac: bad_mac,
                    reason,
                });
            }
            AutoReconnectOutcome::Cancelled => {
                self.reconnect.clear_timer();
            }
            AutoReconnectOutcome::HidNotEstablished { mac: hid_mac } => {
                if let Some(delay) = self.reconnect.schedule_next(Instant::now()) {
                    eprintln!(
                        "[bt-retry] HID not established for {}; retrying in {}s",
                        hid_mac,
                        delay.as_secs()
                    );
                }
            }
            AutoReconnectOutcome::NotReady(reason) => {
                if let Some(delay) = self.reconnect.schedule_next(Instant::now()) {
                    eprintln!(
                        "[bt-retry] AutoReconnect({}) not ready ({}); next attempt in {}s",
                        mac,
                        reason,
                        delay.as_secs()
                    );
                }
            }
        }
        self.worker_cancel.store(false, Ordering::SeqCst);
        let mut snap = self.backend.refresh_status();
        snap.connecting_mac = None;
        self.publish(snap);
    }

    fn run(mut self) {
        loop {
            // While discovery is active, poll newly discovered devices periodically.
            // Otherwise, wake up only for commands or the next scheduled reconnect backoff.
            let cmd = if self.scanning {
                match self.cmd_rx.recv_timeout(SCAN_POLL_INTERVAL) {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let expired = self
                            .scan_started
                            .map(|t| t.elapsed() >= SCAN_MAX_DURATION)
                            .unwrap_or(false);
                        if expired {
                            let _ = self.backend.set_scanning(false);
                        }
                        let snap = self.backend.refresh_status();
                        self.scanning = snap.scanning;
                        if !self.scanning {
                            self.scan_started = None;
                        }
                        if expired || snap.devices != self.last_devices {
                            self.last_devices = snap.devices.clone();
                            let _ = self.evt_tx.send(BtEvent::StatusUpdated(snap));
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else if let Some(deadline) = self.reconnect.next_retry_at {
                let wait = deadline.saturating_duration_since(Instant::now());
                match self.cmd_rx.recv_timeout(wait) {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        self.reconnect.next_retry_at = None;
                        if !self.reconnect.evdev_connected {
                            if let Some(mac) = self.reconnect.want_mac.clone() {
                                let fallback = self.reconnect.want_name.clone();
                                eprintln!(
                                    "[bt-retry] Executing host reconnect for {} (step={})",
                                    mac, self.reconnect.retry_step
                                );
                                self.run_auto_reconnect(&mac, fallback.as_deref());
                            }
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match self.cmd_rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                }
            };

            match cmd {
                BtCommand::Shutdown => break,
                BtCommand::Refresh => {
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
                BtCommand::SetPowered(on) => {
                    if !on {
                        self.reconnect.clear_target();
                    }
                    let _ = self.evt_tx.send(BtEvent::Notice(if on {
                        "Bluetooth を起動中...".to_string()
                    } else {
                        "Bluetooth を停止中...".to_string()
                    }));
                    if let Err(e) = self.backend.set_powered(on) {
                        let _ = self
                            .evt_tx
                            .send(BtEvent::Notice(format!("BT エラー: {}", e)));
                    }
                    self.worker_cancel.store(false, Ordering::SeqCst);
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
                BtCommand::ToggleScan => {
                    let target = !self.scanning;
                    if target {
                        self.scan_started = Some(Instant::now());
                        self.reconnect.clear_timer();
                    } else {
                        self.scan_started = None;
                    }
                    if let Err(e) = self.backend.set_scanning(target) {
                        let _ = self
                            .evt_tx
                            .send(BtEvent::Notice(format!("スキャン失敗: {}", e)));
                    }
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
                BtCommand::Connect(mac) => {
                    self.worker_cancel.store(false, Ordering::SeqCst);
                    self.reconnect.clear_timer();
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice(format!("接続中 ({})...", mac)));
                    // Show the connecting state in the menu immediately so tapping again can cancel.
                    let mut pre = self.backend.refresh_status();
                    pre.status_text = format!("ペアリング/接続中 ({})...", mac);
                    pre.connecting_mac = Some(mac.clone());
                    let _ = self.evt_tx.send(BtEvent::StatusUpdated(pre));
                    match self.backend.connect_device(&mac) {
                        Ok(outcome) => {
                            let connected_mac = outcome.mac;
                            let name = outcome.name.unwrap_or_else(|| connected_mac.clone());
                            self.reconnect.evdev_connected = true;
                            if outcome.paired {
                                self.reconnect.want_mac = Some(connected_mac.clone());
                                self.reconnect.want_name = Some(name.clone());
                            }
                            self.reconnect.clear_timer();
                            let _ = self.evt_tx.send(BtEvent::DeviceConnected {
                                mac: connected_mac,
                                name: name.clone(),
                                paired: outcome.paired,
                            });
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(format!("接続完了: {}", name)));
                        }
                        Err(e) => {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(format!("接続失敗: {}", e)));
                        }
                    }
                    self.worker_cancel.store(false, Ordering::SeqCst);
                    let mut snap = self.backend.refresh_status();
                    snap.connecting_mac = None;
                    self.publish(snap);
                }
                BtCommand::CancelOp => {
                    self.worker_cancel.store(false, Ordering::SeqCst);
                    self.reconnect.clear_target();
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice("接続を中止しました".to_string()));
                    let mut snap = self.backend.refresh_status();
                    snap.connecting_mac = None;
                    self.publish(snap);
                }
                BtCommand::Disconnect(mac) => {
                    self.worker_cancel.store(false, Ordering::SeqCst);
                    // User explicitly disconnected: stop runtime auto-reconnect so we don't fight them.
                    self.reconnect.clear_target();
                    let _ = self.backend.disconnect_device(&mac);
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
                BtCommand::Remove(mac) => {
                    if self
                        .reconnect
                        .want_mac
                        .as_deref()
                        .map(|m| m.eq_ignore_ascii_case(&mac))
                        .unwrap_or(false)
                    {
                        self.reconnect.clear_target();
                    }
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice(format!("ペア解除中 ({})...", mac)));
                    match self.backend.remove_device(&mac) {
                        Ok(()) => {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice("ペア解除しました".to_string()));
                        }
                        Err(e) => {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(format!("解除失敗: {}", e)));
                        }
                    }
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
                BtCommand::SetReconnectTarget {
                    mac,
                    name,
                    prefer_live_adoption,
                } => {
                    self.reconnect.allow_adopt = mac.is_none() && name.is_some();
                    self.reconnect.prefer_live_adoption = prefer_live_adoption;
                    self.reconnect.want_mac = mac;
                    self.reconnect.want_name = name;
                    if self.reconnect.want_mac.is_none() {
                        self.reconnect.clear_timer();
                    }
                }
                BtCommand::NotifyEvdevState { connected } => {
                    let was_connected = self.reconnect.evdev_connected;
                    self.reconnect.evdev_connected = connected;
                    if connected {
                        if self.reconnect.next_retry_at.is_some() {
                            eprintln!(
                                "[bt-retry] Evdev keyboard became active; cancelling pending host retry"
                            );
                        }
                        self.reconnect.clear_timer();
                    } else if was_connected && !self.scanning {
                        if let Some(mac) = self.reconnect.want_mac.clone() {
                            self.reconnect.begin_schedule(RetrySchedule::Disconnect);
                            if let Some(delay) = self.reconnect.schedule_next(Instant::now()) {
                                eprintln!(
                                    "[bt-retry] Keyboard disconnected; waiting {}s before host reconnect ({})",
                                    delay.as_secs(),
                                    mac
                                );
                            }
                        }
                    }
                }
                BtCommand::AutoReconnect { mac, fallback_name } => {
                    self.reconnect.want_mac = Some(mac.clone());
                    self.reconnect.want_name = fallback_name.clone();
                    self.reconnect.begin_schedule(RetrySchedule::Wake);
                    self.run_auto_reconnect(&mac, fallback_name.as_deref());
                }
                BtCommand::PrepareSuspend(ack_tx) => {
                    // Keep want_mac across suspend, only pause timers & stop discovery.
                    self.prepare_suspend();
                    let _ = ack_tx.send(());
                }
                BtCommand::OnWake { evdev_connected } => {
                    self.on_wake(evdev_connected);
                }
            }
        }
    }
}

/// Non-blocking background worker owning the `BluetoothBackend` so slow D-Bus calls (1-3s)
/// never stall keyboard typing or E-Ink touch responsiveness.
pub struct BluetoothService {
    cmd_tx: mpsc::Sender<BtCommand>,
    evt_rx: mpsc::Receiver<BtEvent>,
    hint_rx: mpsc::Receiver<Option<String>>,
    op_cancel: Arc<AtomicBool>,
    passkey_hint: Option<String>,
    latest: BtStatusSnapshot,
}

impl BluetoothService {
    pub fn spawn(mut backend: Box<dyn BluetoothBackend>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<BtCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<BtEvent>();
        let (hint_tx, hint_rx) = mpsc::channel::<Option<String>>();
        let op_cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&op_cancel);
        backend.attach_pairing_sink(PairingSink {
            tx: Arc::new(Mutex::new(hint_tx)),
        });
        backend.attach_cancel_flag(Arc::clone(&op_cancel));

        let worker = BtWorker {
            backend,
            cmd_rx,
            evt_tx,
            worker_cancel,
            scanning: false,
            scan_started: None,
            last_devices: Vec::new(),
            reconnect: ReconnectState::default(),
        };
        thread::spawn(move || worker.run());

        Self {
            cmd_tx,
            evt_rx,
            hint_rx,
            op_cancel,
            passkey_hint: None,
            latest: BtStatusSnapshot::default(),
        }
    }

    pub fn send(&self, cmd: BtCommand) {
        if matches!(
            cmd,
            BtCommand::CancelOp
                | BtCommand::Disconnect(_)
                | BtCommand::SetPowered(false)
                | BtCommand::PrepareSuspend(_)
                | BtCommand::Shutdown
        ) {
            self.op_cancel.store(true, Ordering::SeqCst);
        }
        let _ = self.cmd_tx.send(cmd);
    }

    /// Synchronously asks the BT worker to stop discovery / cancel in-flight D-Bus ops
    /// before entering kernel suspend-to-RAM, bounded by `timeout`.
    pub fn prepare_suspend(&self, timeout: Duration) -> bool {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.send(BtCommand::PrepareSuspend(ack_tx));
        let acked = ack_rx.recv_timeout(timeout).is_ok();
        eprintln!(
            "[bt-suspend] prepare_suspend acked={} (timeout={}ms)",
            acked,
            timeout.as_millis()
        );
        acked
    }

    pub fn poll_events(&mut self) -> Vec<BtEvent> {
        let mut out = Vec::new();

        // Pairing prompts from the D-Bus agent thread (passkey / confirmation code).
        let mut hint_changed = false;
        while let Ok(hint) = self.hint_rx.try_recv() {
            if let Some(ref text) = hint {
                out.push(BtEvent::Notice(text.clone()));
            }
            self.passkey_hint = hint;
            hint_changed = true;
        }

        while let Ok(ev) = self.evt_rx.try_recv() {
            match ev {
                BtEvent::StatusUpdated(mut snap) => {
                    snap.passkey_hint = self.passkey_hint.clone();
                    self.latest = snap.clone();
                    out.push(BtEvent::StatusUpdated(snap));
                }
                BtEvent::DeviceConnected { .. } => {
                    // Pairing finished: drop the passkey banner.
                    self.passkey_hint = None;
                    self.latest.passkey_hint = None;
                    out.push(ev);
                }
                other => out.push(other),
            }
        }

        if hint_changed {
            self.latest.passkey_hint = self.passkey_hint.clone();
            out.push(BtEvent::StatusUpdated(self.latest.clone()));
        }
        out
    }

    pub fn latest(&self) -> &BtStatusSnapshot {
        &self.latest
    }

    pub fn was_activated(&self) -> bool {
        self.latest.was_activated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::{ConnectOutcome, WakeHealthReport};
    use std::sync::atomic::AtomicUsize;

    struct FakeBackend {
        powered: bool,
        scanning: bool,
        reconnect_calls: Arc<AtomicUsize>,
        wake_calls: Arc<AtomicUsize>,
        suspend_calls: Arc<AtomicUsize>,
        next_outcome: Arc<Mutex<AutoReconnectOutcome>>,
        connect_mac: Option<String>,
        reconnect_mac: Arc<Mutex<Option<String>>>,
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
                next_outcome: Arc::new(Mutex::new(outcome)),
                connect_mac: None,
                reconnect_mac: Arc::new(Mutex::new(None)),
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
                worker_cancel: Arc::new(AtomicBool::new(false)),
                scanning: false,
                scan_started: None,
                last_devices: Vec::new(),
                reconnect: ReconnectState::default(),
            },
            reconnect_calls,
        )
    }

    impl BluetoothBackend for FakeBackend {
        fn refresh_status(&mut self) -> BtStatusSnapshot {
            BtStatusSnapshot {
                powered: self.powered,
                scanning: self.scanning,
                ..BtStatusSnapshot::default()
            }
        }
        fn set_powered(&mut self, enabled: bool) -> Result<(), String> {
            self.powered = enabled;
            Ok(())
        }
        fn set_scanning(&mut self, enabled: bool) -> Result<(), String> {
            self.scanning = enabled;
            Ok(())
        }
        fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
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
            self.next_outcome.lock().unwrap().clone()
        }
        fn disconnect_device(&mut self, _mac: &str) -> Result<(), String> {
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
        let mut svc = BluetoothService::spawn(Box::new(backend));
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

        svc.send(BtCommand::OnWake {
            evdev_connected: false,
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && reconnect_mac.lock().unwrap().is_none() {
            let _ = svc.poll_events();
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            reconnect_mac.lock().unwrap().as_deref(),
            Some("11:22:33:44:55:66")
        );
        svc.send(BtCommand::Shutdown);
    }

    #[test]
    fn bond_invalid_stops_auto_reconnect_and_emits_event() {
        let (backend, calls, _, _) = FakeBackend::new(AutoReconnectOutcome::BondInvalid {
            mac: "AA:BB:CC:DD:EE:FF".into(),
            reason: "AuthenticationFailed".into(),
        });
        let mut svc = BluetoothService::spawn(Box::new(backend));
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
        svc.send(BtCommand::Shutdown);
    }

    #[test]
    fn hid_not_established_follows_finite_wake_schedule() {
        let (mut worker, calls) = test_worker(AutoReconnectOutcome::HidNotEstablished {
            mac: "AA:BB:CC:DD:EE:FF".into(),
        });
        worker.reconnect.want_mac = Some("AA:BB:CC:DD:EE:FF".into());
        worker.reconnect.begin_schedule(RetrySchedule::Wake);

        worker.run_auto_reconnect("AA:BB:CC:DD:EE:FF", None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(worker.reconnect.retry_step, 1);
        assert!(worker.reconnect.next_retry_at.is_some());

        worker.reconnect.next_retry_at = None;
        worker.run_auto_reconnect("AA:BB:CC:DD:EE:FF", None);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(worker.reconnect.retry_step, 2);
        assert!(worker.reconnect.next_retry_at.is_some());

        worker.reconnect.next_retry_at = None;
        worker.run_auto_reconnect("AA:BB:CC:DD:EE:FF", None);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(worker.reconnect.next_retry_at.is_none());
        assert_eq!(
            worker.reconnect.want_mac.as_deref(),
            Some("AA:BB:CC:DD:EE:FF")
        );
    }

    #[test]
    fn on_wake_schedules_two_seconds_and_prepare_suspend_preserves_target() {
        let (mut worker, _) = test_worker(AutoReconnectOutcome::NotReady("offline".into()));
        worker.reconnect.want_mac = Some("AA:BB:CC:DD:EE:FF".into());

        worker.prepare_suspend();
        assert_eq!(
            worker.reconnect.want_mac.as_deref(),
            Some("AA:BB:CC:DD:EE:FF")
        );
        assert!(worker.reconnect.next_retry_at.is_none());

        worker.on_wake(false);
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
        let svc = BluetoothService::spawn(Box::new(backend));
        assert!(svc.prepare_suspend(Duration::from_secs(2)));
        assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);

        svc.send(BtCommand::OnWake {
            evdev_connected: true,
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && wake_calls.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
        svc.send(BtCommand::Shutdown);
    }
}
