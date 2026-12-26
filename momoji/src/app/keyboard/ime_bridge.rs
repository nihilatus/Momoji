//! IME routing bridge and unified composition-commit helper.

use crate::app::{RefreshMode, WriterApp, READ_ONLY_NOTICE};
use crate::ime::{ImeKeyOutcome, ImePhase};
use crate::kernel::HardwareKeyStroke;

/// Side-effect switches for
/// [`WriterApp::commit_ime_into_active_document_with`]. Defaults match
/// the plain commit path: read-only notice shown, no phantom clear,
/// no inactive-pane sync, viewport reset to the cursor.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct CommitImeOptions {
    pub show_read_only_notice: bool,
    pub sync_inactive_pane: bool,
    pub clear_phantom_gap: bool,
    pub reset_viewport: bool,
}

impl Default for CommitImeOptions {
    fn default() -> Self {
        Self {
            show_read_only_notice: true,
            sync_inactive_pane: false,
            clear_phantom_gap: false,
            reset_viewport: true,
        }
    }
}

impl WriterApp {
    /// Routes a stroke through the IME (the ime/ module stays the
    /// sole executor of mode toggles and conversion keys), falling
    /// back to direct edits only when the IME was and remains idle.
    pub(super) fn route_through_ime(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        let ime_was_active = self.ime.phase() != ImePhase::Idle;
        let was_idle_with_sel = !ime_was_active && self.doc_buffer().has_selection();
        let mut ime_prefs = self.config().ime;
        let preceding = self.doc_buffer().preceding_context(4);
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());
        let direction = self.config().direction;
        let outcome = self
            .ime
            .handle_key(stroke, &mut ime_prefs, direction, &preceding, vis_range);
        if ime_prefs != self.config().ime {
            self.update_config(|config| config.ime = ime_prefs);
        }
        self.sync_learning_dirty();
        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let would_edit = !commit_text.is_empty()
                    || delete_before_chars > 0
                    || self.ime.phase() != ImePhase::Idle;
                if self.active_document().is_read_only() && would_edit {
                    if self.ime.phase() != ImePhase::Idle {
                        let _ = self.ime.flush_and_commit_all();
                    }
                    self.last_candidate_bar = None;
                    self.clear_phantom_gap();
                    self.set_notice(READ_ONLY_NOTICE);
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                self.clear_phantom_gap();
                if !commit_text.is_empty() || delete_before_chars > 0 {
                    self.doc_buffer_mut()
                        .apply_ime_commit(&commit_text, delete_before_chars);
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else if was_idle_with_sel && self.ime.phase() != ImePhase::Idle {
                    self.doc_buffer_mut().delete_selection();
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else {
                    self.viewport_mut().reset_to_cursor();
                }
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            ImeKeyOutcome::NotHandled => {
                if ime_was_active || self.ime.phase() != ImePhase::Idle {
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::None
                    };
                }
                let sync_snapshot = self.split_diff_sync_snapshot();
                let mode = self.handle_direct_edit(stroke, was_menu_open);
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
        }
    }

    /// Commits any IME composition into the active document (discarding it
    /// for read-only documents). Returns true when text was inserted.
    pub(in crate::app) fn commit_ime_into_active_document(&mut self) -> bool {
        self.commit_ime_into_active_document_with(CommitImeOptions::default())
    }

    /// [`Self::commit_ime_into_active_document`] with caller-specific
    /// side effects, so menu/persistence flushes share one commit path
    /// instead of drifting copies.
    pub(in crate::app) fn commit_ime_into_active_document_with(
        &mut self,
        options: CommitImeOptions,
    ) -> bool {
        let flushed = self.ime.flush_and_commit_all();
        // Committing clauses records selections in the learning store.
        self.sync_learning_dirty();
        if flushed.is_empty() {
            return false;
        }
        if self.active_document().is_read_only() {
            if options.show_read_only_notice {
                self.set_notice(READ_ONLY_NOTICE);
            }
            return false;
        }
        if options.clear_phantom_gap {
            self.clear_phantom_gap();
        }
        self.doc_buffer_mut().insert(&flushed);
        self.mark_doc_dirty();
        if options.sync_inactive_pane {
            self.workspace.sync_inactive_pane_with_document();
        }
        if options.reset_viewport {
            self.viewport_mut().reset_to_cursor();
        }
        true
    }
}
