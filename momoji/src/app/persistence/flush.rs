//! Synchronous forced flush and emergency-WAL fallback.

use super::{FlushOptions, FlushResult, PersistenceOutcome, FLUSH_RETRY_BACKOFF};
use crate::app::{DocumentId, WriterApp};
use crate::writer::{AppendSnapshotToWalArgs, DocumentSnapshot, TextMetrics};
use std::time::Instant;

impl WriterApp {
    pub(in crate::app) fn flush_all_dirty(&mut self, options: FlushOptions) -> bool {
        self.flush_all_dirty_detailed(options).all_saved()
    }

    pub fn flush_and_save_draft_result(&mut self, show_notice: bool) -> FlushResult {
        self.flush_all_dirty_detailed(FlushOptions::forced(show_notice))
    }

    pub(in crate::app) fn ensure_manuscript_save_failure_notice(&mut self, result: &FlushResult) {
        match &result.manuscript {
            PersistenceOutcome::Failed(msg) if self.status_notice.is_none() => {
                self.set_notice(msg.clone());
            }
            _ => {}
        }
    }

    pub(in crate::app) fn log_auxiliary_flush_failure(&self, action: &str, result: &FlushResult) {
        if result.auxiliary_failure_label().is_some() {
            eprintln!(
                "[save] Manuscript saved during {}, but auxiliary persistence failed: configuration={:?}, ime_learning={:?}",
                action, result.configuration, result.ime_learning
            );
        }
    }

    /// Forced pre-transition flush shared by manuscript-switch routes:
    /// saves every dirty document, shows the save-failure notice and
    /// returns `None` to abort the transition when the manuscript was
    /// not saved, otherwise logs any auxiliary failure under `action`
    /// and returns the result (for its auxiliary-failure notice).
    pub(in crate::app) fn flush_before_transition(&mut self, action: &str) -> Option<FlushResult> {
        let t0 = crate::sys_util::perf_debug_enabled().then(Instant::now);
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            if let Some(t) = t0 {
                eprintln!(
                    "[perf][save] op=flush_before_transition action={} total={} ok=false",
                    action,
                    crate::sys_util::PerfMs(t.elapsed()),
                );
            }
            return None;
        }
        self.log_auxiliary_flush_failure(action, &flush);
        if let Some(t) = t0 {
            eprintln!(
                "[perf][save] op=flush_before_transition action={} total={} ok=true",
                action,
                crate::sys_util::PerfMs(t.elapsed()),
            );
        }
        Some(flush)
    }

    pub(in crate::app) fn flush_all_dirty_detailed(
        &mut self,
        options: FlushOptions,
    ) -> FlushResult {
        let perf = crate::sys_util::perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let t_drain = perf.then(Instant::now);
        // Fence first: never run a synchronous save alongside a background one.
        self.drain_in_flight_save();
        let drain_us = t_drain
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let now = self.now();
        if options.respect_backoff && self.persistence.is_in_backoff(now) {
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_all total={} drain={} backoff=true",
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(drain_us),
                );
            }
            return FlushResult {
                manuscript: PersistenceOutcome::Failed(
                    crate::locale::active::ERR_SAVE_RETRY_BACKOFF.to_string(),
                ),
                configuration: PersistenceOutcome::Failed(
                    crate::locale::active::ERR_SAVE_RETRY_BACKOFF.to_string(),
                ),
                ime_learning: PersistenceOutcome::Saved,
            };
        }

        if options.commit_ime {
            self.commit_ime_into_active_document_with(crate::app::CommitImeOptions {
                show_read_only_notice: false,
                sync_inactive_pane: true,
                clear_phantom_gap: false,
                reset_viewport: false,
                auto_ruby: crate::app::AutoRubyCommitPolicy::FollowConfig,
            });
        }
        self.observe_learning_dirty();

        let mut manuscript = PersistenceOutcome::Saved;
        let mut configuration = PersistenceOutcome::Saved;
        let mut ime_learning = PersistenceOutcome::Saved;
        // Phase 4A: flush every writable dirty open document; one
        // document's failure does not stop the others from being saved.
        let document_ids = self.workspace.document_ids();
        let docs_count = document_ids.len();
        let t_docs = perf.then(Instant::now);
        for document_id in document_ids {
            self.flush_single_document(document_id, &mut manuscript);
        }
        let docs_us = t_docs
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);

        self.update_last_draft_config();

        let t_learning = perf.then(Instant::now);
        if let Some(store) = self.ime.learning_store_mut() {
            if store.is_learning_dirty() {
                if let Err(err) = store.flush_learning_now() {
                    eprintln!("[user_dict] Failed to flush learning file: {}", err);
                    ime_learning = PersistenceOutcome::Failed(err);
                }
            }
        }
        let learning_us = t_learning
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let t_config = perf.then(Instant::now);
        if !self.save_config() {
            configuration = PersistenceOutcome::Failed(
                self.persistence.config_path().to_string_lossy().to_string(),
            );
        }
        let config_us = t_config
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);

        self.observe_learning_dirty();
        self.clear_dirty_since_if_clean();
        let result = FlushResult {
            manuscript,
            configuration,
            ime_learning,
        };
        if let Some(t) = t_total {
            eprintln!(
                "[perf][save] op=flush_all total={} drain={} docs={} learning={} config={} docs_count={} all_saved={}",
                crate::sys_util::PerfMs(t.elapsed()),
                crate::sys_util::perf_us_display(drain_us),
                crate::sys_util::perf_us_display(docs_us),
                crate::sys_util::perf_us_display(learning_us),
                crate::sys_util::perf_us_display(config_us),
                docs_count,
                result.all_saved(),
            );
        }
        if result.all_saved() {
            if options.show_notice {
                self.set_notice(crate::locale::active::format_draft_saved(
                    self.current_draft_id(),
                ));
            }
        } else {
            self.persistence
                .set_flush_retry_after(self.now() + FLUSH_RETRY_BACKOFF);
            if options.show_notice && result.manuscript_saved() {
                if let Some(aux_label) = result.auxiliary_failure_label() {
                    self.set_notice(crate::locale::active::format_draft_saved_with_aux(
                        self.current_draft_id(),
                        aux_label,
                    ));
                }
            } else if options.show_notice && self.save_error_notice().is_none() {
                self.set_notice(crate::locale::active::NOTICE_SAVE_FAILED_RETRY);
            }
        }
        result
    }

    /// Flushes one open document synchronously, recording a manuscript
    /// failure into `manuscript` (only the first failure is kept).
    /// Every clean path routes through the unified error-clearing
    /// transition and then re-evaluates the exit-save-failure latch.
    fn flush_single_document(
        &mut self,
        document_id: DocumentId,
        manuscript: &mut PersistenceOutcome,
    ) {
        let Some((draft_id, dirty, read_only, has_uncompacted_wal, base_fingerprint)) =
            self.workspace.document(document_id).map(|doc| {
                (
                    doc.draft_id.clone(),
                    doc.is_dirty(),
                    doc.is_read_only(),
                    doc.has_uncompacted_wal(),
                    doc.base_disk_fingerprint(),
                )
            })
        else {
            return;
        };
        if read_only || (!dirty && !has_uncompacted_wal) {
            return;
        }
        let perf = crate::sys_util::perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let t_snap = perf.then(Instant::now);
        let (snapshot, metrics) = {
            let doc = self
                .workspace
                .document(document_id)
                .expect("document checked above");
            (doc.buffer.snapshot(), doc.buffer.text_metrics())
        };
        let snap_us = t_snap
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let byte_len = snapshot.byte_len();
        let current_fingerprint = (
            u64::try_from(byte_len).unwrap_or(u64::MAX),
            snapshot.doc_hash(),
        );
        if base_fingerprint == Some(current_fingerprint) {
            // Content already equals the compacted disk base: any
            // WAL is obsolete and the main file needs no rewrite.
            let t_disk = perf.then(Instant::now);
            if has_uncompacted_wal {
                let _ = self.drafts.remove_wal_file_for(&draft_id);
            }
            let disk_us = t_disk
                .map(|t| crate::sys_util::duration_us(t.elapsed()))
                .unwrap_or(0);
            if let Some(doc) = self.workspace.document_mut(document_id) {
                doc.mark_compacted(snapshot.clone());
                doc.buffer.clear_pending_swaps();
                doc.mark_clean_and_clear_error();
            }
            self.clear_exit_save_failure_if_no_errors();
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=unchanged_base total={} snap={} disk={}",
                    draft_id,
                    byte_len,
                    dirty,
                    has_uncompacted_wal,
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(snap_us),
                    crate::sys_util::perf_us_display(disk_us),
                );
            }
            return;
        }
        if !has_uncompacted_wal
            && self
                .workspace
                .document(document_id)
                .is_some_and(|doc| doc.is_saved_state())
        {
            if let Some(doc) = self.workspace.document_mut(document_id) {
                doc.clear_dirty_if_saved();
            }
            self.clear_exit_save_failure_if_no_errors();
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=already_saved total={} snap={} disk=0.000ms",
                    draft_id,
                    byte_len,
                    dirty,
                    has_uncompacted_wal,
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(snap_us),
                );
            }
            return;
        }
        let t_disk = perf.then(Instant::now);
        let save_res = self.drafts.save_snapshot(&draft_id, &snapshot, metrics);
        let disk_us = t_disk
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        match save_res {
            Ok(_) => {
                if let Some(doc) = self.workspace.document_mut(document_id) {
                    doc.mark_compacted(snapshot);
                    doc.buffer.clear_pending_swaps();
                    doc.mark_clean_and_clear_error();
                }
                self.clear_exit_save_failure_if_no_errors();
                eprintln!("[save] Persisted {}", draft_id);
                if let Some(t) = t_total {
                    eprintln!(
                        "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=saved total={} snap={} disk={}",
                        draft_id,
                        byte_len,
                        dirty,
                        has_uncompacted_wal,
                        crate::sys_util::PerfMs(t.elapsed()),
                        crate::sys_util::perf_us_display(snap_us),
                        crate::sys_util::perf_us_display(disk_us),
                    );
                }
            }
            Err(err) => {
                eprintln!("[save] Failed to save {}: {}", draft_id, err);
                let msg = crate::locale::active::format_save_failed_unsaved(&err);
                // Best-effort emergency WAL append so the latest
                // edits survive even though compaction failed. The
                // manuscript outcome below STILL reports failure,
                // preserving the abort-suspend-before-save guard.
                self.try_emergency_wal_append(document_id, &draft_id, &snapshot, metrics);
                if let Some(doc) = self.workspace.document_mut(document_id) {
                    doc.record_save_error(msg.clone());
                }
                self.set_notice(msg.clone());
                if *manuscript == PersistenceOutcome::Saved {
                    *manuscript = PersistenceOutcome::Failed(msg);
                }
                if let Some(t) = t_total {
                    eprintln!(
                        "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=failed total={} snap={} disk={}",
                        draft_id,
                        byte_len,
                        dirty,
                        has_uncompacted_wal,
                        crate::sys_util::PerfMs(t.elapsed()),
                        crate::sys_util::perf_us_display(snap_us),
                        crate::sys_util::perf_us_display(disk_us),
                    );
                }
            }
        }
    }

    /// Best-effort emergency WAL append after a failed compaction:
    /// preserves the latest edits in the slab when the document is
    /// WAL-eligible. Failures are only logged (the caller still
    /// reports the manuscript save as failed).
    fn try_emergency_wal_append(
        &mut self,
        document_id: DocumentId,
        draft_id: &str,
        snapshot: &DocumentSnapshot,
        metrics: TextMetrics,
    ) {
        let Some((ctx, pending_swaps)) = self.workspace.document(document_id).and_then(|doc| {
            let ctx = doc.emergency_wal_context()?;
            Some((ctx, doc.buffer.pending_swaps_snapshot()))
        }) else {
            return;
        };
        let next_lsn = ctx.next_lsn;
        let args = AppendSnapshotToWalArgs {
            id: draft_id,
            prev_snapshot: &ctx.prev_snapshot,
            snapshot,
            base_byte_len: ctx.base_len,
            base_doc_hash: ctx.base_hash,
            lsn: next_lsn,
            metrics,
            wal_epoch: ctx.wal_epoch,
            write_offset: ctx.write_offset,
            slab_capacity: ctx.slab_capacity,
            pending_swaps: &pending_swaps,
        };
        match self.drafts.append_snapshot_to_wal(&args) {
            Ok(Some((active_epoch, new_write_offset, slab_capacity_used))) => {
                if let Some(doc) = self.workspace.document_mut(document_id) {
                    doc.record_wal_append(
                        snapshot.clone(),
                        active_epoch,
                        next_lsn,
                        new_write_offset,
                        slab_capacity_used,
                    );
                    let persisted_state = doc.buffer.content_state_id();
                    doc.buffer.retain_swaps_after_state(persisted_state);
                }
                eprintln!(
                    "[wal] Emergency WAL append preserved {} at LSN {}",
                    draft_id, next_lsn
                );
            }
            Ok(None) => {
                eprintln!(
                    "[wal] Emergency WAL append for {} needs no frame (already persisted)",
                    draft_id
                );
            }
            Err(append_err) => {
                eprintln!(
                    "[wal] Emergency WAL append failed for {}: {}",
                    draft_id, append_err
                );
            }
        }
    }
}
