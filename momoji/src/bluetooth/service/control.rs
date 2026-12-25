use super::super::BtCommand;
use crate::kernel::SysfsKeyboardNode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

pub(super) struct SharedControl {
    lock: Mutex<()>,
    cancel_epoch: AtomicU64,
    pub(super) sleep_epoch: AtomicU64,
    pub(super) backend_cancel: Arc<AtomicBool>,
}

impl SharedControl {
    pub(super) fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            cancel_epoch: AtomicU64::new(0),
            sleep_epoch: AtomicU64::new(0),
            backend_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn enqueue(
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

    pub(super) fn enqueue_prepare_suspend(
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

    pub(super) fn enqueue_wake(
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

    pub(super) fn begin_cancellable_op(&self, cmd_epoch: u64) -> bool {
        let _guard = self.lock.lock().unwrap();
        if self.cancel_epoch.load(Ordering::SeqCst) > cmd_epoch {
            return false;
        }
        self.backend_cancel.store(false, Ordering::SeqCst);
        true
    }

    pub(super) fn is_superseded(&self, cmd_epoch: u64) -> bool {
        self.cancel_epoch.load(Ordering::SeqCst) > cmd_epoch
    }

    pub(super) fn current_sleep_epoch(&self) -> u64 {
        self.sleep_epoch.load(Ordering::SeqCst)
    }

    pub(super) fn current_cancel_epoch(&self) -> u64 {
        self.cancel_epoch.load(Ordering::SeqCst)
    }
}

pub(super) struct QueuedCommand {
    pub(super) cmd_epoch: u64,
    pub(super) cmd: BtCommand,
}

pub(super) type KeyboardNodesProvider = Box<dyn Fn() -> Vec<SysfsKeyboardNode> + Send>;
