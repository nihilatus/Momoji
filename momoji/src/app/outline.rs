//! Phase 4B outline mode: cached heading list, focus transitions,
//! jump-to-heading, whole-section moves, and outline-focused keys.

use super::keymap::OutlineSelectionMove;
use super::{PaneId, RefreshMode, TeardownReason, WriterApp, READ_ONLY_NOTICE};
use crate::ui::compute_outline_geometry;

impl WriterApp {
    fn outline_logical_size(&self) -> (usize, usize) {
        let (native_w, native_h) = self.native_size();
        self.config().orientation.logical_size(native_w, native_h)
    }

    fn outline_per_page(&self) -> usize {
        let (lw, lh) = self.outline_logical_size();
        let cache = self.workspace.outline_cache();
        compute_outline_geometry(lw, lh, cache.entries.len(), cache.page_start).per_page
    }

    /// Rebuilds the cached outline entry list when the primary
    /// document's `(generation, edit_version)` has changed. Scrolling
    /// and refocusing reuse the cache untouched.
    pub(super) fn refresh_outline_cache(&mut self) {
        let primary_doc_id = self.pane(PaneId::Primary).document_id();
        let Some((generation, version)) = self
            .workspace
            .document(primary_doc_id)
            .map(|doc| (doc.buffer.doc_generation(), doc.buffer.edit_version()))
        else {
            return;
        };
        let key = (primary_doc_id, generation, version);
        let doc_changed = self
            .workspace
            .outline_cache()
            .cache_key
            .is_none_or(|(cached_id, _, _)| cached_id != primary_doc_id);
        if self.workspace.outline_cache().cache_key != Some(key) {
            let entries = self
                .workspace
                .document(primary_doc_id)
                .expect("checked above")
                .buffer
                .paragraph_tree()
                .collect_outline();
            let cache = self.workspace.outline_cache_mut();
            cache.entries = entries;
            cache.cache_key = Some(key);
            if doc_changed {
                self.sync_outline_selection_to_cursor();
            }
        }
        // Clamp selection/page for shrunk documents or new geometry.
        if self.workspace.outline_cache().entries.is_empty() {
            let cache = self.workspace.outline_cache_mut();
            cache.selected = 0;
            cache.page_start = 0;
        } else {
            let len = self.workspace.outline_cache().entries.len();
            let last = len - 1;
            let page_start = self.workspace.outline_cache().page_start;
            if self.workspace.outline_cache().selected > last {
                self.workspace.outline_cache_mut().selected = last;
            }
            let (lw, lh) = self.outline_logical_size();
            let geometry = compute_outline_geometry(lw, lh, len, page_start);
            self.workspace.outline_cache_mut().page_start = geometry.page_start;
        }
    }

    /// Selects the heading containing (or most recently preceding)
    /// the primary document cursor, and pages it into view.
    pub(super) fn sync_outline_selection_to_cursor(&mut self) {
        if self.workspace.outline_cache().entries.is_empty() {
            let cache = self.workspace.outline_cache_mut();
            cache.selected = 0;
            cache.page_start = 0;
            return;
        }
        let primary_doc_id = self.pane(PaneId::Primary).document_id();
        let cursor = self
            .document(primary_doc_id)
            .map_or(0, |doc| doc.buffer.cursor());
        let preceding = self
            .workspace
            .outline_cache()
            .entries
            .partition_point(|entry| entry.start_byte <= cursor);
        self.workspace.outline_cache_mut().selected = preceding.saturating_sub(1);
        self.ensure_outline_page_contains_selected();
    }

    pub(super) fn ensure_outline_page_contains_selected(&mut self) {
        let per_page = self.outline_per_page().max(1);
        let cache = self.workspace.outline_cache_mut();
        let selected = cache.selected;
        if selected < cache.page_start || selected >= cache.page_start + per_page {
            cache.page_start = (selected / per_page) * per_page;
        }
    }

    /// Opens the outline (Ctrl+G from closed): closes split screen
    /// first with the Ctrl+E-off save protocol, commits any IME
    /// composition, clears the phantom gap, then focuses the outline
    /// with the cursor's heading selected.
    pub fn open_outline(&mut self) -> RefreshMode {
        if self.workspace.is_outline_open() {
            return self.focus_outline();
        }
        if self.workspace.is_split() {
            let closed_overlay =
                self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
            if !self.disable_split_screen() {
                // A distinct dirty secondary failed to save: stay in
                // split screen and never drop its document.
                return if closed_overlay {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                };
            }
        }
        self.workspace.focus_primary_if_needed();
        let _ = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.enter_outline(false);
        self.refresh_outline_cache();
        self.sync_outline_selection_to_cursor();
        self.workspace.set_outline_focused(true);
        RefreshMode::ForceFull
    }

    /// Closes the outline, returning focus to the primary editor.
    pub fn close_outline(&mut self) -> RefreshMode {
        if !self.workspace.is_outline_open() {
            return RefreshMode::None;
        }
        self.workspace.exit_outline();
        RefreshMode::ForceFull
    }

    /// Ctrl+G: closed → open+focus outline; editor focus → outline
    /// focus; outline focus → closed.
    pub fn toggle_outline(&mut self) -> RefreshMode {
        if !self.workspace.is_outline_open() {
            self.open_outline()
        } else if !self.workspace.outline_focused() {
            self.focus_outline()
        } else {
            self.close_outline()
        }
    }

    /// Moves keyboard focus from the editor into the outline list,
    /// committing IME composition and syncing the selection to the
    /// cursor's heading.
    pub fn focus_outline(&mut self) -> RefreshMode {
        if !self.workspace.is_outline_open() {
            return RefreshMode::None;
        }
        let closed_overlay = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        self.workspace.sync_active_pane_from_buffer();
        self.refresh_outline_cache();
        self.sync_outline_selection_to_cursor();
        self.workspace.set_outline_focused(true);
        if closed_overlay {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        }
    }

    /// Moves keyboard focus from the outline list back to the
    /// primary editor (the outline stays open).
    pub fn focus_primary_editor(&mut self) -> RefreshMode {
        if !self.workspace.is_outline_open() || !self.workspace.outline_focused() {
            return RefreshMode::None;
        }
        self.workspace.set_outline_focused(false);
        RefreshMode::QualityGc16
    }

    /// Jumps the primary editor cursor to entry `index`'s
    /// `start_byte` (the paragraph-tree → editor bridge; never the
    /// paragraph index), resets the viewport to the cursor, and
    /// returns focus to the editor while keeping the outline open.
    pub(super) fn jump_to_outline_entry(&mut self, index: usize) -> RefreshMode {
        self.refresh_outline_cache();
        if index >= self.workspace.outline_cache().entries.len() {
            return RefreshMode::None;
        }
        let target_para = self.workspace.outline_cache().entries[index].para_idx;
        let closed_overlay = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        self.refresh_outline_cache();
        let len = self.workspace.outline_cache().entries.len();
        if len == 0 {
            return if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }
        let index = self
            .workspace
            .outline_cache()
            .entries
            .iter()
            .position(|entry| entry.para_idx == target_para)
            .unwrap_or(index)
            .min(len - 1);
        let start_byte = self.workspace.outline_cache().entries[index].start_byte;
        self.workspace.outline_cache_mut().selected = index;
        self.ensure_outline_page_contains_selected();
        self.doc_buffer_mut().move_cursor(start_byte, false);
        self.viewport_mut().reset_to_cursor();
        self.workspace.set_outline_focused(false);
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.sync_inactive_pane_with_document();
        if closed_overlay {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        }
    }

    /// Alt+Up/Alt+Down while the outline is focused: swaps the
    /// selected section with its sibling and follows it with the
    /// selection and paging. Blocking priority matches the editor
    /// (keymap.rs): draft-focus silently first, then read-only.
    pub(super) fn move_selected_outline_section(&mut self, direction: isize) -> RefreshMode {
        self.refresh_outline_cache();
        if self.workspace.outline_cache().entries.is_empty() {
            return RefreshMode::None;
        }
        if self.config().draft_focus_mode {
            return RefreshMode::None;
        }
        let primary_doc_id = self.pane(PaneId::Primary).document_id();
        if self
            .document(primary_doc_id)
            .is_some_and(|doc| doc.is_read_only())
        {
            self.set_notice(READ_ONLY_NOTICE);
            return RefreshMode::QualityGc16;
        }
        let selected_para = {
            let cache = self.workspace.outline_cache();
            cache.entries[cache.selected].para_idx
        };
        let Some(doc) = self.workspace.document_mut(primary_doc_id) else {
            return RefreshMode::None;
        };
        let Some(new_para) = doc.buffer.move_section(selected_para, direction) else {
            return RefreshMode::None;
        };
        self.set_document_dirty(primary_doc_id, true);
        self.pane_mut(PaneId::Primary)
            .viewport_mut()
            .reset_to_cursor();
        self.workspace.save_pane_cursor_from_buffer(PaneId::Primary);
        self.workspace.sync_inactive_pane_with_document();
        self.refresh_outline_cache();
        if let Some(index) = self
            .workspace
            .outline_cache()
            .entries
            .iter()
            .position(|entry| entry.para_idx == new_para)
        {
            self.workspace.outline_cache_mut().selected = index;
            self.ensure_outline_page_contains_selected();
        }
        RefreshMode::QualityGc16
    }

    fn move_outline_selection(&mut self, new_selected: usize) -> RefreshMode {
        let len = self.workspace.outline_cache().entries.len();
        if len == 0 {
            return RefreshMode::None;
        }
        let clamped = new_selected.min(len - 1);
        if clamped == self.workspace.outline_cache().selected {
            return RefreshMode::None;
        }
        self.workspace.outline_cache_mut().selected = clamped;
        self.ensure_outline_page_contains_selected();
        RefreshMode::QualityGc16
    }

    /// Executes an outline selection step resolved by `keymap.rs`.
    /// Stroke parsing lives in the keymap; this only moves the
    /// selection. The cached list may be stale if the buffer changed
    /// behind the outline (undo, menu actions); refresh before acting.
    pub(super) fn execute_outline_selection_move(
        &mut self,
        mv: OutlineSelectionMove,
    ) -> RefreshMode {
        self.refresh_outline_cache();
        let selected = self.workspace.outline_cache().selected;
        let next = match mv {
            OutlineSelectionMove::Up => selected.saturating_sub(1),
            OutlineSelectionMove::Down => selected.saturating_add(1),
            OutlineSelectionMove::PageUp => selected.saturating_sub(self.outline_per_page()),
            OutlineSelectionMove::PageDown => selected.saturating_add(self.outline_per_page()),
        };
        self.move_outline_selection(next)
    }
}
