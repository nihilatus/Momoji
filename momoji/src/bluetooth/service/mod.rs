mod control;
mod worker;
mod worker_commands;

#[cfg(test)]
use super::reconnect::{ReconnectState, RetrySchedule};
#[cfg(test)]
use super::AutoReconnectOutcome;
use super::{
    BluetoothBackend, BtCommand, BtEvent, BtStatusSnapshot, PairingSink, PairingUiAction,
    SuspendAck,
};
use crate::kernel::{BtDeviceRow, HidProbe, PairingPrompt, PairingPromptKind, SysfsKeyboardNode};
use control::{KeyboardNodesProvider, QueuedCommand, SharedControl};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use worker::BtWorker;

/// How often the worker re-reads discovered devices while a scan is running.
const SCAN_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Discovery is stopped automatically after this long to save battery.
const SCAN_MAX_DURATION: Duration = Duration::from_secs(60);
const WORKER_SHUTDOWN_WAIT: Duration = Duration::from_millis(500);

struct ActiveWorker {
    cmd_tx: mpsc::Sender<QueuedCommand>,
    evt_rx: mpsc::Receiver<BtEvent>,
    prompt_rx: mpsc::Receiver<Option<PairingPrompt>>,
    ctrl: Arc<SharedControl>,
    worker_done_rx: mpsc::Receiver<()>,
}

/// Non-blocking background worker owning the `BluetoothBackend` so slow D-Bus calls (1-3s)
/// never stall keyboard typing or E-Ink touch responsiveness.
pub struct BluetoothService {
    worker: Option<ActiveWorker>,
    pairing_sink: PairingSink,
    last_suspend_acked: bool,
    pairing_prompt: Option<PairingPrompt>,
    latest: BtStatusSnapshot,
}

impl BluetoothService {
    /// Creates a permanently disabled Bluetooth service backed by [`super::NullBluetoothBackend`]
    /// semantics: zero background threads, zero D-Bus connections, and no-op command/suspend hooks.
    pub fn disabled() -> Self {
        let (prompt_tx, _prompt_rx) = mpsc::channel();
        Self {
            worker: None,
            pairing_sink: PairingSink::new(prompt_tx),
            last_suspend_acked: true,
            pairing_prompt: None,
            latest: BtStatusSnapshot::default(),
        }
    }

    pub fn spawn(backend: Box<dyn BluetoothBackend>, hid_probe: Arc<dyn HidProbe>) -> Self {
        Self::spawn_inner(
            backend,
            Box::new(move || hid_probe.external_keyboard_nodes()),
        )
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
        Self::spawn_inner_with_scan_poll_interval(backend, Box::new(Vec::new), scan_poll_interval)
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

        let worker = BtWorker::new(
            backend,
            cmd_rx,
            evt_tx,
            Arc::clone(&ctrl),
            done_tx,
            scan_poll_interval,
            keyboard_nodes_fn,
        );
        thread::spawn(move || worker.run());

        Self {
            worker: Some(ActiveWorker {
                cmd_tx,
                evt_rx,
                prompt_rx,
                ctrl,
                worker_done_rx,
            }),
            pairing_sink,
            last_suspend_acked: true,
            pairing_prompt: None,
            latest: BtStatusSnapshot::default(),
        }
    }

    pub fn pairing_sink(&self) -> PairingSink {
        self.pairing_sink.clone()
    }

    #[cfg(test)]
    fn ctrl(&self) -> &Arc<SharedControl> {
        &self.worker.as_ref().expect("active worker").ctrl
    }

    pub fn send(&self, cmd: BtCommand) {
        let Some(worker) = self.worker.as_ref() else {
            return;
        };
        let cancels = matches!(
            cmd,
            BtCommand::CancelOp
                | BtCommand::Disconnect(_)
                | BtCommand::SetPowered(false)
                | BtCommand::PrepareSuspend { .. }
                | BtCommand::Shutdown
        );
        let _ = worker.ctrl.enqueue(&worker.cmd_tx, cmd, cancels);
    }

    /// Synchronously asks the BT worker to stop discovery / cancel in-flight D-Bus ops
    /// before entering kernel suspend-to-RAM, bounded by `timeout`.
    pub fn prepare_suspend(&mut self, timeout: Duration) -> SuspendAck {
        let Some(worker) = self.worker.as_ref() else {
            self.last_suspend_acked = true;
            return SuspendAck::Acked;
        };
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
        let ack = match worker
            .ctrl
            .enqueue_prepare_suspend(&worker.cmd_tx, deadline, ack_tx)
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
        let Some(worker) = self.worker.as_ref() else {
            self.last_suspend_acked = true;
            return;
        };
        let cancel_late_suspend = !self.last_suspend_acked;
        self.last_suspend_acked = true;

        self.pairing_prompt = None;
        self.pairing_sink.mark_inactive();
        self.latest.pairing_prompt = None;
        self.latest.scanning = false;
        self.latest.connecting_mac = None;

        while worker.prompt_rx.try_recv().is_ok() {}
        while let Ok(ev) = worker.evt_rx.try_recv() {
            if let BtEvent::StatusUpdated(mut snap) = ev {
                snap.was_activated |= self.latest.was_activated;
                snap.scanning = false;
                snap.connecting_mac = None;
                snap.pairing_prompt = None;
                self.latest = snap;
            }
        }

        let sleep_epoch =
            worker
                .ctrl
                .enqueue_wake(&worker.cmd_tx, evdev_connected, cancel_late_suspend);
        eprintln!(
            "[bt-wake] Scheduled OnWake (sleep_epoch={}, evdev={}, cancel_late_suspend={})",
            sleep_epoch, evdev_connected, cancel_late_suspend
        );
    }

    /// Gracefully prepares Bluetooth for sleep (idempotent if already suspended) and waits
    /// briefly for the worker thread to drop `PairingAgent` before process exit.
    pub fn shutdown(&mut self, suspend_timeout: Duration) -> SuspendAck {
        if self.worker.is_none() {
            return SuspendAck::Acked;
        }
        let ack = self.prepare_suspend(suspend_timeout);
        self.send(BtCommand::Shutdown);
        let exited = self
            .worker
            .as_ref()
            .is_some_and(|w| w.worker_done_rx.recv_timeout(WORKER_SHUTDOWN_WAIT).is_ok());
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
        prompt.summary = crate::kernel::PairingSummaryKind::ConfirmConfirmed;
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
        let Some(worker) = self.worker.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();

        // Pairing prompts from the D-Bus agent thread (passkey / confirmation code).
        let mut prompt_changed = false;
        while let Ok(incoming) = worker.prompt_rx.try_recv() {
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

        while let Ok(ev) = worker.evt_rx.try_recv() {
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
mod tests;
