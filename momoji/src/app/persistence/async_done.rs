//! Completion handlers for background save jobs.

use super::FLUSH_RETRY_BACKOFF;
use crate::app::{RefreshMode, WriterApp};
use crate::writer::save_worker::{
    ConfigSaveDone, DraftSaveDone, DraftWriteOutcome, LearningSaveDone, SaveJobDone,
};
use std::time::Instant;

impl WriterApp {
    pub(in crate::app) fn apply_async_save_done(&mut self, done: SaveJobDone) -> RefreshMode {
        let prev_dirty = self.any_document_dirty();
        let prev_error = self.workspace.save_error_snapshot();
        let now = self.now();
        let mut any_failed = false;

        if let Some(draft_done) = done.draft {
            any_failed |= self.apply_async_draft_done(draft_done, now);
        }
        if let Some(learning_done) = done.learning {
            any_failed |= self.apply_async_learning_done(learning_done, now);
        }
        if let Some(config_done) = done.config {
            any_failed |= self.apply_async_config_done(config_done, now);
        }

        if any_failed {
            self.persistence
                .set_flush_retry_after(now + FLUSH_RETRY_BACKOFF);
        }
        self.observe_learning_dirty_at(now);
        self.clear_dirty_since_if_clean();

        let next_error = self.workspace.save_error_snapshot();
        let mut refresh = if (self.any_document_dirty() != prev_dirty || next_error != prev_error)
            && !self.has_any_modal()
        {
            RefreshMode::QualityGc16
        } else {
            RefreshMode::None
        };

        if self.persistence.draft_index_refresh_pending() {
            self.persistence.clear_draft_index_refresh_pending();
            if self.menu.is_draft_tab_open() {
                // The in-flight save has landed, so the cached summaries
                // are coherent again: refresh the deferred Draft tab.
                self.drafts.refresh_index();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }
        refresh
    }

    /// Applies a completed background draft write. Returns whether the
    /// write failed.
    fn apply_async_draft_done(&mut self, draft_done: DraftSaveDone, now: Instant) -> bool {
        match draft_done.result {
            Ok(write_outcome) => {
                if let DraftWriteOutcome::Compacted { outcome, .. } = &write_outcome {
                    self.drafts.commit_streaming_write_result(
                        &draft_done.draft_id,
                        draft_done.metrics,
                        draft_done.title_preview.clone(),
                        outcome,
                    );
                }
                let doc_id = self.workspace.document_id_by_draft_id(&draft_done.draft_id);
                let mut should_clear_exit_latch = false;
                if let Some(doc_id) = doc_id {
                    if let Some(doc) = self.document_mut(doc_id) {
                        if doc.buffer.doc_generation() == draft_done.doc_generation {
                            let state_matches =
                                doc.buffer.content_state_id() == draft_done.content_state_id;
                            doc.record_saved_state(
                                draft_done.doc_generation,
                                draft_done.content_state_id,
                            );
                            match &write_outcome {
                                DraftWriteOutcome::Compacted { slab_state, .. } => {
                                    // Typed-during-flight: the disk now holds
                                    // the done snapshot, but the buffer has
                                    // moved on — `sync_save_point` stays off so
                                    // the save point never syncs to the newer
                                    // state.
                                    doc.record_compacted_snapshot(
                                        draft_done.snapshot.clone(),
                                        *slab_state,
                                        state_matches,
                                    );
                                }
                                DraftWriteOutcome::WalAppended {
                                    wal_epoch,
                                    new_lsn,
                                    new_write_offset,
                                    slab_capacity,
                                } => {
                                    doc.record_wal_append(
                                        draft_done.snapshot.clone(),
                                        *wal_epoch,
                                        *new_lsn,
                                        *new_write_offset,
                                        *slab_capacity,
                                    );
                                }
                                DraftWriteOutcome::ClearedToBase => {
                                    doc.clear_wal_to_base(draft_done.snapshot.clone());
                                }
                                DraftWriteOutcome::NoChange => {
                                    doc.record_persisted_snapshot(draft_done.snapshot.clone());
                                }
                            }
                            if state_matches {
                                doc.buffer.mark_save_point();
                                doc.buffer.clear_pending_swaps();
                                doc.mark_clean_and_clear_error();
                                should_clear_exit_latch = true;
                            } else {
                                // The user kept typing while the snapshot was
                                // being written: stay dirty and restart this
                                // document's quiet period (other documents'
                                // timers are unaffected, so rotation proceeds).
                                // Swaps recorded during flight have later
                                // state ids and must survive.
                                doc.buffer
                                    .retain_swaps_after_state(draft_done.content_state_id);
                                doc.restart_dirty_timer(now);
                            }
                        }
                    }
                }
                if should_clear_exit_latch {
                    self.clear_exit_save_failure_if_no_errors();
                }
                false
            }
            Err(err) => {
                eprintln!(
                    "[save] Background save failed for {}: {}",
                    draft_done.draft_id, err
                );
                let msg = crate::locale::active::format_save_failed_unsaved(&err);
                let doc_id = self.workspace.document_id_by_draft_id(&draft_done.draft_id);
                if let Some(doc_id) = doc_id {
                    if let Some(doc) = self.document_mut(doc_id) {
                        doc.record_save_error(msg.clone());
                    }
                }
                self.set_notice(msg);
                true
            }
        }
    }

    /// Applies a completed background learning-dict flush. Returns
    /// whether the flush failed.
    fn apply_async_learning_done(&mut self, learning_done: LearningSaveDone, now: Instant) -> bool {
        match learning_done.result {
            Ok(()) => {
                let (is_dirty, revision) = if let Some(store) = self.ime.learning_store_mut() {
                    store.complete_learning_save(learning_done.revision);
                    (store.is_learning_dirty(), store.learning_revision())
                } else {
                    (false, 0)
                };
                self.persistence
                    .finish_learning_save(is_dirty, revision, now);
                false
            }
            Err(err) => {
                eprintln!("[user_dict] Failed to flush {}", err);
                true
            }
        }
    }

    /// Applies a completed background config write. Returns whether
    /// the write failed.
    fn apply_async_config_done(&mut self, config_done: ConfigSaveDone, now: Instant) -> bool {
        let current_config = &self.config;
        self.persistence.finish_config_save(
            config_done.result,
            &config_done.path,
            current_config,
            now,
        )
    }
}
