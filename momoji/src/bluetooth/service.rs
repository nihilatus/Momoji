use super::reconnect::{ReconnectState, RetrySchedule};
use super::{
    AutoReconnectOutcome, BluetoothBackend, BtCommand, BtDeviceRow, BtEvent, BtStatusSnapshot,
    PairingPrompt, PairingPromptKind, PairingSink, PairingUiAction, SuspendAck,
};
use crate::input::{uhid_keyboard_nodes, SysfsKeyboardNode};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How often the worker re-reads discovered devices while a scan is running.
const SCAN_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Discovery is stopped automatically after this long to save battery.
const SCAN_MAX_DURATION: Duration = Duration::from_secs(60);
const WORKER_SHUTDOWN_WAIT: Duration = Duration::from_millis(500);

struct SharedControl {
    lock: Mutex<()>,
    cancel_epoch: AtomicU64,
    sleep_epoch: AtomicU64,
    backend_cancel: Arc<AtomicBool>,
}

impl SharedControl {
    fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            cancel_epoch: AtomicU64::new(0),
            sleep_epoch: AtomicU64::new(0),
            backend_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn enqueue(
        &self,
        tx: &mpsc::Sender<QueuedCommand>,
        cmd: BtCommand,
        cancels_in_flight: bool,
    ) -> bool {
        let _guard = self.lock.lock().unwrap();
        let cmd_epoch = if cancels_in_flight {
            self.backend_cancel.store(true, Ordering::SeqCst);
            self.cancel_epoch.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            self.cancel_epoch.load(Ordering::SeqCst)
        };
        tx.send(QueuedCommand { cmd_epoch, cmd }).is_ok()
    }

    fn enqueue_prepare_suspend(
        &self,
        tx: &mpsc::Sender<QueuedCommand>,
        deadline: Instant,
        ack_tx: mpsc::Sender<()>,
    ) -> Result<u64, ()> {
        let _guard = self.lock.lock().unwrap();
        let sleep_epoch = self.sleep_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let cmd_epoch = self.cancel_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.backend_cancel.store(true, Ordering::SeqCst);
        tx.send(QueuedCommand {
            cmd_epoch,
            cmd: BtCommand::PrepareSuspend {
                sleep_epoch,
                deadline,
                ack_tx,
            },
        })
        .map(|()| sleep_epoch)
        .map_err(|_| ())
    }

    fn enqueue_wake(
        &self,
        tx: &mpsc::Sender<QueuedCommand>,
        evdev_connected: bool,
        cancel_late_suspend: bool,
    ) -> u64 {
        let _guard = self.lock.lock().unwrap();
        let sleep_epoch = self.sleep_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let cmd_epoch = if cancel_late_suspend {
            self.backend_cancel.store(true, Ordering::SeqCst);
            self.cancel_epoch.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            self.cancel_epoch.load(Ordering::SeqCst)
        };
        let _ = tx.send(QueuedCommand {
            cmd_epoch,
            cmd: BtCommand::OnWake {
                sleep_epoch,
                evdev_connected,
            },
        });
        sleep_epoch
    }

    fn begin_cancellable_op(&self, cmd_epoch: u64) -> bool {
        let _guard = self.lock.lock().unwrap();
        if self.cancel_epoch.load(Ordering::SeqCst) > cmd_epoch {
            return false;
        }
        self.backend_cancel.store(false, Ordering::SeqCst);
        true
    }

    fn is_superseded(&self, cmd_epoch: u64) -> bool {
        self.cancel_epoch.load(Ordering::SeqCst) > cmd_epoch
    }

    fn current_sleep_epoch(&self) -> u64 {
        self.sleep_epoch.load(Ordering::SeqCst)
    }

    fn current_cancel_epoch(&self) -> u64 {
        self.cancel_epoch.load(Ordering::SeqCst)
    }
}

struct QueuedCommand {
    cmd_epoch: u64,
    cmd: BtCommand,
}

type KeyboardNodesProvider = Box<dyn Fn() -> Vec<SysfsKeyboardNode> + Send>;

struct BtWorker {
    backend: Box<dyn BluetoothBackend>,
    cmd_rx: mpsc::Receiver<QueuedCommand>,
    evt_tx: mpsc::Sender<BtEvent>,
    ctrl: Arc<SharedControl>,
    suspended: bool,
    done_tx: Option<mpsc::Sender<()>>,
    scanning: bool,
    scan_started: Option<Instant>,
    scan_poll_interval: Duration,
    last_devices: Vec<BtDeviceRow>,
    reconnect: ReconnectState,
    keyboard_nodes_fn: KeyboardNodesProvider,
}

impl BtWorker {
    fn prepare_suspend(
        &mut self,
        cmd_epoch: u64,
        sleep_epoch: u64,
        deadline: Instant,
        ack_tx: mpsc::Sender<()>,
    ) {
        let current_sleep = self.ctrl.current_sleep_epoch();
        if current_sleep != sleep_epoch {
            eprintln!(
                "[bt-suspend] Skipping stale PrepareSuspend (epoch={}, current={})",
                sleep_epoch, current_sleep
            );
            return;
        }
        if self.suspended {
            eprintln!("[bt-suspend] Already suspended; acknowledging immediately");
            let _ = ack_tx.send(());
            return;
        }

        self.suspended = true;
        self.scanning = false;
        self.scan_started = None;
        self.reconnect.clear_timer();
        self.reconnect.evdev_connected = false;

        if self.ctrl.begin_cancellable_op(cmd_epoch)
            && self.ctrl.current_sleep_epoch() == sleep_epoch
        {
            self.backend.prepare_suspend_until(deadline);
        }
        let _ = ack_tx.send(());
    }

    fn on_wake(&mut self, cmd_epoch: u64, sleep_epoch: u64, evdev_connected: bool) {
        let current_sleep = self.ctrl.current_sleep_epoch();
        if current_sleep != sleep_epoch {
            eprintln!(
                "[bt-wake] Skipping stale OnWake (epoch={}, current={})",
                sleep_epoch, current_sleep
            );
            return;
        }

        self.suspended = false;
        self.scanning = false;
        self.scan_started = None;
        self.reconnect.evdev_connected = evdev_connected;

        if !self.ctrl.begin_cancellable_op(cmd_epoch) {
            return;
        }
        let report = self.backend.on_wake_health_check();
        if self.ctrl.is_superseded(cmd_epoch) || self.ctrl.current_sleep_epoch() != sleep_epoch {
            return;
        }
        eprintln!(
            "[bt-wake] health: powered={} any_connected={} agent_re_registered={} evdev={}",
            report.powered, report.any_connected, report.agent_re_registered, evdev_connected
        );
        let mut snap = self.backend.refresh_status();
        if self.ctrl.is_superseded(cmd_epoch) || self.ctrl.current_sleep_epoch() != sleep_epoch {
            return;
        }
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
        let keyboard_nodes = (self.keyboard_nodes_fn)();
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

    fn run_auto_reconnect(&mut self, cmd_epoch: u64, mac: &str, fallback_name: Option<&str>) {
        if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
            return;
        }
        let outcome = self.backend.auto_reconnect_device(mac, fallback_name);
        if self.ctrl.is_superseded(cmd_epoch) {
            self.reconnect.clear_timer();
            return;
        }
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
        if !self.ctrl.is_superseded(cmd_epoch) {
            let mut snap = self.backend.refresh_status();
            snap.connecting_mac = None;
            self.publish(snap);
        }
    }

    fn run(mut self) {
        loop {
            // While suspended, block solely on incoming commands (never poll scan or wake retries).
            // While discovery is active, poll newly discovered devices periodically.
            // Otherwise, wake up only for commands or the next scheduled reconnect backoff.
            let queued = if self.suspended {
                match self.cmd_rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                }
            } else if self.scanning {
                let cmd_epoch = self.ctrl.current_cancel_epoch();
                match self.cmd_rx.recv_timeout(self.scan_poll_interval) {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !self.ctrl.begin_cancellable_op(cmd_epoch) {
                            continue;
                        }
                        let expired = self
                            .scan_started
                            .map(|t| t.elapsed() >= SCAN_MAX_DURATION)
                            .unwrap_or(false);
                        if expired {
                            let _ = self.backend.set_scanning(false);
                            if self.ctrl.is_superseded(cmd_epoch) {
                                continue;
                            }
                        }
                        let snap = self.backend.refresh_status();
                        if self.ctrl.is_superseded(cmd_epoch) {
                            continue;
                        }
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
                                let cmd_epoch = self.ctrl.current_cancel_epoch();
                                eprintln!(
                                    "[bt-retry] Executing host reconnect for {} (step={})",
                                    mac, self.reconnect.retry_step
                                );
                                self.run_auto_reconnect(cmd_epoch, &mac, fallback.as_deref());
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

            let cmd_epoch = queued.cmd_epoch;
            match queued.cmd {
                BtCommand::Shutdown => break,
                BtCommand::Refresh => {
                    if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let snap = self.backend.refresh_status();
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        self.publish(snap);
                    }
                }
                BtCommand::SetPowered(on) => {
                    if !on {
                        self.reconnect.clear_target();
                    } else if self.suspended {
                        continue;
                    }
                    if !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let _ = self.evt_tx.send(BtEvent::Notice(if on {
                        "Bluetooth を起動中...".to_string()
                    } else {
                        "Bluetooth を停止中...".to_string()
                    }));
                    if let Err(e) = self.backend.set_powered(on) {
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(format!("BT エラー: {}", e)));
                        }
                    }
                    if !self.suspended && !self.ctrl.is_superseded(cmd_epoch) {
                        let snap = self.backend.refresh_status();
                        self.publish(snap);
                    }
                }
                BtCommand::ToggleScan => {
                    if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let target = !self.scanning;
                    if target {
                        self.scan_started = Some(Instant::now());
                        self.reconnect.clear_timer();
                    } else {
                        self.scan_started = None;
                    }
                    if let Err(e) = self.backend.set_scanning(target) {
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(format!("スキャン失敗: {}", e)));
                        }
                    }
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        let snap = self.backend.refresh_status();
                        self.publish(snap);
                    }
                }
                BtCommand::Connect(mac) => {
                    if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    self.reconnect.clear_timer();
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice(format!("接続中 ({})...", mac)));
                    // Show the connecting state in the menu immediately so tapping again can cancel.
                    let mut pre = self.backend.refresh_status();
                    if self.ctrl.is_superseded(cmd_epoch) {
                        continue;
                    }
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
                            if !self.ctrl.is_superseded(cmd_epoch) {
                                let _ = self
                                    .evt_tx
                                    .send(BtEvent::Notice(format!("接続完了: {}", name)));
                            }
                        }
                        Err(e) => {
                            if !self.ctrl.is_superseded(cmd_epoch) {
                                let _ = self
                                    .evt_tx
                                    .send(BtEvent::Notice(format!("接続失敗: {}", e)));
                            }
                        }
                    }
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        let mut snap = self.backend.refresh_status();
                        snap.connecting_mac = None;
                        self.publish(snap);
                    }
                }
                BtCommand::CancelOp => {
                    self.reconnect.clear_target();
                    if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice("接続を中止しました".to_string()));
                    let mut snap = self.backend.refresh_status();
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        snap.connecting_mac = None;
                        self.publish(snap);
                    }
                }
                BtCommand::Disconnect(mac) => {
                    // User explicitly disconnected: stop runtime auto-reconnect so we don't fight them.
                    self.reconnect.clear_target();
                    if !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let _ = self.backend.disconnect_device(&mac);
                    if !self.suspended && !self.ctrl.is_superseded(cmd_epoch) {
                        let snap = self.backend.refresh_status();
                        self.publish(snap);
                    }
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
                    if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                        continue;
                    }
                    let _ = self
                        .evt_tx
                        .send(BtEvent::Notice(format!("ペア解除中 ({})...", mac)));
                    match self.backend.remove_device(&mac) {
                        Ok(()) => {
                            if !self.ctrl.is_superseded(cmd_epoch) {
                                let _ = self
                                    .evt_tx
                                    .send(BtEvent::Notice("ペア解除しました".to_string()));
                            }
                        }
                        Err(e) => {
                            if !self.ctrl.is_superseded(cmd_epoch) {
                                let _ = self
                                    .evt_tx
                                    .send(BtEvent::Notice(format!("解除失敗: {}", e)));
                            }
                        }
                    }
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        let snap = self.backend.refresh_status();
                        self.publish(snap);
                    }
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
                    if connected || self.suspended || self.ctrl.is_superseded(cmd_epoch) {
                        if connected && self.reconnect.next_retry_at.is_some() {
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
                    if self.suspended {
                        continue;
                    }
                    self.reconnect.want_mac = Some(mac.clone());
                    self.reconnect.want_name = fallback_name.clone();
                    self.reconnect.begin_schedule(RetrySchedule::Wake);
                    self.run_auto_reconnect(cmd_epoch, &mac, fallback_name.as_deref());
                }
                BtCommand::PrepareSuspend {
                    sleep_epoch,
                    deadline,
                    ack_tx,
                } => {
                    // Keep want_mac across suspend, only pause timers & stop discovery.
                    self.prepare_suspend(cmd_epoch, sleep_epoch, deadline, ack_tx);
                }
                BtCommand::OnWake {
                    sleep_epoch,
                    evdev_connected,
                } => {
                    self.on_wake(cmd_epoch, sleep_epoch, evdev_connected);
                }
            }
        }

        drop(self.backend);
        if let Some(tx) = self.done_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Non-blocking background worker owning the `BluetoothBackend` so slow D-Bus calls (1-3s)
/// never stall keyboard typing or E-Ink touch responsiveness.
pub struct BluetoothService {
    cmd_tx: mpsc::Sender<QueuedCommand>,
    evt_rx: mpsc::Receiver<BtEvent>,
    prompt_rx: mpsc::Receiver<Option<PairingPrompt>>,
    pairing_sink: PairingSink,
    ctrl: Arc<SharedControl>,
    last_suspend_acked: bool,
    worker_done_rx: mpsc::Receiver<()>,
    pairing_prompt: Option<PairingPrompt>,
    latest: BtStatusSnapshot,
}

impl BluetoothService {
    pub fn spawn(backend: Box<dyn BluetoothBackend>) -> Self {
        Self::spawn_inner(backend, Box::new(uhid_keyboard_nodes))
    }

    pub fn spawn_with_keyboard_nodes<F>(
        backend: Box<dyn BluetoothBackend>,
        keyboard_nodes: F,
    ) -> Self
    where
        F: Fn() -> Vec<SysfsKeyboardNode> + Send + 'static,
    {
        Self::spawn_inner(backend, Box::new(keyboard_nodes))
    }

    fn spawn_inner(
        backend: Box<dyn BluetoothBackend>,
        keyboard_nodes_fn: KeyboardNodesProvider,
    ) -> Self {
        Self::spawn_inner_with_scan_poll_interval(backend, keyboard_nodes_fn, SCAN_POLL_INTERVAL)
    }

    #[cfg(test)]
    fn spawn_with_scan_poll_interval_for_test(
        backend: Box<dyn BluetoothBackend>,
        scan_poll_interval: Duration,
    ) -> Self {
        Self::spawn_inner_with_scan_poll_interval(
            backend,
            Box::new(uhid_keyboard_nodes),
            scan_poll_interval,
        )
    }

    fn spawn_inner_with_scan_poll_interval(
        mut backend: Box<dyn BluetoothBackend>,
        keyboard_nodes_fn: KeyboardNodesProvider,
        scan_poll_interval: Duration,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<QueuedCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<BtEvent>();
        let (prompt_tx, prompt_rx) = mpsc::channel::<Option<PairingPrompt>>();
        let (done_tx, worker_done_rx) = mpsc::channel::<()>();
        let ctrl = Arc::new(SharedControl::new());
        let pairing_sink = PairingSink::new(prompt_tx);
        backend.attach_pairing_sink(pairing_sink.clone());
        backend.attach_cancel_flag(Arc::clone(&ctrl.backend_cancel));

        let worker = BtWorker {
            backend,
            cmd_rx,
            evt_tx,
            ctrl: Arc::clone(&ctrl),
            suspended: false,
            done_tx: Some(done_tx),
            scanning: false,
            scan_started: None,
            scan_poll_interval,
            last_devices: Vec::new(),
            reconnect: ReconnectState::default(),
            keyboard_nodes_fn,
        };
        thread::spawn(move || worker.run());

        Self {
            cmd_tx,
            evt_rx,
            prompt_rx,
            pairing_sink,
            ctrl,
            last_suspend_acked: true,
            worker_done_rx,
            pairing_prompt: None,
            latest: BtStatusSnapshot::default(),
        }
    }

    pub fn pairing_sink(&self) -> PairingSink {
        self.pairing_sink.clone()
    }

    pub fn send(&self, cmd: BtCommand) {
        let cancels = matches!(
            cmd,
            BtCommand::CancelOp
                | BtCommand::Disconnect(_)
                | BtCommand::SetPowered(false)
                | BtCommand::PrepareSuspend { .. }
                | BtCommand::Shutdown
        );
        let _ = self.ctrl.enqueue(&self.cmd_tx, cmd, cancels);
    }

    /// Synchronously asks the BT worker to stop discovery / cancel in-flight D-Bus ops
    /// before entering kernel suspend-to-RAM, bounded by `timeout`.
    pub fn prepare_suspend(&mut self, timeout: Duration) -> SuspendAck {
        if let Some(prompt) = self.pairing_prompt.take() {
            self.pairing_sink
                .dispatch_ui_action(PairingUiAction::Cancel {
                    prompt_id: prompt.id,
                });
        }
        self.pairing_sink.mark_inactive();
        self.latest.pairing_prompt = None;
        self.latest.scanning = false;
        self.latest.connecting_mac = None;

        let deadline = Instant::now() + timeout;
        let (ack_tx, ack_rx) = mpsc::channel();
        let ack = match self
            .ctrl
            .enqueue_prepare_suspend(&self.cmd_tx, deadline, ack_tx)
        {
            Err(()) => SuspendAck::WorkerStopped,
            Ok(_) => match ack_rx.recv_timeout(timeout) {
                Ok(()) => SuspendAck::Acked,
                Err(mpsc::RecvTimeoutError::Timeout) => SuspendAck::TimedOut,
                Err(mpsc::RecvTimeoutError::Disconnected) => SuspendAck::WorkerStopped,
            },
        };
        self.last_suspend_acked = ack == SuspendAck::Acked;
        eprintln!(
            "[bt-suspend] prepare_suspend result={:?} (timeout={}ms)",
            ack,
            timeout.as_millis()
        );
        ack
    }

    /// Transitions the Bluetooth service and worker out of suspend, invalidating any stale
    /// pre-wake `PrepareSuspend` commands and draining pre-sleep UI notices/prompts.
    pub fn notify_wake(&mut self, evdev_connected: bool) {
        let cancel_late_suspend = !self.last_suspend_acked;
        self.last_suspend_acked = true;

        self.pairing_prompt = None;
        self.pairing_sink.mark_inactive();
        self.latest.pairing_prompt = None;
        self.latest.scanning = false;
        self.latest.connecting_mac = None;

        while self.prompt_rx.try_recv().is_ok() {}
        while let Ok(ev) = self.evt_rx.try_recv() {
            if let BtEvent::StatusUpdated(mut snap) = ev {
                snap.was_activated |= self.latest.was_activated;
                snap.scanning = false;
                snap.connecting_mac = None;
                snap.pairing_prompt = None;
                self.latest = snap;
            }
        }

        let sleep_epoch =
            self.ctrl
                .enqueue_wake(&self.cmd_tx, evdev_connected, cancel_late_suspend);
        eprintln!(
            "[bt-wake] Scheduled OnWake (sleep_epoch={}, evdev={}, cancel_late_suspend={})",
            sleep_epoch, evdev_connected, cancel_late_suspend
        );
    }

    /// Gracefully prepares Bluetooth for sleep (idempotent if already suspended) and waits
    /// briefly for the worker thread to drop `PairingAgent` before process exit.
    pub fn shutdown(&mut self, suspend_timeout: Duration) -> SuspendAck {
        let ack = self.prepare_suspend(suspend_timeout);
        self.send(BtCommand::Shutdown);
        let exited = self
            .worker_done_rx
            .recv_timeout(WORKER_SHUTDOWN_WAIT)
            .is_ok();
        eprintln!("[bt-shutdown] suspend={:?} worker_exited={}", ack, exited);
        ack
    }

    pub fn active_pairing_prompt(&self) -> Option<&PairingPrompt> {
        self.pairing_prompt.as_ref()
    }

    pub fn notify_pairing_prompt_rendered(&self, prompt_id: u64) {
        if self
            .pairing_prompt
            .as_ref()
            .is_some_and(|p| p.id == prompt_id)
        {
            self.pairing_sink
                .dispatch_ui_action(PairingUiAction::Rendered { prompt_id });
        }
    }

    pub fn confirm_pairing_prompt(&mut self, prompt_id: u64) -> bool {
        let Some(prompt) = self.pairing_prompt.as_mut() else {
            return false;
        };
        if prompt.id != prompt_id
            || prompt.kind != PairingPromptKind::ConfirmPasskey
            || prompt.confirmed_by_user
        {
            return false;
        }
        prompt.confirmed_by_user = true;
        prompt.summary = "確認済：相手側でペアリング完了をお待ちください...".to_string();
        self.latest.pairing_prompt = Some(prompt.clone());
        self.pairing_sink
            .dispatch_ui_action(PairingUiAction::Confirm { prompt_id });
        true
    }

    pub fn cancel_pairing_prompt(&mut self, prompt_id: u64) -> bool {
        if !self
            .pairing_prompt
            .as_ref()
            .is_some_and(|p| p.id == prompt_id)
        {
            return false;
        }
        self.pairing_sink
            .dispatch_ui_action(PairingUiAction::Cancel { prompt_id });
        self.pairing_sink.mark_inactive();
        self.pairing_prompt = None;
        self.latest.pairing_prompt = None;
        self.send(BtCommand::CancelOp);
        true
    }

    fn enrich_prompt_device_name(prompt: &mut PairingPrompt, devices: &[BtDeviceRow]) -> bool {
        let Some(dev_name) = devices
            .iter()
            .find(|d| d.mac.eq_ignore_ascii_case(&prompt.device_mac))
            .map(|d| d.name.trim())
            .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(&prompt.device_mac))
        else {
            return false;
        };
        if prompt.device_name != dev_name {
            prompt.device_name = dev_name.to_string();
            true
        } else {
            false
        }
    }

    pub fn poll_events(&mut self) -> Vec<BtEvent> {
        let mut out = Vec::new();

        // Pairing prompts from the D-Bus agent thread (passkey / confirmation code).
        let mut prompt_changed = false;
        while let Ok(incoming) = self.prompt_rx.try_recv() {
            let next_prompt = incoming.map(|mut prompt| {
                Self::enrich_prompt_device_name(&mut prompt, &self.latest.devices);
                if let Some(prev) = self.pairing_prompt.as_ref() {
                    if prev.id == prompt.id && prev.confirmed_by_user {
                        prompt.confirmed_by_user = true;
                        prompt.summary = prev.summary.clone();
                    }
                }
                prompt
            });
            if self.pairing_prompt != next_prompt {
                self.pairing_prompt = next_prompt;
                prompt_changed = true;
            }
        }

        while let Ok(ev) = self.evt_rx.try_recv() {
            match ev {
                BtEvent::StatusUpdated(mut snap) => {
                    if let Some(ref mut prompt) = self.pairing_prompt {
                        if Self::enrich_prompt_device_name(prompt, &snap.devices) {
                            prompt_changed = true;
                        }
                    }
                    snap.pairing_prompt = self.pairing_prompt.clone();
                    self.latest = snap.clone();
                    out.push(BtEvent::StatusUpdated(snap));
                }
                BtEvent::DeviceConnected { .. } => {
                    // Pairing finished: drop the pairing modal.
                    if self.pairing_prompt.take().is_some() {
                        self.pairing_sink.mark_inactive();
                        self.latest.pairing_prompt = None;
                        prompt_changed = false;
                        out.push(BtEvent::PairingPromptChanged(None));
                    }
                    out.push(ev);
                }
                other => out.push(other),
            }
        }

        if prompt_changed {
            self.latest.pairing_prompt = self.pairing_prompt.clone();
            out.push(BtEvent::PairingPromptChanged(self.pairing_prompt.clone()));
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
        connect_error: Option<String>,
        reconnect_mac: Arc<Mutex<Option<String>>>,
        devices: Vec<BtDeviceRow>,
        cancel_flag: Option<Arc<AtomicBool>>,
        refresh_gate: Option<Gate>,
        refresh_gate_skip: usize,
        gated_refresh_snapshot: Option<BtStatusSnapshot>,
        connect_gate: Option<Gate>,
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
                keyboard_nodes_fn: Box::new(uhid_keyboard_nodes),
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
        fn set_powered(&mut self, enabled: bool) -> Result<(), String> {
            self.powered = enabled;
            Ok(())
        }
        fn set_scanning(&mut self, enabled: bool) -> Result<(), String> {
            self.scanning = enabled;
            Ok(())
        }
        fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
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
        let (mut worker, _) = test_worker(AutoReconnectOutcome::NotReady("offline".into()));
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
        let mut svc = BluetoothService::spawn(Box::new(backend));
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
        let mut svc = BluetoothService::spawn(Box::new(backend));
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
            summary: fixture.summary,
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
        assert!(svc.ctrl.current_cancel_epoch() > 0);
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
            summary: fixture.summary,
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

        let mut svc = BluetoothService::spawn(Box::new(backend));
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
        let (mut backend, _, _, suspend_calls) =
            FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
        let connect_calls = Arc::clone(&backend.connect_calls);
        backend.refresh_gate = Some(Gate {
            entered_tx: Some(entered_tx),
            release_rx: Some(release_rx),
        });

        let mut svc = BluetoothService::spawn(Box::new(backend));
        let ctrl = Arc::clone(&svc.ctrl);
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
            !events
                .iter()
                .any(|ev| matches!(ev, BtEvent::Notice(msg) if msg.contains("接続"))),
            "unexpected queued connect notice: {:?}",
            events
        );
        svc.shutdown(Duration::from_secs(2));

        // Part B: an in-flight failing Connect interrupted by PrepareSuspend emits no error notice.
        let (c_entered_tx, c_entered_rx) = mpsc::channel();
        let (c_release_tx, c_release_rx) = mpsc::channel();
        let (mut backend2, _, _, _) = FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
        backend2.connect_error = Some("simulated timeout".into());
        backend2.connect_gate = Some(Gate {
            entered_tx: Some(c_entered_tx),
            release_rx: Some(c_release_rx),
        });

        let mut svc2 = BluetoothService::spawn(Box::new(backend2));
        let ctrl2 = Arc::clone(&svc2.ctrl);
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
                .any(|ev| matches!(ev, BtEvent::Notice(msg) if msg.contains("接続失敗"))),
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

        let mut svc = BluetoothService::spawn(Box::new(backend));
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
                .any(|ev| matches!(ev, BtEvent::Notice(msg) if msg == "接続を中止しました")),
            "expected CancelOp notice: {:?}",
            events
        );
        assert!(
            !events.iter().any(|ev| match ev {
                BtEvent::DeviceConnected { .. } => true,
                BtEvent::Notice(msg) => {
                    msg.contains("接続中") || msg.contains("接続失敗") || msg.contains("接続完了")
                }
                _ => false,
            }),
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

        let mut svc = BluetoothService::spawn(Box::new(backend));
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

        let mut svc = BluetoothService::spawn(Box::new(backend));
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
            summary: fixture.summary,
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
                if matches!(ev, BtEvent::Notice(ref msg) if msg == "接続を中止しました") {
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
        let (mut backend, _, _, suspend_calls) =
            FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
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
        let ctrl = Arc::clone(&svc.ctrl);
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
        let (mut backend, _, _, suspend_calls) =
            FakeBackend::new(AutoReconnectOutcome::AlreadyActive);
        let dropped = Arc::new(AtomicBool::new(false));
        backend.dropped = Some(Arc::clone(&dropped));

        let mut svc = BluetoothService::spawn(Box::new(backend));
        let ack = svc.shutdown(Duration::from_secs(2));
        assert_eq!(ack, SuspendAck::Acked);
        assert_eq!(suspend_calls.load(Ordering::SeqCst), 1);
        assert!(
            dropped.load(Ordering::SeqCst),
            "shutdown must wait until worker drops backend (and PairingAgent)"
        );
    }
}
