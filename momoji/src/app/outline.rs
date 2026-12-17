//! Phase 4B outline mode: cached heading list, focus transitions,
//! jump-to-heading, whole-section moves, and outline-focused keys.

use super::{PaneId, RefreshMode, WriterApp, READ_ONLY_NOTICE};
use crate::ime::{HardwareKeyStroke, KeyCode};
use crate::ui::compute_outline_geometry;

impl WriterApp {
    fn outline_logical_size(&self) -> (usize, usize) {
        let (native_w, native_h) = self.native_size();
        self.config().orientation.logical_size(native_w, native_h)
    }

    fn outline_per_page(&self) -> usize {
        let (lw, lh) = self.outline_logical_size();
        compute_outline_geometry(
            lw,
            lh,
            self.workspace.outline_cache.entries.len(),
            self.workspace.outline_cache.page_start,
        )
        .per_page
    }

    /// Rebuilds the cached outline entry list when the primary
    /// document's `(generation, edit_version)` has changed. Scrolling
    /// and refocusing reuse the cache untouched.
    pub(super) fn refresh_outline_cache(&mut self) {
        let primary_doc_id = self.pane(PaneId::Primary).document_id;
        let Some(doc_idx) = self.workspace.document_index(primary_doc_id) else {
            return;
        };
        let (generation, version) = {
            let buffer = &self.workspace.documents[doc_idx].buffer;
            (buffer.doc_generation(), buffer.edit_version())
        };
        let key = (primary_doc_id, generation, version);
        let doc_changed = self
            .workspace
            .outline_cache
            .cache_key
            .is_none_or(|(cached_id, _, _)| cached_id != primary_doc_id);
        if self.workspace.outline_cache.cache_key != Some(key) {
            self.workspace.outline_cache.entries = self.workspace.documents[doc_idx]
                .buffer
                .paragraph_tree()
                .collect_outline();
            self.workspace.outline_cache.cache_key = Some(key);
            if doc_changed {
                self.sync_outline_selection_to_cursor();
            }
        }
        // Clamp selection/page for shrunk documents or new geometry.
        if self.workspace.outline_cache.entries.is_empty() {
            self.workspace.outline_cache.selected = 0;
            self.workspace.outline_cache.page_start = 0;
        } else {
            let last = self.workspace.outline_cache.entries.len() - 1;
            if self.workspace.outline_cache.selected > last {
                self.workspace.outline_cache.selected = last;
            }
            let (lw, lh) = self.outline_logical_size();
            let geometry = compute_outline_geometry(
                lw,
                lh,
                self.workspace.outline_cache.entries.len(),
                self.workspace.outline_cache.page_start,
            );
            self.workspace.outline_cache.page_start = geometry.page_start;
        }
    }

    /// Selects the heading containing (or most recently preceding)
    /// the primary document cursor, and pages it into view.
    pub(super) fn sync_outline_selection_to_cursor(&mut self) {
        if self.workspace.outline_cache.entries.is_empty() {
            self.workspace.outline_cache.selected = 0;
            self.workspace.outline_cache.page_start = 0;
            return;
        }
        let primary_doc_id = self.pane(PaneId::Primary).document_id;
        let cursor = self
            .document(primary_doc_id)
            .map_or(0, |doc| doc.buffer.cursor());
        let preceding = self
            .workspace
            .outline_cache
            .entries
            .partition_point(|entry| entry.start_byte <= cursor);
        self.workspace.outline_cache.selected = preceding.saturating_sub(1);
        self.ensure_outline_page_contains_selected();
    }

    pub(super) fn ensure_outline_page_contains_selected(&mut self) {
        let per_page = self.outline_per_page().max(1);
        let selected = self.workspace.outline_cache.selected;
        if selected < self.workspace.outline_cache.page_start
            || selected >= self.workspace.outline_cache.page_start + per_page
        {
            self.workspace.outline_cache.page_start = (selected / per_page) * per_page;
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
        if self.workspace.is_split() && !self.disable_split_screen() {
            // A distinct dirty secondary failed to save: stay in
            // split screen and never drop its document.
            return RefreshMode::QualityGc16;
        }
        if self.workspace.active_pane != PaneId::Primary {
            self.workspace
                .save_pane_cursor_from_buffer(self.workspace.active_pane);
            self.workspace.active_pane = PaneId::Primary;
            self.workspace
                .restore_pane_cursor_to_buffer(PaneId::Primary);
        }
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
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
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.workspace.sync_active_pane_from_buffer();
        self.refresh_outline_cache();
        self.sync_outline_selection_to_cursor();
        self.workspace.set_outline_focused(true);
        RefreshMode::QualityGc16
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
        if index >= self.workspace.outline_cache.entries.len() {
            return RefreshMode::None;
        }
        let target_para = self.workspace.outline_cache.entries[index].para_idx;
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.refresh_outline_cache();
        let index = self
            .workspace
            .outline_cache
            .entries
            .iter()
            .position(|entry| entry.para_idx == target_para)
            .unwrap_or(index)
            .min(self.workspace.outline_cache.entries.len().saturating_sub(1));
        if self.workspace.outline_cache.entries.is_empty() {
            return RefreshMode::None;
        }
        let start_byte = self.workspace.outline_cache.entries[index].start_byte;
        self.workspace.outline_cache.selected = index;
        self.ensure_outline_page_contains_selected();
        self.doc_buffer_mut().move_cursor(start_byte, false);
        self.viewport_mut().reset_to_cursor();
        self.workspace.set_outline_focused(false);
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.sync_inactive_pane_with_document();
        RefreshMode::QualityGc16
    }

    /// Alt+Up/Alt+Down while the outline is focused: swaps the
    /// selected section with its sibling and follows it with the
    /// selection and paging. Read-only documents and draft-focus
    /// mode block the move.
    pub(super) fn move_selected_outline_section(&mut self, direction: isize) -> RefreshMode {
        self.refresh_outline_cache();
        if self.workspace.outline_cache.entries.is_empty() {
            return RefreshMode::None;
        }
        let primary_doc_id = self.pane(PaneId::Primary).document_id;
        if self
            .document(primary_doc_id)
            .is_some_and(|doc| doc.is_read_only())
        {
            self.set_notice(READ_ONLY_NOTICE);
            return RefreshMode::QualityGc16;
        }
        if self.config().draft_focus_mode {
            return RefreshMode::None;
        }
        let selected_para =
            self.workspace.outline_cache.entries[self.workspace.outline_cache.selected].para_idx;
        let Some(doc_idx) = self.workspace.document_index(primary_doc_id) else {
            return RefreshMode::None;
        };
        let Some(new_para) = self.workspace.documents[doc_idx]
            .buffer
            .move_section(selected_para, direction)
        else {
            return RefreshMode::None;
        };
        self.set_document_dirty(primary_doc_id, true);
        self.pane_mut(PaneId::Primary).viewport.reset_to_cursor();
        self.workspace.save_pane_cursor_from_buffer(PaneId::Primary);
        self.workspace.sync_inactive_pane_with_document();
        self.refresh_outline_cache();
        if let Some(index) = self
            .workspace
            .outline_cache
            .entries
            .iter()
            .position(|entry| entry.para_idx == new_para)
        {
            self.workspace.outline_cache.selected = index;
            self.ensure_outline_page_contains_selected();
        }
        RefreshMode::QualityGc16
    }

    fn move_outline_selection(&mut self, new_selected: usize) -> RefreshMode {
        if self.workspace.outline_cache.entries.is_empty() {
            return RefreshMode::None;
        }
        let clamped = new_selected.min(self.workspace.outline_cache.entries.len() - 1);
        if clamped == self.workspace.outline_cache.selected {
            return RefreshMode::None;
        }
        self.workspace.outline_cache.selected = clamped;
        self.ensure_outline_page_contains_selected();
        RefreshMode::QualityGc16
    }

    /// Key handling while keyboard focus is in the outline list.
    /// Nothing here may leak general typing or IME into the editor;
    /// Alt+Arrow chapter moves are intercepted ahead of the editor's
    /// paragraph-move handling.
    pub(super) fn handle_outline_focused_stroke(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        // The cached list may be stale if the buffer changed behind
        // the outline (undo, menu actions); refresh before acting.
        self.refresh_outline_cache();
        let finish = |mode: RefreshMode| {
            if was_menu_open {
                RefreshMode::ForceFull
            } else {
                mode
            }
        };
        // Alt+Up/Down (plus vertical-RL Right/Left): whole-section move.
        if stroke.alt && !stroke.ctrl {
            let dir = Self::alt_move_direction(self.config().direction, stroke.key);
            return finish(match dir {
                Some(dir) => self.move_selected_outline_section(dir),
                None => RefreshMode::None,
            });
        }
        if stroke.ctrl {
            if stroke.alt {
                return finish(RefreshMode::None);
            }
            if let Some(mode) = self.handle_common_ctrl_shortcut(stroke.key) {
                return finish(mode);
            }
            let mode = match stroke.key {
                KeyCode::G => self.toggle_outline(),
                KeyCode::W => self.focus_primary_editor(),
                KeyCode::E => self.toggle_split_screen(),
                // Phase 4C: Ctrl+B from the outline closes the outline
                // (inside the backup-open path) and compares against .bak.
                KeyCode::B => self.toggle_split_diff(),
                _ => RefreshMode::None,
            };
            return finish(mode);
        }
        let mode = match stroke.key {
            KeyCode::Up => {
                let next = self.workspace.outline_cache.selected.saturating_sub(1);
                self.move_outline_selection(next)
            }
            KeyCode::Down => {
                let next = self.workspace.outline_cache.selected.saturating_add(1);
                self.move_outline_selection(next)
            }
            KeyCode::PageUp => {
                let per_page = self.outline_per_page();
                let next = self
                    .workspace
                    .outline_cache
                    .selected
                    .saturating_sub(per_page);
                self.move_outline_selection(next)
            }
            KeyCode::PageDown => {
                let per_page = self.outline_per_page();
                let next = self
                    .workspace
                    .outline_cache
                    .selected
                    .saturating_add(per_page);
                self.move_outline_selection(next)
            }
            KeyCode::Enter => {
                let selected = self.workspace.outline_cache.selected;
                self.jump_to_outline_entry(selected)
            }
            KeyCode::Escape => self.focus_primary_editor(),
            _ => RefreshMode::None,
        };
        finish(mode)
    }
}
