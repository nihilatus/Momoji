use super::super::reconnect::{ReconnectState, RetrySchedule};
use super::super::{AutoReconnectOutcome, BluetoothBackend, BtEvent, BtStatusSnapshot};
use super::control::{KeyboardNodesProvider, QueuedCommand, SharedControl};
use super::SCAN_MAX_DURATION;
use crate::kernel::BtDeviceRow;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub(super) struct BtWorker {
    pub(super) backend: Box<dyn BluetoothBackend>,
    pub(super) cmd_rx: mpsc::Receiver<QueuedCommand>,
    pub(super) evt_tx: mpsc::Sender<BtEvent>,
    pub(super) ctrl: Arc<SharedControl>,
    pub(super) suspended: bool,
    pub(super) done_tx: Option<mpsc::Sender<()>>,
    pub(super) scanning: bool,
    pub(super) scan_started: Option<Instant>,
    pub(super) scan_poll_interval: Duration,
    pub(super) last_devices: Vec<BtDeviceRow>,
    pub(super) reconnect: ReconnectState,
    pub(super) keyboard_nodes_fn: KeyboardNodesProvider,
}

impl BtWorker {
    pub(super) fn new(
        backend: Box<dyn BluetoothBackend>,
        cmd_rx: mpsc::Receiver<QueuedCommand>,
        evt_tx: mpsc::Sender<BtEvent>,
        ctrl: Arc<SharedControl>,
        done_tx: mpsc::Sender<()>,
        scan_poll_interval: Duration,
        keyboard_nodes_fn: KeyboardNodesProvider,
    ) -> Self {
        Self {
            backend,
            cmd_rx,
            evt_tx,
            ctrl,
            suspended: false,
            done_tx: Some(done_tx),
            scanning: false,
            scan_started: None,
            scan_poll_interval,
            last_devices: Vec::new(),
            reconnect: ReconnectState::default(),
            keyboard_nodes_fn,
        }
    }

    pub(super) fn prepare_suspend(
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

    pub(super) fn on_wake(&mut self, cmd_epoch: u64, sleep_epoch: u64, evdev_connected: bool) {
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

    pub(super) fn publish(&mut self, snap: BtStatusSnapshot) {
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

    pub(super) fn run_auto_reconnect(
        &mut self,
        cmd_epoch: u64,
        mac: &str,
        fallback_name: Option<&str>,
    ) {
        if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
            return;
        }
        let mut pre = self.backend.refresh_status();
        if self.ctrl.is_superseded(cmd_epoch) {
            self.reconnect.clear_timer();
            return;
        }
        let display = fallback_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(mac);
        let outcome = if !pre.powered && !self.reconnect.evdev_connected {
            pre.status = crate::kernel::BtStatusKind::PoweringOnFor {
                display: display.to_string(),
            };
            pre.connecting_mac = Some(mac.to_string());
            let _ = self.evt_tx.send(BtEvent::StatusUpdated(pre));
            match self.backend.set_powered(true) {
                Ok(()) => {
                    if self.ctrl.is_superseded(cmd_epoch) {
                        self.reconnect.clear_timer();
                        return;
                    }
                    let mut powered_snap = self.backend.refresh_status();
                    if self.ctrl.is_superseded(cmd_epoch) {
                        self.reconnect.clear_timer();
                        return;
                    }
                    powered_snap.status = crate::kernel::BtStatusKind::AutoReconnecting {
                        display: display.to_string(),
                    };
                    powered_snap.connecting_mac = Some(mac.to_string());
                    let _ = self.evt_tx.send(BtEvent::StatusUpdated(powered_snap));
                    self.backend.auto_reconnect_device(mac, fallback_name)
                }
                Err(e) => AutoReconnectOutcome::NotReady(e),
            }
        } else {
            pre.status = crate::kernel::BtStatusKind::AutoReconnecting {
                display: display.to_string(),
            };
            pre.connecting_mac = Some(mac.to_string());
            let _ = self.evt_tx.send(BtEvent::StatusUpdated(pre));
            self.backend.auto_reconnect_device(mac, fallback_name)
        };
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

    pub(super) fn run(mut self) {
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
                        if expired
                            || !snap.scanning
                            || !snap.powered
                            || snap.devices != self.last_devices
                        {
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

            if !self.handle_command(queued) {
                break;
            }
        }

        drop(self.backend);
        if let Some(tx) = self.done_tx.take() {
            let _ = tx.send(());
        }
    }
}
