use super::{RecoveryCandidate, RecoveryKind, TeardownReason, WalReconcileEvent, WriterApp};
use crate::locale::active as loc;

/// Startup WAL reconcile notice: maps the reconcile events drained
/// from the draft repository to the status-bar message shown on boot.
pub(super) fn wal_reconcile_notice(wal_events: &[WalReconcileEvent]) -> Option<String> {
    if wal_events
        .iter()
        .any(|event| matches!(event, WalReconcileEvent::QuarantinedConflict { .. }))
    {
        Some(loc::NOTICE_WAL_QUARANTINED_CONFLICT.to_string())
    } else if wal_events
        .iter()
        .any(|event| matches!(event, WalReconcileEvent::QuarantinedCorrupt { .. }))
    {
        Some(loc::NOTICE_WAL_QUARANTINED_CORRUPT.to_string())
    } else if wal_events.iter().any(|event| {
        matches!(
            event,
            WalReconcileEvent::Recovered { .. } | WalReconcileEvent::RecoveredFromBackup { .. }
        )
    }) {
        Some(loc::NOTICE_WAL_RECOVERED.to_string())
    } else {
        None
    }
}

impl WriterApp {
    pub fn has_pending_recovery(&self) -> bool {
        !self.pending_recoveries.is_empty()
    }

    pub fn current_recovery(&self) -> Option<&RecoveryCandidate> {
        self.pending_recoveries.first()
    }

    pub fn accept_current_recovery(&mut self) -> bool {
        let Some(candidate) = self.pending_recoveries.first().cloned() else {
            return false;
        };
        let _ = self.teardown_transient_modes(TeardownReason::SystemModalPreempt);
        let Some(flush) = self.flush_before_transition("AcceptRecovery") else {
            return false;
        };
        match self.drafts.apply_recovery_tree(&candidate) {
            Ok(rec) => {
                self.pending_recoveries.remove(0);
                // 正式ファイル復旧済みとなった同原稿の BackupForMissingMain 候補は重複させない
                self.pending_recoveries.retain(|c| {
                    !(c.draft_id == candidate.draft_id
                        && c.kind == RecoveryKind::BackupForMissingMain)
                });
                let recovered_id = rec.summary.id.clone();
                // If the recovered draft is already open in the other pane,
                // replace its buffer in place (still one shared instance);
                // otherwise register a fresh document for it.
                let document_id = self.workspace.replace_or_add_clean_document(
                    recovered_id.clone(),
                    rec.tree,
                    false,
                );
                let active = self.workspace.active_pane_id();
                self.workspace.assign_document_to_pane(active, document_id);
                // `assign_document_to_pane` initializes the pane cursor from
                // the buffer (end of the recovered text).
                self.viewport_mut().reset_to_cursor();
                self.workspace.close_unreferenced_documents();
                self.clear_exit_save_failure_if_no_errors();
                self.update_last_draft_config();
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => loc::format_recovered_with_aux(&recovered_id, aux_label),
                    None => loc::format_recovered(&recovered_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[recovery] Failed to apply {}: {}", candidate.draft_id, err);
                let msg = loc::format_recovery_failed(&err);
                self.active_document_mut()
                    .set_save_error_notice(msg.clone());
                self.set_notice(msg);
                false
            }
        }
    }

    pub fn discard_current_recovery(&mut self) -> bool {
        self.drain_in_flight_save();
        let Some(candidate) = self.pending_recoveries.first().cloned() else {
            return false;
        };
        match self.drafts.discard_recovery(&candidate) {
            Ok(()) => {
                self.pending_recoveries.remove(0);
                self.set_notice(loc::format_recovery_discarded(&candidate.draft_id));
                true
            }
            Err(err) => {
                eprintln!(
                    "[recovery] Failed to discard {}: {}",
                    candidate.draft_id, err
                );
                self.set_notice(loc::format_recovery_discard_failed(&err));
                false
            }
        }
    }

    pub fn defer_current_recovery(&mut self) {
        self.drain_in_flight_save();
        if !self.pending_recoveries.is_empty() {
            let candidate = self.pending_recoveries.remove(0);
            if candidate.kind == RecoveryKind::TempFile {
                self.drafts.mark_temp_recovery_deferred(&candidate.draft_id);
            }
            self.set_notice(loc::NOTICE_RECOVERY_DEFERRED);
        }
    }
}
