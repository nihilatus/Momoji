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

use crate::sys_util::write_atomic_bytes;
use crate::writer::buffer::PendingBlockSwap;
use crate::writer::cjk_rules::TextMetrics;
use crate::writer::drafts::{write_snapshot_to_disk, StreamingWriteOutcome, StreamingWriteRequest};
use crate::writer::paragraph_tree::{DocHash, DocumentSnapshot, SnapshotDiff};
use crate::writer::wal::{self, WalOp};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

/// How a draft part must be persisted (Phase 3 slab lifecycle).
pub(crate) enum DraftWriteMode {
    FullCompact {
        request: StreamingWriteRequest,
        keep_slab_on_compact: bool,
        wal_epoch: u64,
        slab_capacity: u64,
    },
    WalOrCompact {
        prev_snapshot: DocumentSnapshot,
        base_byte_len: u64,
        base_doc_hash: DocHash,
        next_lsn: u64,
        wal_epoch: u64,
        write_offset: u64,
        slab_capacity: u64,
        pending_swaps: Vec<PendingBlockSwap>,
        keep_slab_on_compact: bool,
        fallback_request: StreamingWriteRequest,
    },
}

/// What the worker actually did for a draft part.
#[derive(Debug)]
pub(crate) enum DraftWriteOutcome {
    Compacted {
        outcome: StreamingWriteOutcome,
        slab_state: Option<(u64, u64)>,
    },
    WalAppended {
        wal_epoch: u64,
        new_lsn: u64,
        new_write_offset: u64,
        slab_capacity: u64,
    },
    ClearedToBase,
    NoChange,
}

#[derive(Debug)]
pub(crate) enum BuildOpsResult {
    Identical,
    Ops(Vec<WalOp>),
    TooLarge,
}

/// Builds the WAL op list transforming `prev_snapshot` into
/// `cur_snapshot`, threading any recorded whole-section
/// `SwapBlocks` ops through the chain in order. Each ordinary
/// segment is a normal snapshot diff; the cumulative inserted-byte
/// budget is shared across all segments, so any `TooLarge` step
/// aborts the whole build (caller falls back to compaction).
pub(crate) fn build_ops_with_swaps(
    prev_snapshot: &DocumentSnapshot,
    cur_snapshot: &DocumentSnapshot,
    pending_swaps: &[PendingBlockSwap],
    max_inserted_bytes: usize,
) -> BuildOpsResult {
    fn append_segment(
        ops: &mut Vec<WalOp>,
        remaining: &mut usize,
        from: &DocumentSnapshot,
        to: &DocumentSnapshot,
    ) -> Result<(), ()> {
        match from.diff_to(to, *remaining) {
            SnapshotDiff::Identical => Ok(()),
            SnapshotDiff::TooLarge => Err(()),
            SnapshotDiff::Ops(byte_ops) => {
                for op in byte_ops {
                    *remaining = remaining.saturating_sub(op.inserted.len());
                    ops.push(WalOp::Replace(op));
                }
                Ok(())
            }
        }
    }
    if pending_swaps.is_empty() {
        return match prev_snapshot.diff_to(cur_snapshot, max_inserted_bytes) {
            SnapshotDiff::Identical => BuildOpsResult::Identical,
            SnapshotDiff::TooLarge => BuildOpsResult::TooLarge,
            SnapshotDiff::Ops(byte_ops) => {
                BuildOpsResult::Ops(byte_ops.into_iter().map(WalOp::Replace).collect())
            }
        };
    }
    let mut ops: Vec<WalOp> = Vec::new();
    let mut remaining = max_inserted_bytes;
    let mut cursor = prev_snapshot.clone();
    for swap in pending_swaps {
        if append_segment(&mut ops, &mut remaining, &cursor, &swap.before_snapshot).is_err() {
            return BuildOpsResult::TooLarge;
        }
        ops.push(WalOp::SwapBlocks(swap.op));
        cursor = swap.after_snapshot.clone();
    }
    if append_segment(&mut ops, &mut remaining, &cursor, cur_snapshot).is_err() {
        return BuildOpsResult::TooLarge;
    }
    if ops.is_empty() {
        BuildOpsResult::Identical
    } else {
        BuildOpsResult::Ops(ops)
    }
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

/// Background compaction: write the main file atomically, then flip
/// the slab superblock in place for the next epoch when keeping the
/// slab (zero FAT delete/create churn). Any flip failure degrades to
/// removing the slab file.
fn compact_and_cycle_slab(
    request: &StreamingWriteRequest,
    draft_id: &str,
    snapshot: &DocumentSnapshot,
    keep_slab_on_compact: bool,
    wal_epoch: u64,
    slab_capacity: u64,
) -> io::Result<DraftWriteOutcome> {
    let outcome = write_snapshot_to_disk(request)?;
    if keep_slab_on_compact && wal_epoch >= 1 && snapshot.byte_len() > wal::WAL_MIN_FILE_BYTES {
        if let Some(next_epoch) = wal_epoch.checked_add(1) {
            let flip = wal::reset_slab_in_place(
                &request.drafts_dir,
                draft_id,
                next_epoch,
                slab_capacity,
                u64::try_from(snapshot.byte_len()).unwrap_or(u64::MAX),
                snapshot.doc_hash(),
            );
            match flip {
                Ok(()) => {
                    return Ok(DraftWriteOutcome::Compacted {
                        outcome,
                        slab_state: Some((next_epoch, slab_capacity)),
                    });
                }
                Err(err) => {
                    eprintln!(
                        "[wal] Slab epoch flip failed for {}: {}; removing slab",
                        draft_id, err
                    );
                }
            }
        }
    }
    let _ = wal::remove_wal_file(&request.drafts_dir, draft_id);
    Ok(DraftWriteOutcome::Compacted {
        outcome,
        slab_state: None,
    })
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
        DraftWriteMode::FullCompact {
            request,
            keep_slab_on_compact,
            wal_epoch,
            slab_capacity,
        } => compact_and_cycle_slab(
            &request,
            &draft_id,
            &snapshot,
            keep_slab_on_compact,
            wal_epoch,
            slab_capacity,
        ),
        DraftWriteMode::WalOrCompact {
            prev_snapshot,
            base_byte_len,
            base_doc_hash,
            next_lsn,
            wal_epoch,
            write_offset,
            slab_capacity,
            pending_swaps,
            keep_slab_on_compact,
            fallback_request,
        } => {
            let cur_byte_len = u64::try_from(snapshot.byte_len()).unwrap_or(u64::MAX);
            let cur_hash = snapshot.doc_hash();
            if cur_byte_len == base_byte_len && cur_hash == base_doc_hash {
                // Undone back to the on-disk base: drop the slab, write nothing.
                let _ = wal::remove_wal_file(&fallback_request.drafts_dir, &draft_id);
                Ok(DraftWriteOutcome::ClearedToBase)
            } else {
                let initialize_slab = wal_epoch == 0;
                let active_epoch = if initialize_slab { 1 } else { wal_epoch };
                let max_inserted = usize::try_from(slab_capacity.saturating_sub(write_offset))
                    .unwrap_or(usize::MAX);
                let compact = |request: &StreamingWriteRequest| {
                    compact_and_cycle_slab(
                        request,
                        &draft_id,
                        &snapshot,
                        keep_slab_on_compact,
                        wal_epoch,
                        slab_capacity,
                    )
                };
                match build_ops_with_swaps(&prev_snapshot, &snapshot, &pending_swaps, max_inserted)
                {
                    BuildOpsResult::Identical => Ok(DraftWriteOutcome::NoChange),
                    BuildOpsResult::TooLarge => compact(&fallback_request),
                    BuildOpsResult::Ops(ops) => {
                        let visible =
                            u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX);
                        let genko = u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX);
                        // Encode exactly once; the same bytes are
                        // measured against the slab fit and written.
                        match wal::encode_wal_frame(
                            active_epoch,
                            next_lsn,
                            &ops,
                            cur_byte_len,
                            cur_hash,
                            visible,
                            genko,
                        ) {
                            Ok(encoded)
                                if write_offset
                                    .checked_add(encoded.len() as u64)
                                    .is_some_and(|end| end <= slab_capacity) =>
                            {
                                match wal::write_slab_frame(&wal::WriteSlabFrameArgs {
                                    drafts_dir: &fallback_request.drafts_dir,
                                    draft_id: &draft_id,
                                    wal_epoch: active_epoch,
                                    slab_capacity,
                                    base_byte_len,
                                    base_doc_hash,
                                    encoded_frame: &encoded,
                                    write_offset,
                                    initialize_slab,
                                }) {
                                    Ok(new_write_offset) => Ok(DraftWriteOutcome::WalAppended {
                                        wal_epoch: active_epoch,
                                        new_lsn: next_lsn,
                                        new_write_offset,
                                        slab_capacity,
                                    }),
                                    Err(_) => compact(&fallback_request),
                                }
                            }
                            _ => compact(&fallback_request),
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
    pub revision: u64,
    pub unigram: Option<(PathBuf, Vec<u8>)>,
    pub bigram: Option<(PathBuf, Vec<u8>)>,
}

#[derive(Debug)]
pub(crate) struct LearningSaveDone {
    pub revision: u64,
    pub result: Result<(), (PathBuf, io::Error)>,
}

#[derive(Debug)]
pub(crate) struct ConfigSavePart {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct ConfigSaveDone {
    pub path: PathBuf,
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
                                let mut result: Result<(), (PathBuf, io::Error)> = Ok(());
                                if let Some((path, bytes)) = part.unigram {
                                    if let Err(err) = write_atomic_bytes(&path, &bytes) {
                                        result = Err((path, err));
                                    }
                                }
                                if result.is_ok() {
                                    if let Some((bg_path, bg_bytes)) = part.bigram {
                                        if let Err(err) = write_atomic_bytes(&bg_path, &bg_bytes) {
                                            result = Err((bg_path, err));
                                        }
                                    }
                                }
                                LearningSaveDone {
                                    revision: part.revision,
                                    result,
                                }
                            });
                            let config = job.config.map(|part| {
                                let result = write_atomic_bytes(&part.path, &part.bytes);
                                ConfigSaveDone {
                                    path: part.path,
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

    pub fn submit(&mut self, job: SaveJob) -> bool {
        debug_assert!(!self.busy, "save worker accepts one in-flight job");
        let sent = self
            .cmd_tx
            .as_ref()
            .map(|tx| tx.send(SaveWorkerCmd::Write(Box::new(job))).is_ok())
            .unwrap_or(false);
        self.busy = sent;
        sent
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
