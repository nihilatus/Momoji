//! Cursor, selection, focus, and layout-cache synchronization for [`Workspace`].

use super::{PaneId, Workspace};
use crate::writer::translate_position_through_edit;

impl Workspace {
    /// Saves the pane's cursor/selection from its document buffer. For the
    /// active pane this is the authoritative direction (buffer -> pane);
    /// `seen_*` is advanced to the buffer's current version.
    pub(in crate::app) fn save_pane_cursor_from_buffer(&mut self, pane_id: PaneId) {
        let doc_id = self.pane(pane_id).document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
            return;
        };
        let (cursor, anchor, generation, version) = {
            let buffer = &self.documents[doc_idx].buffer;
            (
                buffer.cursor(),
                buffer.selection_anchor(),
                buffer.doc_generation(),
                buffer.edit_version(),
            )
        };
        let pane = self.pane_mut(pane_id);
        pane.cursor = cursor;
        pane.selection_anchor = anchor;
        pane.seen_generation = generation;
        pane.seen_edit_version = version;
    }

    pub(in crate::app) fn sync_active_pane_from_buffer(&mut self) {
        let id = self.active_pane;
        self.save_pane_cursor_from_buffer(id);
    }

    /// Translates a pane's saved cursor/selection through edits made to its
    /// document since the pane was last synchronized (the other pane's
    /// edits in same-draft dual view). Falls back to clamp+snap when the
    /// edit history window has moved past the pane or the document was
    /// wholesale replaced (generation change).
    pub(in crate::app) fn sync_pane_with_document(&mut self, pane_id: PaneId) {
        let doc_id = self.pane(pane_id).document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
            return;
        };
        let (mut cursor, mut anchor, seen_generation, seen_version) = {
            let pane = self.pane(pane_id);
            (
                pane.cursor,
                pane.selection_anchor,
                pane.seen_generation,
                pane.seen_edit_version,
            )
        };
        let (generation, version, len) = {
            let buffer = &self.documents[doc_idx].buffer;
            (
                buffer.doc_generation(),
                buffer.edit_version(),
                buffer.byte_len(),
            )
        };
        if seen_generation != generation {
            if doc_id != self.active_document_id() {
                // A different document than the active one was wholesale
                // replaced while inactive: its buffer cursor is the only
                // sensible starting point.
                cursor = self.documents[doc_idx].buffer.cursor();
                anchor = self.documents[doc_idx].buffer.selection_anchor();
            } else {
                cursor = self.documents[doc_idx]
                    .buffer
                    .snap_position_to_cluster_boundary(cursor.min(len));
                anchor = anchor.map(|a| {
                    self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(a.min(len))
                });
            }
        } else if seen_version != version {
            match self.documents[doc_idx].buffer.edits_since(seen_version) {
                Ok(edits) => {
                    // Translate through each edit in version order so
                    // edits at both ends of the file cannot merge into
                    // one bounding box that clamps a mid-file cursor
                    // back to the start; snap once against the new
                    // buffer at the end.
                    for edit in edits {
                        cursor = translate_position_through_edit(cursor, edit);
                        anchor = anchor.map(|a| translate_position_through_edit(a, edit));
                    }
                    cursor = self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(cursor.min(len));
                    anchor = anchor.map(|a| {
                        self.documents[doc_idx]
                            .buffer
                            .snap_position_to_cluster_boundary(a.min(len))
                    });
                }
                Err(()) => {
                    cursor = self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(cursor.min(len));
                    anchor = anchor.map(|a| {
                        self.documents[doc_idx]
                            .buffer
                            .snap_position_to_cluster_boundary(a.min(len))
                    });
                }
            }
        }
        if anchor == Some(cursor) {
            anchor = None;
        }
        let pane = self.pane_mut(pane_id);
        pane.cursor = cursor;
        pane.selection_anchor = anchor;
        pane.seen_generation = generation;
        pane.seen_edit_version = version;
    }

    pub(in crate::app) fn sync_inactive_pane_with_document(&mut self) {
        let other = self.active_pane.other();
        self.sync_pane_with_document(other);
    }

    /// Restores a pane's saved cursor/selection into its document buffer:
    /// clears the pane phantom, translates the saved position through any
    /// intervening edits, then writes it back as the buffer cursor.
    pub(in crate::app) fn restore_pane_cursor_to_buffer(&mut self, pane_id: PaneId) {
        self.pane_mut(pane_id).clear_phantom();
        self.sync_pane_with_document(pane_id);
        let (doc_id, cursor, anchor) = {
            let pane = self.pane(pane_id);
            (pane.document_id, pane.cursor, pane.selection_anchor)
        };
        if let Some(doc_idx) = self.document_index(doc_id) {
            self.documents[doc_idx]
                .buffer
                .set_cursor_and_selection(cursor, anchor);
        }
    }

    /// Saves the leaving pane's cursor from its buffer, switches focus to
    /// `target`, and restores `target`'s cursor back into its buffer.
    pub(in crate::app) fn switch_focus_to(&mut self, target: PaneId) {
        self.save_pane_cursor_from_buffer(self.active_pane);
        self.active_pane = target;
        self.restore_pane_cursor_to_buffer(target);
    }

    /// Ensures focus is on `PaneId::Primary`, migrating the active cursor
    /// if the Secondary pane currently holds focus.
    pub(in crate::app) fn focus_primary_if_needed(&mut self) {
        if self.active_pane != PaneId::Primary {
            self.switch_focus_to(PaneId::Primary);
        }
    }

    /// Enters split mode (with diff off) and assigns focus to Primary.
    pub(in crate::app) fn enter_split_with_primary_focus(&mut self) {
        self.enter_split();
        self.active_pane = PaneId::Primary;
    }

    /// Synchronizes `pane_id`'s layout cache against its bound document.
    pub(in crate::app) fn sync_pane_layout_cache(&mut self, pane_id: PaneId) {
        if let Some((pane, doc)) = self.pane_and_doc_mut(pane_id) {
            pane.layout_cache.sync_with_buffer(&doc.buffer);
        }
    }

    /// Moves `pane_id`'s buffer cursor, pane cursor record, and viewport
    /// directly to `byte` (clearing any selection, phantom gap, and
    /// follow anchor). Used by split-diff hunk navigation.
    pub(in crate::app) fn jump_pane_to_byte(&mut self, pane_id: PaneId, byte: usize) {
        let doc_id = self.pane(pane_id).document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
            return;
        };
        let buffer = &mut self.documents[doc_idx].buffer;
        buffer.set_cursor_and_selection(byte, None);
        let (snapped, generation, version) = (
            buffer.cursor(),
            buffer.doc_generation(),
            buffer.edit_version(),
        );
        let pane = self.pane_mut(pane_id);
        pane.cursor = snapped;
        pane.selection_anchor = None;
        pane.seen_generation = generation;
        pane.seen_edit_version = version;
        pane.clear_phantom();
        pane.viewport.reset_to_cursor();
        pane.viewport.clear_follow_anchor();
    }
}
