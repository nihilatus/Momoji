//! Single background autosave thread.
//!
//! The worker owns no editor state: it receives a self-contained
//! [`StreamingWriteRequest`] (built around an O(1) `DocumentSnapshot`) plus
//! the metrics/title captured on the main thread, performs the streaming
//! disk write, and reports back through a channel. At most one job is in
//! flight at a time; callers gate submission on [`BackgroundSaveWorker::is_busy`]
//! and drain completions before any synchronous save or draft switch.

use crate::writer::cjk_rules::TextMetrics;
use crate::writer::drafts::{write_snapshot_to_disk, StreamingWriteOutcome, StreamingWriteRequest};
use std::io;
use std::sync::mpsc;
use std::thread;

pub(crate) struct SaveJob {
    pub draft_id: String,
    pub doc_generation: u64,
    pub content_state_id: u64,
    pub metrics: TextMetrics,
    pub title_preview: String,
    pub request: StreamingWriteRequest,
}

pub(crate) struct SaveJobDone {
    pub draft_id: String,
    pub doc_generation: u64,
    pub content_state_id: u64,
    pub metrics: TextMetrics,
    pub title_preview: String,
    pub result: io::Result<StreamingWriteOutcome>,
}

enum SaveWorkerCmd {
    Write(SaveJob),
    Shutdown,
}

pub(crate) struct BackgroundSaveWorker {
    cmd_tx: Option<mpsc::Sender<SaveWorkerCmd>>,
    done_rx: Option<mpsc::Receiver<SaveJobDone>>,
    handle: Option<thread::JoinHandle<()>>,
    busy: bool,
}

impl BackgroundSaveWorker {
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SaveWorkerCmd>();
        let (done_tx, done_rx) = mpsc::channel::<SaveJobDone>();
        let handle = thread::Builder::new()
            .name("momoji-save".to_string())
            .spawn(move || {
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        SaveWorkerCmd::Write(job) => {
                            let result = write_snapshot_to_disk(&job.request);
                            let done = SaveJobDone {
                                draft_id: job.draft_id,
                                doc_generation: job.doc_generation,
                                content_state_id: job.content_state_id,
                                metrics: job.metrics,
                                title_preview: job.title_preview,
                                result,
                            };
                            if done_tx.send(done).is_err() {
                                break;
                            }
                        }
                        SaveWorkerCmd::Shutdown => break,
                    }
                }
            })
            .expect("failed to spawn momoji-save worker thread");
        Self {
            cmd_tx: Some(cmd_tx),
            done_rx: Some(done_rx),
            handle: Some(handle),
            busy: false,
        }
    }

    pub fn submit(&mut self, job: SaveJob) {
        debug_assert!(!self.busy, "save worker accepts one in-flight job");
        let sent = self
            .cmd_tx
            .as_ref()
            .map(|tx| tx.send(SaveWorkerCmd::Write(job)).is_ok())
            .unwrap_or(false);
        self.busy = sent;
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn try_recv_done(&mut self) -> Option<SaveJobDone> {
        if !self.busy {
            return None;
        }
        match self.done_rx.as_ref()?.try_recv() {
            Ok(done) => {
                self.busy = false;
                Some(done)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                // Worker thread died without reporting; never stay busy.
                self.busy = false;
                None
            }
        }
    }

    /// Blocks until the single in-flight job completes (synchronization fence
    /// used before synchronous saves / draft switches / shutdown).
    pub fn wait_done(&mut self) -> Option<SaveJobDone> {
        if !self.busy {
            return None;
        }
        let done = self.done_rx.as_ref()?.recv().ok();
        self.busy = false;
        done
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(SaveWorkerCmd::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.busy = false;
    }
}

impl Drop for BackgroundSaveWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}
