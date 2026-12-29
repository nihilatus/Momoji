//! `WriterApp` forwarding accessors and cross-module workspace coordination.

use super::{DocumentId, DocumentState, PaneId, PaneState};
use crate::app::{RefreshMode, TeardownReason, WriterApp};
use crate::writer::{
    OutlineEntry, PaneLayoutCache, PhantomDeletionGap, WriterDocumentBuffer, WriterViewport,
};

impl WriterApp {
    pub fn pane(&self, pane_id: PaneId) -> &PaneState {
        self.workspace.pane(pane_id)
    }

    pub fn pane_mut(&mut self, pane_id: PaneId) -> &mut PaneState {
        self.workspace.pane_mut(pane_id)
    }

    pub fn active_pane(&self) -> &PaneState {
        self.workspace.active_pane()
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        self.workspace.active_pane_mut()
    }

    pub fn active_pane_id(&self) -> PaneId {
        self.workspace.active_pane_id()
    }

    pub fn is_split_enabled(&self) -> bool {
        self.workspace.is_split_enabled()
    }

    /// Phase 4B: whether the outline panel is open.
    pub fn outline_open(&self) -> bool {
        self.workspace.outline_open()
    }

    /// Phase 4B: whether keyboard focus is in the outline list.
    pub fn outline_focused(&self) -> bool {
        self.workspace.outline_focused()
    }

    /// Phase 4B: cached outline entries of the primary document.
    pub fn outline_entries(&self) -> &[OutlineEntry] {
        self.workspace.outline_entries()
    }

    /// Phase 4B: absolute index of the selected outline entry.
    pub fn outline_selected_index(&self) -> usize {
        self.workspace.outline_selected_index()
    }

    /// Phase 4B: absolute entry index at the top of the shown page.
    pub fn outline_page_start(&self) -> usize {
        self.workspace.outline_page_start()
    }

    pub fn document(&self, document_id: DocumentId) -> Option<&DocumentState> {
        self.workspace.document(document_id)
    }

    pub fn document_mut(&mut self, document_id: DocumentId) -> Option<&mut DocumentState> {
        self.workspace.document_mut(document_id)
    }

    pub fn document_by_draft_id(&self, draft_id: &str) -> Option<&DocumentState> {
        self.workspace.document_by_draft_id(draft_id)
    }

    pub fn active_document_id(&self) -> DocumentId {
        self.workspace.active_document_id()
    }

    pub fn active_document(&self) -> &DocumentState {
        self.workspace.active_document()
    }

    pub fn active_document_mut(&mut self) -> &mut DocumentState {
        self.workspace.active_document_mut()
    }

    pub fn primary_document(&self) -> &DocumentState {
        self.workspace.primary_document()
    }

    pub fn doc_buffer(&self) -> &WriterDocumentBuffer {
        self.workspace.doc_buffer()
    }

    pub fn doc_buffer_mut(&mut self) -> &mut WriterDocumentBuffer {
        self.workspace.doc_buffer_mut()
    }

    pub fn current_draft_id(&self) -> &str {
        self.workspace.current_draft_id()
    }

    pub fn doc_dirty(&self) -> bool {
        self.workspace.doc_dirty()
    }

    pub fn set_active_doc_dirty(&mut self, dirty: bool) {
        let now = self.now();
        self.workspace.set_active_doc_dirty(dirty, now);
    }

    pub(in crate::app) fn set_document_dirty(&mut self, document_id: DocumentId, dirty: bool) {
        let now = self.now();
        self.workspace.set_document_dirty(document_id, dirty, now);
    }

    pub fn viewport(&self) -> &WriterViewport {
        self.workspace.viewport()
    }

    pub fn viewport_mut(&mut self) -> &mut WriterViewport {
        self.workspace.viewport_mut()
    }

    pub fn layout_cache(&self) -> &PaneLayoutCache {
        self.workspace.layout_cache()
    }

    pub fn layout_cache_mut(&mut self) -> &mut PaneLayoutCache {
        self.workspace.layout_cache_mut()
    }

    pub fn phantom_gap(&self) -> Option<&PhantomDeletionGap> {
        self.workspace.phantom_gap()
    }

    pub fn active_document_read_only(&self) -> bool {
        self.workspace.active_document_read_only()
    }

    pub fn any_document_dirty(&self) -> bool {
        self.workspace.any_document_dirty()
    }
}

impl WriterApp {
    pub(in crate::app) fn update_last_draft_config(&mut self) {
        let primary_id = self.primary_document().draft_id.clone();
        self.update_config(|config| config.last_draft_id = Some(primary_id));
    }

    /// Opens `draft_id` in the given pane (flushing all dirty documents
    /// first). Reuses the shared document instance when the draft is
    /// already open in the other pane. Returns false when the pre-switch
    /// flush or the load fails.
    pub fn set_pane_document(&mut self, pane_id: PaneId, draft_id: &str, read_only: bool) -> bool {
        let _ = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        if self.flush_before_transition("SetPaneDocument").is_none() {
            return false;
        }
        let Some(document_id) = self.load_or_open_document(draft_id, read_only) else {
            self.set_notice(crate::locale::active::format_draft_load_failed(draft_id));
            return false;
        };
        self.workspace.assign_document_to_pane(pane_id, document_id);
        self.workspace.close_unreferenced_documents();
        if pane_id == self.workspace.active_pane_id() {
            self.viewport_mut().reset_to_cursor();
        }
        self.update_last_draft_config();
        true
    }

    /// Anti-split-brain open: returns the existing `DocumentId` when the
    /// draft is already open in any pane, otherwise loads it from disk and
    /// registers a new document. An already-open document is reused
    /// as-is: the `read_only` request must never silently lock a writable
    /// document the user may already be editing; the flag only
    /// applies to freshly loaded documents.
    pub(in crate::app) fn load_or_open_document(
        &mut self,
        draft_id: &str,
        read_only: bool,
    ) -> Option<DocumentId> {
        let drafts = &self.drafts;
        self.workspace.open_or_reuse_clean_document(
            draft_id,
            || {
                let rec = drafts.load_draft_tree(draft_id)?;
                Some((rec.summary.id, rec.tree))
            },
            read_only,
        )
    }

    /// Phase 4A focus switch: commits IME composition, clears the phantom
    /// gap, saves the leaving pane's cursor/selection, then restores the
    /// entering pane's (translated through any intervening edits).
    pub fn switch_active_pane(&mut self, target: PaneId) -> RefreshMode {
        if !self.workspace.is_split() || target == self.workspace.active_pane_id() {
            return RefreshMode::None;
        }
        let closed_overlay = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        self.workspace.switch_focus_to(target);
        if closed_overlay {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        }
    }

    /// Flushes a distinct dirty Secondary document before it can be
    /// dropped/replaced. Returns false (with the save-failure notice
    /// shown) when that document failed to save; true when the Secondary
    /// shares the Primary document, is clean/read-only, or now saved.
    pub(in crate::app) fn flush_dirty_secondary_if_distinct(&mut self) -> bool {
        let primary_doc = self.pane(PaneId::Primary).document_id();
        let secondary_doc = self.pane(PaneId::Secondary).document_id();
        if secondary_doc == primary_doc {
            return true;
        }
        let secondary_dirty = self.document(secondary_doc).is_some_and(|doc| {
            !doc.is_read_only()
                && ((doc.is_dirty() && !doc.is_saved_state()) || doc.has_uncompacted_wal())
        });
        if !secondary_dirty {
            return true;
        }
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        true
    }

    /// Phase 4A Ctrl+E: toggles split screen. Enabling defaults the
    /// secondary pane to the same draft as the primary (same-draft dual
    /// view). Disabling first flushes every dirty document; a distinct
    /// dirty secondary document that fails to save blocks the toggle.
    pub fn toggle_split_screen(&mut self) -> RefreshMode {
        if !self.workspace.is_split() {
            let closed_overlay =
                self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
            self.workspace.sync_active_pane_from_buffer();
            // Safety: a distinct dirty document lingering in the hidden
            // secondary pane (should not occur in single mode) must be
            // flushed before it is dropped below.
            let primary_doc = self.pane(PaneId::Primary).document_id();
            if !self.flush_dirty_secondary_if_distinct() {
                return if closed_overlay {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                };
            }
            // Phase 4B mutual exclusion: enabling split closes the
            // outline (the primary document is unchanged).
            self.workspace.enter_split_with_primary_focus();
            // Always open same-draft dual view on the Primary pane's
            // current document: the fresh secondary view
            // starts at the shared buffer cursor with a reset viewport,
            // layout cache and draw stamp (via `reset_to_document`).
            self.workspace
                .assign_document_to_pane(PaneId::Secondary, primary_doc);
            self.workspace.close_unreferenced_documents();
            self.set_notice(crate::locale::active::NOTICE_SPLIT_ON);
            RefreshMode::ForceFull
        } else {
            let closed_overlay =
                self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
            if self.disable_split_screen() {
                // `disable_split_screen` already restored the primary
                // pane, rebound/closed documents and cleared split state.
                self.set_notice(crate::locale::active::NOTICE_SPLIT_OFF);
                RefreshMode::ForceFull
            } else {
                // Distinct dirty secondary failed to save: stay split.
                if closed_overlay {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
        }
    }

    /// Closes split screen with exactly the Phase 4A Ctrl+E-off safety
    /// protocol (flush first; a distinct dirty secondary document that
    /// fails to save blocks the close and nothing is dropped). Shared
    /// by Ctrl+E and by Phase 4B outline opening. Returns true when
    /// split screen is now disabled.
    pub(in crate::app) fn disable_split_screen(&mut self) -> bool {
        if !self.workspace.is_split() {
            return true;
        }
        let _ = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        let primary_doc = self.pane(PaneId::Primary).document_id();
        let secondary_doc = self.pane(PaneId::Secondary).document_id();
        let distinct_secondary = secondary_doc != primary_doc;
        let flush = self.flush_and_save_draft_result(false);
        if distinct_secondary && !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        if flush.manuscript_saved() {
            self.log_auxiliary_flush_failure("ToggleSplitOff", &flush);
        }
        self.clear_phantom_gap();
        self.workspace.switch_focus_to(PaneId::Primary);
        self.workspace.exit_split();
        if distinct_secondary {
            self.workspace
                .assign_document_to_pane(PaneId::Secondary, primary_doc);
        }
        self.workspace.close_unreferenced_documents();
        true
    }

    pub(in crate::app) fn create_and_switch_new_draft(&mut self) -> bool {
        let _ = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        let Some(flush) = self.flush_before_transition("CreateNewDraft") else {
            return false;
        };
        match self.drafts.create_new_draft() {
            Ok(rec) => {
                let new_id = rec.summary.id.clone();
                let document_id = self.workspace.add_clean_empty_document(new_id.clone());
                let active = self.workspace.active_pane_id();
                self.workspace.assign_document_to_pane(active, document_id);
                self.workspace.close_unreferenced_documents();
                self.update_last_draft_config();
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => {
                        crate::locale::active::format_new_draft_with_aux(&new_id, aux_label)
                    }
                    None => crate::locale::active::format_new_draft(&new_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[draft] Failed to create new draft: {}", err);
                let msg = crate::locale::active::format_new_draft_failed(&err);
                self.active_document_mut()
                    .set_save_error_notice(msg.clone());
                self.set_notice(msg);
                false
            }
        }
    }
}
