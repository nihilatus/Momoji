//! Phase 4C split-diff mode: diff cache, `Ctrl+B` `.bak` comparison,
//! `Alt+PageUp`/`Alt+PageDown` hunk navigation, and synchronized
//! scrolling between the two panes.
//!
//! Side convention: Secondary is the `left` (baseline / `.bak`) document
//! and Primary is the `right` (current manuscript), so paragraphs added
//! to the current manuscript read as `Inserted` on the Primary side and
//! paragraphs removed from it read as `Deleted` on the Secondary side.

use super::{PaneId, RefreshMode, WriterApp};
use crate::ime::{HardwareKeyStroke, KeyCode};
use crate::writer::{diff_hunk_index_at, diff_paragraph_trees, map_para_across_diff, DiffHunk};

/// Japanese notice shown when `Ctrl+B` finds no `.bak` backup.
pub(super) const NO_BACKUP_NOTICE: &str = "バックアップ(.bak)がありません";

impl WriterApp {
    /// True only in the fully-active split-diff configuration: split on,
    /// both panes open, distinct documents, diff toggled on.
    pub fn is_split_diff_active(&self) -> bool {
        self.split_diff_enabled
            && self.split_enabled
            && self.panes[PaneId::Primary.index()].document_id
                != self.panes[PaneId::Secondary.index()].document_id
    }

    /// Cached diff hunks (rebuilds first when documents have changed).
    pub fn split_diff_hunks(&mut self) -> &[DiffHunk] {
        self.ensure_diff_cache();
        &self.diff_cache.hunks
    }

    pub(super) fn clear_split_diff_state(&mut self) {
        let had_state = self.split_diff_enabled
            || self.diff_current_hunk.is_some()
            || self.diff_cache.key.is_some()
            || !self.diff_cache.hunks.is_empty();
        self.split_diff_enabled = false;
        self.diff_current_hunk = None;
        if had_state {
            self.diff_cache.clear();
        }
    }

    fn diff_cache_key_now(&self) -> Option<(u64, u64, u64, u64, u64, u64)> {
        let left_id = self.pane(PaneId::Secondary).document_id;
        let right_id = self.pane(PaneId::Primary).document_id;
        let left_idx = self.document_index(left_id)?;
        let right_idx = self.document_index(right_id)?;
        let left_buf = &self.documents[left_idx].buffer;
        let right_buf = &self.documents[right_idx].buffer;
        Some((
            left_id,
            left_buf.doc_generation(),
            left_buf.edit_version(),
            right_id,
            right_buf.doc_generation(),
            right_buf.edit_version(),
        ))
    }

    /// Rebuilds the cached hunks only when the key (other document's
    /// generation/edit version included) changed. Scrolling, paging and
    /// cursor motion reuse the cache untouched.
    pub(super) fn ensure_diff_cache(&mut self) {
        if !self.split_enabled
            || self.pane(PaneId::Primary).document_id == self.pane(PaneId::Secondary).document_id
        {
            self.clear_split_diff_state();
            return;
        }
        if !self.split_diff_enabled {
            return;
        }
        let Some(key) = self.diff_cache_key_now() else {
            return;
        };
        if self.diff_cache.key == Some(key) {
            return;
        }
        let left_id = self.pane(PaneId::Secondary).document_id;
        let right_id = self.pane(PaneId::Primary).document_id;
        let left_idx = self
            .document_index(left_id)
            .expect("secondary document must be open");
        let right_idx = self
            .document_index(right_id)
            .expect("primary document must be open");
        // ParagraphTree clones are O(1) (shared Arc root).
        let left_tree = self.documents[left_idx].buffer.paragraph_tree().clone();
        let right_tree = self.documents[right_idx].buffer.paragraph_tree().clone();
        let hunks = diff_paragraph_trees(&left_tree, &right_tree);
        self.diff_cache.key = Some(key);
        self.diff_cache.hunks = hunks;
        self.diff_cache.version = self.diff_cache.version.wrapping_add(1);
        self.diff_current_hunk = None;
    }

    /// `Ctrl+B` (and the `[ 原稿 ]` 差分比較 button): toggles split-diff
    /// in a distinct-document split; otherwise opens the primary
    /// document's `.bak` backup as a read-only Secondary comparison.
    pub fn toggle_split_diff(&mut self) -> RefreshMode {
        let distinct = self.split_enabled
            && self.pane(PaneId::Primary).document_id != self.pane(PaneId::Secondary).document_id;
        if distinct {
            if self.split_diff_enabled {
                self.clear_split_diff_state();
                self.set_notice("差分比較 OFF");
            } else {
                self.split_diff_enabled = true;
                self.ensure_diff_cache();
                self.set_notice("差分比較 ON");
                // Opening split-diff is a sync trigger: align the other
                // pane's viewport with the active pane's paragraph once,
                // here — diff jumps / pane switches afterwards must not
                // re-sync (review P0).
                self.sync_split_diff_other_viewport();
            }
            RefreshMode::ForceFull
        } else {
            self.open_backup_diff()
        }
    }

    fn open_backup_diff(&mut self) -> RefreshMode {
        let primary_doc_id = self.pane(PaneId::Primary).document_id;
        let Some(primary_idx) = self.document_index(primary_doc_id) else {
            return RefreshMode::None;
        };
        let primary_draft_id = self.documents[primary_idx].draft_id.clone();
        // Fence any in-flight background save first: it may be updating
        // this draft's `.bak` right now, and reading it concurrently
        // would race the writer (review P1).
        self.drain_in_flight_save();
        let Some(bak_record) = self.drafts.load_backup_tree(&primary_draft_id) else {
            // Missing backup: keep the current mode (including an open
            // outline) exactly as-is and just show the notice.
            self.set_notice(NO_BACKUP_NOTICE);
            return RefreshMode::QualityGc16;
        };

        // A lingering distinct dirty document in the hidden Secondary
        // pane must be flushed before it can be dropped (same guard as
        // enabling split screen).
        let secondary_doc_id = self.pane(PaneId::Secondary).document_id;
        if secondary_doc_id != primary_doc_id {
            let secondary_dirty = self.document(secondary_doc_id).is_some_and(|doc| {
                !doc.read_only
                    && ((doc.dirty && !doc.is_saved_state()) || doc.has_uncompacted_wal())
            });
            if secondary_dirty {
                let flush = self.flush_and_save_draft_result(false);
                if !flush.manuscript_saved() {
                    self.ensure_manuscript_save_failure_notice(&flush);
                    return RefreshMode::QualityGc16;
                }
            }
        }

        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.save_pane_cursor_from_buffer(self.active_pane);

        // The backup exists: only now may the outline close.
        self.outline.open = false;
        self.outline.focused = false;

        self.split_enabled = true;
        self.split_diff_enabled = false;
        self.active_pane = PaneId::Primary;
        self.pane_mut(PaneId::Primary).clear_phantom();
        self.sync_pane_with_document(PaneId::Primary);
        let (cursor, anchor) = {
            let pane = self.pane(PaneId::Primary);
            (pane.cursor, pane.selection_anchor)
        };
        if let Some(doc_idx) = self.document_index(primary_doc_id) {
            self.documents[doc_idx]
                .buffer
                .set_cursor_and_selection(cursor, anchor);
        }

        // The `.bak` document is a separate DocumentState (distinct
        // draft_id), loaded read-only; it is never shared with the
        // writable primary manuscript.
        let bak_draft_id = bak_record.summary.id.clone();
        let bak_doc_id = match self.document_by_draft_id(&bak_draft_id) {
            Some(existing) => existing.id,
            None => self.create_document_state_from_tree(
                bak_draft_id,
                bak_record.tree,
                false,
                true,
                None,
            ),
        };
        debug_assert_ne!(bak_doc_id, primary_doc_id);
        self.assign_document_to_pane(PaneId::Secondary, bak_doc_id);
        self.close_unreferenced_documents();

        self.split_diff_enabled = true;
        self.ensure_diff_cache();
        self.set_notice("差分比較 ON");
        // Opening split-diff against the `.bak` aligns the Secondary
        // viewport with the Primary cursor paragraph (once; see
        // `toggle_split_diff`).
        self.sync_split_diff_other_viewport();
        RefreshMode::ForceFull
    }

    /// Alt+PageDown / Alt+PageUp in split-diff mode. Returns `None` when
    /// split-diff is not active so other handlers keep ownership.
    pub(super) fn handle_split_diff_navigation(
        &mut self,
        stroke: HardwareKeyStroke,
    ) -> Option<RefreshMode> {
        if !stroke.alt || stroke.ctrl || !self.is_split_diff_active() {
            return None;
        }
        let forward = match stroke.key {
            KeyCode::PageDown => true,
            KeyCode::PageUp => false,
            _ => return None,
        };
        Some(self.jump_to_diff_hunk(forward))
    }

    fn diff_hunk_source_start_byte(&self, hunk: &DiffHunk, from_left: bool) -> usize {
        let (doc_id, para_idx) = if from_left {
            (
                self.pane(PaneId::Secondary).document_id,
                hunk.left_paras.start,
            )
        } else {
            (
                self.pane(PaneId::Primary).document_id,
                hunk.right_paras.start,
            )
        };
        let Some(doc_idx) = self.document_index(doc_id) else {
            return 0;
        };
        let tree = self.documents[doc_idx].buffer.paragraph_tree();
        if para_idx >= tree.para_count() {
            tree.byte_len()
        } else {
            tree.paragraph_meta(para_idx).0
        }
    }

    fn jump_to_diff_hunk(&mut self, forward: bool) -> RefreshMode {
        self.ensure_diff_cache();
        let diff_indices: Vec<usize> = self
            .diff_cache
            .hunks
            .iter()
            .enumerate()
            .filter_map(|(idx, hunk)| (hunk.kind != crate::writer::DiffKind::Equal).then_some(idx))
            .collect();
        if diff_indices.is_empty() {
            self.diff_current_hunk = None;
            self.set_notice("差分なし");
            return RefreshMode::QualityGc16;
        }
        let total = diff_indices.len();

        let active_id = self.active_pane;
        let from_left = active_id == PaneId::Secondary;
        let cursor_byte = self.doc_buffer().cursor();
        let active_tree_para = {
            let doc_id = self.active_document_id();
            let doc_idx = self
                .document_index(doc_id)
                .expect("active document must be open");
            self.documents[doc_idx]
                .buffer
                .paragraph_tree()
                .para_idx_at_byte(cursor_byte)
        };

        // Stateful step: when the cursor still sits exactly at the hunk a
        // previous jump landed on, advance/retreat through the diff list.
        let mut target: Option<usize> = None;
        if let Some(current) = self.diff_current_hunk {
            if let Some(pos) = diff_indices.iter().position(|&idx| idx == current) {
                let hunk = self.diff_cache.hunks[current].clone();
                if cursor_byte == self.diff_hunk_source_start_byte(&hunk, from_left) {
                    if forward {
                        if pos + 1 < total {
                            target = Some(diff_indices[pos + 1]);
                        } else {
                            self.set_notice(format!("差分 {total}/{total}"));
                            return RefreshMode::QualityGc16;
                        }
                    } else if pos > 0 {
                        target = Some(diff_indices[pos - 1]);
                    } else {
                        self.set_notice(format!("差分 1/{total}"));
                        return RefreshMode::QualityGc16;
                    }
                }
            }
        }
        if target.is_none() {
            // Fresh positioning from the cursor (byte-offset bridged).
            let containing =
                diff_hunk_index_at(&self.diff_cache.hunks, from_left, active_tree_para).filter(
                    |&idx| self.diff_cache.hunks[idx].kind != crate::writer::DiffKind::Equal,
                );
            match containing {
                Some(idx) => {
                    let hunk = self.diff_cache.hunks[idx].clone();
                    let at_start =
                        cursor_byte == self.diff_hunk_source_start_byte(&hunk, from_left);
                    let pos = diff_indices.iter().position(|&d| d == idx).unwrap_or(0);
                    if forward {
                        if at_start {
                            target = Some(idx);
                        } else if pos + 1 < total {
                            target = Some(diff_indices[pos + 1]);
                        } else {
                            self.set_notice(format!("差分 {total}/{total}"));
                            return RefreshMode::QualityGc16;
                        }
                    } else if at_start {
                        if pos > 0 {
                            target = Some(diff_indices[pos - 1]);
                        } else {
                            self.set_notice(format!("差分 1/{total}"));
                            return RefreshMode::QualityGc16;
                        }
                    } else {
                        target = Some(idx);
                    }
                }
                None => {
                    target = if forward {
                        crate::writer::next_diff_hunk(
                            &self.diff_cache.hunks,
                            from_left,
                            active_tree_para,
                        )
                    } else {
                        crate::writer::prev_diff_hunk(
                            &self.diff_cache.hunks,
                            from_left,
                            active_tree_para,
                        )
                    };
                    if target.is_none() {
                        self.set_notice(if forward {
                            format!("差分 {total}/{total}")
                        } else {
                            format!("差分 1/{total}")
                        });
                        return RefreshMode::QualityGc16;
                    }
                }
            }
        }

        let target = target.expect("diff navigation target resolved");
        let hunk = self.diff_cache.hunks[target].clone();
        self.jump_both_panes_to_hunk(&hunk);
        self.diff_current_hunk = Some(target);
        let ordinal = diff_indices
            .iter()
            .position(|&idx| idx == target)
            .unwrap_or(0)
            + 1;
        self.set_notice(format!("差分 {ordinal}/{total}"));
        RefreshMode::QualityGc16
    }

    /// Moves both panes' cursors and viewports to the hunk's start on
    /// their own side (byte-offset bridged through `ParagraphTree`).
    fn jump_both_panes_to_hunk(&mut self, hunk: &DiffHunk) {
        let left_byte = self.diff_hunk_source_start_byte(hunk, true);
        let right_byte = self.diff_hunk_source_start_byte(hunk, false);
        for (pane_id, byte) in [
            (PaneId::Secondary, left_byte),
            (PaneId::Primary, right_byte),
        ] {
            let doc_id = self.pane(pane_id).document_id;
            let Some(doc_idx) = self.document_index(doc_id) else {
                continue;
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
        }
        self.sync_active_pane_from_buffer();
        self.sync_inactive_pane_with_document();
    }

    /// Synchronized scrolling: aligns the inactive pane's viewport with
    /// the paragraph corresponding (across the diff, byte-bridged) to the
    /// active pane's displayed anchor paragraph — its cursor paragraph
    /// normally, or its manually paged first paragraph while browsing.
    pub(super) fn sync_split_diff_other_viewport(&mut self) {
        if !self.is_split_diff_active() {
            return;
        }
        // The active pane's buffer cursor is authoritative; refresh the
        // pane record first so the anchor below is never stale.
        self.sync_active_pane_from_buffer();
        // Refresh both layout caches against their buffers first so the
        // unit numbering used below is current.
        for pane_id in PaneId::ALL {
            let doc_id = self.panes[pane_id.index()].document_id;
            if let Some(doc_idx) = self.document_index(doc_id) {
                self.panes[pane_id.index()]
                    .layout_cache
                    .sync_with_buffer(&self.documents[doc_idx].buffer);
            }
        }
        self.ensure_diff_cache();
        if !self.is_split_diff_active() {
            return;
        }

        let active_id = self.active_pane;
        let other_id = active_id.other();
        let from_left = active_id == PaneId::Secondary;

        let anchor_byte = {
            let active_idx = active_id.index();
            let pane = &self.panes[active_idx];
            match pane.viewport.manual_start_unit {
                Some(unit) if pane.layout_cache.total_paras() > 0 => {
                    pane.layout_cache.unit_to_para(unit).para_start_byte
                }
                _ => pane.cursor,
            }
        };
        let active_doc_id = self.pane(active_id).document_id;
        let active_tree_para = {
            let doc_idx = self
                .document_index(active_doc_id)
                .expect("active document open");
            self.documents[doc_idx]
                .buffer
                .paragraph_tree()
                .para_idx_at_byte(anchor_byte)
        };
        let mapped_para = map_para_across_diff(&self.diff_cache.hunks, from_left, active_tree_para);

        let other_doc_id = self.pane(other_id).document_id;
        let Some(other_doc_idx) = self.document_index(other_doc_id) else {
            return;
        };
        let other_byte = {
            let tree = self.documents[other_doc_idx].buffer.paragraph_tree();
            if mapped_para >= tree.para_count() {
                tree.byte_len()
            } else {
                tree.paragraph_meta(mapped_para).0
            }
        };
        let other_idx = other_id.index();
        let (layout_para, _) = self.panes[other_idx].layout_cache.byte_to_para(other_byte);
        if let Some(info) = self.panes[other_idx]
            .layout_cache
            .paragraph_info(layout_para)
        {
            self.panes[other_idx]
                .viewport
                .set_manual_start_unit(info.para_start_unit);
        }
    }
}
