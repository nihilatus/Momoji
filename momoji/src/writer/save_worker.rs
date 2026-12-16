//! Single background autosave thread.
//!
//! The worker owns no editor state: it receives one self-contained
//! [`SaveJob`] carrying up to three independent parts — a draft snapshot
//! write, a learned-frequency bytes write, and a config bytes write —
//! executes them in draft → learning → config order, and reports each
//! part's `io::Result` back through a single [`SaveJobDone`]. At most
//! one job is in flight at a time; callers gate submission on
//! [`BackgroundSaveWorker::is_busy`] and drain completions before any
//! synchronous save or draft switch.

use crate::config::AppConfig;
use crate::sys_util::write_atomic_bytes;
use crate::writer::cjk_rules::TextMetrics;
use crate::writer::drafts::{write_snapshot_to_disk, StreamingWriteOutcome, StreamingWriteRequest};
use crate::writer::paragraph_tree::{DocHash, DocumentSnapshot, SnapshotDiff};
use crate::writer::wal;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

/// How a draft part must be persisted (Phase 2).
pub(crate) enum DraftWriteMode {
    FullCompact {
        request: StreamingWriteRequest,
    },
    WalOrCompact {
        prev_snapshot: DocumentSnapshot,
        base_byte_len: u64,
        base_doc_hash: DocHash,
        next_lsn: u64,
        wal_bytes_so_far: u64,
        max_wal_bytes: u64,
        fallback_request: StreamingWriteRequest,
    },
}

/// What the worker actually did for a draft part.
#[derive(Debug)]
pub(crate) enum DraftWriteOutcome {
    Compacted(StreamingWriteOutcome),
    WalAppended { new_lsn: u64, new_wal_bytes: u64 },
    ClearedToBase,
    NoChange,
}

pub(crate) struct DraftSavePart {
    pub draft_id: String,
    pub doc_generation: u64,
    pub content_state_id: u64,
    pub metrics: TextMetrics,
    pub title_preview: String,
    pub snapshot: DocumentSnapshot,
    pub mode: DraftWriteMode,
}

#[derive(Debug)]
pub(crate) struct DraftSaveDone {
    pub draft_id: String,
    pub doc_generation: u64,
    pub content_state_id: u64,
    pub metrics: TextMetrics,
    pub title_preview: String,
    pub snapshot: DocumentSnapshot,
    pub result: io::Result<DraftWriteOutcome>,
}

fn compact_fallback(
    request: &StreamingWriteRequest,
    draft_id: &str,
) -> io::Result<DraftWriteOutcome> {
    let outcome = write_snapshot_to_disk(request)?;
    let _ = wal::remove_wal_file(&request.drafts_dir, draft_id);
    Ok(DraftWriteOutcome::Compacted(outcome))
}

fn execute_draft_part(part: DraftSavePart) -> DraftSaveDone {
    let DraftSavePart {
        draft_id,
        doc_generation,
        content_state_id,
        metrics,
        title_preview,
        snapshot,
        mode,
    } = part;
    let result = match mode {
        DraftWriteMode::FullCompact { request } => compact_fallback(&request, &draft_id),
        DraftWriteMode::WalOrCompact {
            prev_snapshot,
            base_byte_len,
            base_doc_hash,
            next_lsn,
            wal_bytes_so_far,
            max_wal_bytes,
            fallback_request,
        } => {
            let cur_byte_len = snapshot.byte_len() as u64;
            let cur_hash = snapshot.doc_hash();
            if cur_byte_len == base_byte_len && cur_hash == base_doc_hash {
                // Undone back to the on-disk base: drop the WAL, write nothing.
                let _ = wal::remove_wal_file(&fallback_request.drafts_dir, &draft_id);
                Ok(DraftWriteOutcome::ClearedToBase)
            } else {
                let remaining = max_wal_bytes.saturating_sub(wal_bytes_so_far);
                let remaining_usize = usize::try_from(remaining).unwrap_or(usize::MAX);
                match prev_snapshot.diff_to(&snapshot, remaining_usize) {
                    SnapshotDiff::Identical => Ok(DraftWriteOutcome::NoChange),
                    SnapshotDiff::TooLarge => compact_fallback(&fallback_request, &draft_id),
                    SnapshotDiff::Ops(ops) => {
                        let visible =
                            u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX);
                        let genko = u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX);
                        let encoded = wal::encode_wal_frame(
                            wal::WAL_EPOCH,
                            next_lsn,
                            &ops,
                            cur_byte_len,
                            cur_hash,
                            visible,
                            genko,
                        );
                        let within_budget = match &encoded {
                            Ok(frame) => wal_bytes_so_far
                                .checked_add(frame.len() as u64)
                                .is_some_and(|total| total <= max_wal_bytes),
                            Err(_) => false,
                        };
                        if within_budget {
                            match wal::append_wal_frame(
                                &fallback_request.drafts_dir,
                                &draft_id,
                                wal::WAL_EPOCH,
                                base_byte_len,
                                base_doc_hash,
                                next_lsn,
                                &ops,
                                cur_byte_len,
                                cur_hash,
                                visible,
                                genko,
                            ) {
                                Ok(new_wal_bytes) => Ok(DraftWriteOutcome::WalAppended {
                                    new_lsn: next_lsn,
                                    new_wal_bytes,
                                }),
                                Err(_) => compact_fallback(&fallback_request, &draft_id),
                            }
                        } else {
                            compact_fallback(&fallback_request, &draft_id)
                        }
                    }
                }
            }
        }
    };
    DraftSaveDone {
        draft_id,
        doc_generation,
        content_state_id,
        metrics,
        title_preview,
        snapshot,
        result,
    }
}

#[derive(Debug)]
pub(crate) struct LearningSavePart {
    pub path: PathBuf,
    pub revision: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct LearningSaveDone {
    pub path: PathBuf,
    pub revision: u64,
    pub result: io::Result<()>,
}

#[derive(Debug)]
pub(crate) struct ConfigSavePart {
    pub path: PathBuf,
    pub saved_config: AppConfig,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct ConfigSaveDone {
    pub path: PathBuf,
    pub saved_config: AppConfig,
    pub result: io::Result<()>,
}

pub(crate) struct SaveJob {
    pub draft: Option<DraftSavePart>,
    pub learning: Option<LearningSavePart>,
    pub config: Option<ConfigSavePart>,
}

pub(crate) struct SaveJobDone {
    pub draft: Option<DraftSaveDone>,
    pub learning: Option<LearningSaveDone>,
    pub config: Option<ConfigSaveDone>,
}

enum SaveWorkerCmd {
    Write(Box<SaveJob>),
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
                        SaveWorkerCmd::Write(boxed_job) => {
                            let job = *boxed_job;
                            // Each part runs (and fails) independently:
                            // a draft failure never skips the auxiliary
                            // learning/config writes in the same job.
                            let draft = job.draft.map(execute_draft_part);
                            let learning = job.learning.map(|part| {
                                let result = write_atomic_bytes(&part.path, &part.bytes);
                                LearningSaveDone {
                                    path: part.path,
                                    revision: part.revision,
                                    result,
                                }
                            });
                            let config = job.config.map(|part| {
                                let result = write_atomic_bytes(&part.path, &part.bytes);
                                ConfigSaveDone {
                                    path: part.path,
                                    saved_config: part.saved_config,
                                    result,
                                }
                            });
                            let done = SaveJobDone {
                                draft,
                                learning,
                                config,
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
            .map(|tx| tx.send(SaveWorkerCmd::Write(Box::new(job))).is_ok())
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
