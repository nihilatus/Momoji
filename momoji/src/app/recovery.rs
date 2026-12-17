use super::{RecoveryCandidate, RecoveryKind, WalReconcileEvent, WriterApp};

/// Startup WAL reconcile notice: maps the reconcile events drained
/// from the draft repository to the status-bar message shown on boot.
pub(super) fn wal_reconcile_notice(wal_events: &[WalReconcileEvent]) -> Option<String> {
    if wal_events
        .iter()
        .any(|event| matches!(event, WalReconcileEvent::QuarantinedConflict { .. }))
    {
        Some("外部編集を検出したため差分ログを退避しました".to_string())
    } else if wal_events
        .iter()
        .any(|event| matches!(event, WalReconcileEvent::QuarantinedCorrupt { .. }))
    {
        Some("差分ログ破損のため退避しました".to_string())
    } else if wal_events.iter().any(|event| {
        matches!(
            event,
            WalReconcileEvent::Recovered { .. } | WalReconcileEvent::RecoveredFromBackup { .. }
        )
    }) {
        Some("前回終了時の自動保存を復元しました".to_string())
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
        self.clear_phantom_gap();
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
                let document_id = if let Some(existing_id) =
                    self.document_by_draft_id(&recovered_id).map(|d| d.id)
                {
                    if let Some(doc) = self.document_mut(existing_id) {
                        let recovered_snapshot = rec.tree.snapshot();
                        doc.buffer.set_tree(rec.tree, None);
                        doc.mark_compacted(recovered_snapshot);
                        doc.dirty = false;
                        doc.dirty_since = None;
                        doc.last_edit_at = None;
                        doc.save_error_notice = None;
                    }
                    existing_id
                } else {
                    self.create_document_state_from_tree(
                        recovered_id.clone(),
                        rec.tree,
                        false,
                        false,
                        None,
                    )
                };
                let active = self.workspace.active_pane;
                self.assign_document_to_pane(active, document_id);
                // assign resets cursor from buffer (end of recovered text),
                // matching the legacy set_text(None) behaviour.
                self.viewport_mut().reset_to_cursor();
                self.close_unreferenced_documents();
                self.update_last_draft_config();
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => format!("復旧しました: {}（{}）", recovered_id, aux_label),
                    None => format!("復旧しました: {}", recovered_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[recovery] Failed to apply {}: {}", candidate.draft_id, err);
                let msg = format!("復旧失敗: {}", err);
                self.active_document_mut().save_error_notice = Some(msg.clone());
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
                self.set_notice(format!("復旧候補を破棄: {}", candidate.draft_id));
                true
            }
            Err(err) => {
                eprintln!(
                    "[recovery] Failed to discard {}: {}",
                    candidate.draft_id, err
                );
                self.set_notice(format!("破棄失敗: {}", err));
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
            self.set_notice("復旧を保留しました（次回起動時に再確認）");
        }
    }
}
