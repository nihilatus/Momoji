//! Autosave scheduling policy, virtual-time learning sync, and job assembly.

use super::FlushOptions;
use crate::app::{DocumentId, DocumentState, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::ime::LearningSaveSnapshot;
use crate::writer::save_worker::{
    ConfigSavePart, DraftSavePart, DraftWriteMode, LearningSavePart, SaveJob,
};
use crate::writer::wal::{wal_slab_capacity_for_base, WAL_COMPACT_MAX_FRAMES, WAL_MIN_FILE_BYTES};
use std::time::{Duration, Instant};

/// Above this many learned-frequency entries, the background autosave
/// stretches learning-only writes to a 5-minute period so long novels
/// do not rewrite a large `learned_freq.tsv` on FAT32 every 30 seconds.
/// Forced flushes (`flush_all_dirty_detailed`) ignore this period.
const LARGE_LEARNING_THRESHOLD: usize = 2_000;
const LARGE_LEARNING_AUTOSAVE_INTERVAL: Duration = Duration::from_secs(300);

/// Adaptive autosave ceiling by manuscript size: larger files wait
/// longer between whole-file background writes (their rewrite cost on
/// FAT32 grows with size), capped at 120 seconds.
pub(in crate::app) fn autosave_ceiling_for_bytes(byte_len: usize) -> Duration {
    const KIB: usize = 1024;
    if byte_len <= 256 * KIB {
        Duration::from_secs(30)
    } else if byte_len <= 1024 * KIB {
        Duration::from_secs(60)
    } else if byte_len <= 4 * 1024 * KIB {
        Duration::from_secs(90)
    } else {
        Duration::from_secs(120)
    }
}

/// Whether `doc` is due for a background autosave at `now`: the shared
/// 30-second quiet period must have elapsed since the first dirty
/// marking, and then either the document is WAL-eligible (plain 30s
/// trigger), the size-adaptive ceiling is reached, or — for large
/// files (> 256 KiB) — the user has been idle for 10 seconds since
/// the last edit.
pub(in crate::app) fn is_doc_autosave_due(doc: &DocumentState, now: Instant) -> bool {
    let Some(dirty_since) = doc.dirty_since() else {
        return false;
    };
    if now.duration_since(dirty_since) < AUTOSAVE_INTERVAL {
        return false;
    }
    let byte_len = doc.buffer.byte_len();
    // WAL-eligible large files only append a few KB per save, so they
    // keep the plain 30-second trigger instead of the Phase 1
    // size-adaptive ceiling backoff.
    if byte_len > WAL_MIN_FILE_BYTES
        && doc.last_persisted_snapshot().is_some()
        && doc.base_disk_fingerprint().is_some()
    {
        return true;
    }
    if now.duration_since(dirty_since) >= autosave_ceiling_for_bytes(byte_len) {
        return true;
    }
    byte_len > 256 * 1024
        && doc
            .last_edit_at()
            .is_some_and(|last_edit| now.duration_since(last_edit) >= Duration::from_secs(10))
}

impl WriterApp {
    /// Next dirty, writable, non-saved document for the background worker,
    /// rotating after the last submitted document.
    pub(in crate::app) fn next_background_save_document(&self) -> Option<DocumentId> {
        let docs = self.workspace.documents();
        if docs.is_empty() {
            return None;
        }
        let start = self
            .persistence
            .last_background_save_doc()
            .and_then(|id| docs.iter().position(|d| d.id == id))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let now = self.now();
        for offset in 0..docs.len() {
            let doc = &docs[(start + offset) % docs.len()];
            if doc.is_dirty()
                && !doc.is_read_only()
                && !doc.is_saved_state()
                && is_doc_autosave_due(doc, now)
            {
                return Some(doc.id);
            }
        }
        None
    }

    pub fn has_dirty_since(&self) -> bool {
        self.effective_dirty_since().is_some()
    }

    /// Earliest quiet-period start across dirty documents, config and IME
    /// learning — the shared 30-second silent flush trigger.
    pub(in crate::app) fn effective_dirty_since(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        let mut consider = |candidate: Option<Instant>| {
            if let Some(c) = candidate {
                earliest = Some(earliest.map_or(c, |e| e.min(c)));
            }
        };
        for doc in self.workspace.documents() {
            if doc.is_dirty() && !doc.is_read_only() {
                consider(doc.dirty_since());
            }
        }
        if self.persistence.config_dirty() {
            consider(self.persistence.config_dirty_since());
        }
        consider(self.learning_dirty_since_adjusted());
        earliest
    }

    /// Maps a real-clock instant (user-store timestamps are recorded
    /// with `Instant::now`) into `now()` coordinates. When the clock is
    /// unfrozen this is simply `real + sim_time_offset`. With a
    /// frozen clock base the real elapsed since `real` is subtracted
    /// from the frozen now, so the result never lands ahead of the
    /// frozen clock (which would break `duration_since` gates).
    pub(in crate::app) fn adjust_real_instant(&self, real: Instant) -> Instant {
        match self.sim_frozen_base {
            Some(base) => {
                let frozen_now = base + self.sim_time_offset;
                let real_now = Instant::now();
                let elapsed = if real_now >= real {
                    real_now.duration_since(real)
                } else {
                    Duration::ZERO
                };
                frozen_now.checked_sub(elapsed).unwrap_or(frozen_now)
            }
            None => real + self.sim_time_offset,
        }
    }

    /// Learning dirty-since in `now()` coordinates (virtual-time frozen
    /// cache aware), shared by `effective_dirty_since` and the timer's
    /// learning-due check so `advance_virtual_time` semantics agree.
    pub(in crate::app) fn learning_dirty_since_adjusted(&self) -> Option<Instant> {
        let learning_since = self.ime.kkc_engine.user_store.learning_dirty_since()?;
        Some(match self.persistence.learning_dirty_cache() {
            Some((source, adjusted)) if source == learning_since => adjusted,
            _ => self.adjust_real_instant(learning_since),
        })
    }

    /// Freezes the user-store learning instant into sim-time coordinates
    /// the first time it is observed dirty (called from
    /// `advance_virtual_time` before the offset moves, preserving the
    /// original shared dirty-since semantics under virtual time).
    pub(in crate::app) fn sync_learning_dirty(&mut self) {
        match self.ime.kkc_engine.user_store.learning_dirty_since() {
            None => self.persistence.clear_learning_dirty_cache(),
            Some(source) => {
                let stale = self
                    .persistence
                    .learning_dirty_cache()
                    .is_none_or(|(cached_source, _)| cached_source != source);
                if stale {
                    let adjusted = self.adjust_real_instant(source);
                    self.persistence.set_learning_dirty_cache(source, adjusted);
                }
            }
        }
    }

    pub(in crate::app) fn clear_dirty_since_if_clean(&mut self) {
        if !self.any_document_dirty()
            && !self.persistence.config_dirty()
            && !self.ime.kkc_engine.user_store.is_learning_dirty()
        {
            self.persistence.clear_clean_timers();
            self.workspace.clear_clean_document_timers();
        }
    }

    /// Assembles the background draft-save part for `document_id`,
    /// choosing the WAL-append route while the slab still has frame
    /// slots and the full-compaction route otherwise.
    fn build_async_draft_save_part(&mut self, document_id: DocumentId) -> DraftSavePart {
        let doc = self
            .workspace
            .document(document_id)
            .expect("background document must be open");
        let draft_id = doc.draft_id.clone();
        let snapshot = doc.buffer.snapshot();
        let metrics = doc.buffer.text_metrics();
        let doc_generation = doc.buffer.doc_generation();
        let content_state_id = doc.buffer.content_state_id();
        let title_preview = snapshot.first_title_preview(&draft_id);
        let request = self
            .drafts
            .prepare_streaming_write(&draft_id, snapshot.clone(), true);
        // WAL route while the slab still has frame slots;
        // at the frame ceiling the background compaction
        // below still keeps (and epoch-flips) the slab.
        let wal_route = doc.base_disk_fingerprint().filter(|_| {
            doc.buffer.byte_len() > WAL_MIN_FILE_BYTES
                && doc.last_persisted_snapshot().is_some()
                && doc.wal_lsn() < WAL_COMPACT_MAX_FRAMES
        });
        let mode = if let Some((base_byte_len, base_doc_hash)) = wal_route {
            let slab_capacity = if doc.wal_slab_capacity() > 0 {
                doc.wal_slab_capacity()
            } else {
                wal_slab_capacity_for_base(base_byte_len)
            };
            DraftWriteMode::WalOrCompact {
                prev_snapshot: doc
                    .last_persisted_snapshot()
                    .cloned()
                    .expect("checked by wal_route filter"),
                base_byte_len,
                base_doc_hash,
                next_lsn: doc.wal_lsn() + 1,
                wal_epoch: doc.wal_epoch(),
                write_offset: doc.wal_write_offset(),
                slab_capacity,
                pending_swaps: doc.buffer.pending_swaps_snapshot(),
                keep_slab_on_compact: true,
                fallback_request: request,
            }
        } else {
            DraftWriteMode::FullCompact {
                request,
                keep_slab_on_compact: doc.wal_epoch() >= 1,
                wal_epoch: doc.wal_epoch(),
                slab_capacity: doc.wal_slab_capacity(),
            }
        };
        DraftSavePart {
            draft_id,
            doc_generation,
            content_state_id,
            metrics,
            title_preview,
            snapshot,
            mode,
        }
    }

    pub(in crate::app) fn tick_autosave(&mut self, now: Instant) -> RefreshMode {
        let mut refresh = RefreshMode::None;
        // All persistent state shares a quiet period measured from its first dirty change.
        self.sync_learning_dirty();
        let retry_ready = self.persistence.is_retry_ready(now);
        if retry_ready
            && self
                .effective_dirty_since()
                .is_some_and(|dirty_since| now.duration_since(dirty_since) >= AUTOSAVE_INTERVAL)
            && !self.save_worker_is_busy()
        {
            // Documents undone back to their saved content need no disk
            // write at all: clear them in place first so they never force
            // a genuinely edited document onto the synchronous path.
            if self.workspace.clear_saved_dirty_documents() {
                self.clear_exit_save_failure_if_no_errors();
            }
            if self.persistence.async_autosave_enabled() {
                // Background mode never falls back to the synchronous
                // main-thread flush: any due part (draft / config /
                // learning) is handed to the worker in a single job,
                // together with any other currently-dirty auxiliary
                // state, and the tick returns immediately.
                let background_doc = self.next_background_save_document();
                let config_due = self.persistence.is_config_due(now, AUTOSAVE_INTERVAL);
                let learning_interval =
                    if self.ime.kkc_engine.user_store.learned_count() > LARGE_LEARNING_THRESHOLD {
                        LARGE_LEARNING_AUTOSAVE_INTERVAL
                    } else {
                        AUTOSAVE_INTERVAL
                    };
                let learning_due = self.ime.kkc_engine.user_store.is_learning_dirty()
                    && self
                        .learning_dirty_since_adjusted()
                        .is_some_and(|since| now.duration_since(since) >= learning_interval);
                // Small stores keep the original hitchhike behaviour
                // (any due background job also flushes learning); large
                // stores only write learning when it is actually due.
                let should_save_learning = learning_due
                    || (self.ime.kkc_engine.user_store.is_learning_dirty()
                        && self.ime.kkc_engine.user_store.learned_count()
                            <= LARGE_LEARNING_THRESHOLD);
                if background_doc.is_some() || config_due || learning_due {
                    let draft_part = background_doc
                        .map(|document_id| self.build_async_draft_save_part(document_id));
                    let learning_snapshot = if should_save_learning {
                        self.ime.kkc_engine.user_store.snapshot_learning_for_save()
                    } else {
                        LearningSaveSnapshot::Clean
                    };
                    let learning_part = match learning_snapshot {
                        LearningSaveSnapshot::Ready {
                            revision,
                            unigram,
                            bigram,
                        } => Some(LearningSavePart {
                            revision,
                            unigram,
                            bigram,
                        }),
                        LearningSaveSnapshot::NoBackingFile => {
                            self.ime
                                .kkc_engine
                                .user_store
                                .clear_learning_dirty_without_file();
                            self.sync_learning_dirty();
                            None
                        }
                        LearningSaveSnapshot::Clean => None,
                    };
                    let config_part = if self.persistence.config_dirty() {
                        Some(ConfigSavePart {
                            path: self.persistence.config_path().to_path_buf(),
                            bytes: self.config().to_conf_string().into_bytes(),
                        })
                    } else {
                        None
                    };
                    let config_saved_snapshot = config_part.as_ref().map(|_| self.config().clone());
                    if draft_part.is_some() || learning_part.is_some() || config_part.is_some() {
                        let job = SaveJob {
                            draft: draft_part,
                            learning: learning_part,
                            config: config_part,
                        };
                        if self.persistence.has_worker() {
                            let _ = self.persistence.submit_job(job, config_saved_snapshot);
                            if let Some(document_id) = background_doc {
                                if let Some(doc) = self.workspace.document_mut(document_id) {
                                    doc.buffer.mark_save_point();
                                }
                                self.persistence.record_background_save_doc(document_id);
                            }
                        }
                    }
                }
            } else {
                // Autosave still persists while a modal is open so edits are
                // not delayed indefinitely; only the background status-bar
                // repaint is suppressed until the modal closes (ForceFull).
                let had_error = self.save_error_notice().is_some();
                if !self.flush_all_dirty(FlushOptions {
                    commit_ime: false,
                    show_notice: false,
                    respect_backoff: true,
                }) {
                    if !self.has_any_modal() {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                } else if had_error {
                    self.active_document_mut().clear_save_error();
                    if !self.has_any_modal() {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
            }
        }
        refresh
    }
}
