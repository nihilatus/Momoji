//! Phase 4C split-diff mode: diff cache, `Ctrl+B` `.bak` comparison,
//! `Alt+PageUp`/`Alt+PageDown` hunk navigation, and synchronized
//! scrolling between the two panes.
//!
//! Side convention: Secondary is the `left` (baseline / `.bak`) document
//! and Primary is the `right` (current manuscript), so paragraphs added
//! to the current manuscript read as `Inserted` on the Primary side and
//! paragraphs removed from it read as `Deleted` on the Secondary side.

use super::{DocumentId, PaneId, RefreshMode, WriterApp};
use crate::sys_util::{perf_debug_enabled, perf_us_display, PerfMs};
use crate::writer::{
    diff_hunk_index_at, diff_paragraph_trees, diff_paragraph_trees_timed, map_para_across_diff,
    next_diff_hunk, prev_diff_hunk, DiffHunk, DiffKind,
};
use std::time::Instant;

/// Japanese notice shown when `Ctrl+B` finds no `.bak` backup.
pub(super) const NO_BACKUP_NOTICE: &str = "バックアップ(.bak)がありません";

/// Which end of the non-Equal hunk list a diff jump ran into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundaryEdge {
    First,
    Last,
}

/// Jump origin as a position in the non-Equal hunk list, before stepping.
enum DiffAnchor {
    /// Previous jump's hunk: always step.
    Current(usize),
    /// Inside a changed hunk: stay on it, except forward from
    /// inside it / backward from its start, which step away.
    Containing { pos: usize, at_start: bool },
    /// Outside any changed hunk: nearest changed hunk, if any.
    Fallback(Option<usize>),
}

/// Pure Alt+PageUp/Down stepping: anchor position in the non-Equal
/// hunk list (`total` entries) -> target position or hit boundary.
fn resolve_diff_target_pos(
    total: usize,
    forward: bool,
    anchor: DiffAnchor,
) -> Result<usize, BoundaryEdge> {
    let step = |pos: usize| match (forward, pos) {
        (true, p) if p + 1 < total => Ok(p + 1),
        (true, _) => Err(BoundaryEdge::Last),
        (false, 0) => Err(BoundaryEdge::First),
        (false, p) => Ok(p - 1),
    };
    let boundary = if forward {
        BoundaryEdge::Last
    } else {
        BoundaryEdge::First
    };
    match anchor {
        DiffAnchor::Current(pos) => step(pos),
        DiffAnchor::Containing { pos, at_start } => {
            if at_start {
                // At hunk start: forward lands here; backward steps to previous.
                if forward {
                    Ok(pos)
                } else {
                    step(pos)
                }
            } else {
                // Inside hunk: forward steps to next; backward rewinds to start.
                if forward {
                    step(pos)
                } else {
                    Ok(pos)
                }
            }
        }
        DiffAnchor::Fallback(pos) => pos.ok_or(boundary),
    }
}

impl WriterApp {
    /// True only in the fully-active split-diff configuration: split on,
    /// both panes open, distinct documents, diff toggled on.
    pub fn is_split_diff_active(&self) -> bool {
        self.workspace.split_diff_state().is_some()
            && self.workspace.panes[PaneId::Primary.index()].document_id
                != self.workspace.panes[PaneId::Secondary.index()].document_id
    }

    /// Cached diff hunks (rebuilds first when documents have changed).
    pub fn split_diff_hunks(&mut self) -> &[DiffHunk] {
        self.ensure_diff_cache();
        match self.workspace.split_diff_state() {
            Some(state) => &state.cache.hunks,
            None => &[],
        }
    }

    pub(super) fn clear_split_diff_state(&mut self) {
        self.workspace.clear_split_diff_state();
    }

    fn diff_cache_key_now(&self) -> Option<(u64, u64, u64, u64, u64, u64)> {
        let left_id = self.pane(PaneId::Secondary).document_id;
        let right_id = self.pane(PaneId::Primary).document_id;
        let left_idx = self.workspace.document_index(left_id)?;
        let right_idx = self.workspace.document_index(right_id)?;
        let left_buf = &self.workspace.documents[left_idx].buffer;
        let right_buf = &self.workspace.documents[right_idx].buffer;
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
        if !self.workspace.is_split()
            || self.pane(PaneId::Primary).document_id == self.pane(PaneId::Secondary).document_id
        {
            self.clear_split_diff_state();
            return;
        }
        if self.workspace.split_diff_state().is_none() {
            return;
        }
        let Some(key) = self.diff_cache_key_now() else {
            return;
        };
        if self
            .workspace
            .split_diff_state()
            .is_some_and(|state| state.cache.key == Some(key))
        {
            return;
        }
        let left_id = self.pane(PaneId::Secondary).document_id;
        let right_id = self.pane(PaneId::Primary).document_id;
        let left_idx = self
            .workspace
            .document_index(left_id)
            .expect("secondary document must be open");
        let right_idx = self
            .workspace
            .document_index(right_id)
            .expect("primary document must be open");
        // ParagraphTree clones are O(1) (shared Arc root).
        let left_tree = self.workspace.documents[left_idx]
            .buffer
            .paragraph_tree()
            .clone();
        let right_tree = self.workspace.documents[right_idx]
            .buffer
            .paragraph_tree()
            .clone();
        let perf = perf_debug_enabled();
        let t0 = perf.then(Instant::now);
        let (hunks, tier1_stats) = if perf {
            let (hunks, stats) = diff_paragraph_trees_timed(&left_tree, &right_tree);
            (hunks, Some(stats))
        } else {
            (diff_paragraph_trees(&left_tree, &right_tree), None)
        };
        let rebuilt_version = if let Some(state) = self.workspace.split_diff_state_mut() {
            state.cache.key = Some(key);
            state.cache.hunks = hunks;
            state.cache.version = state.cache.version.wrapping_add(1);
            state.current_hunk = None;
            Some(state.cache.version)
        } else {
            None
        };
        if let Some(version) = rebuilt_version {
            self.workspace.diff_version = version;
            if let (Some(t), Some(stats)) = (t0, tier1_stats) {
                eprintln!(
                    "[perf][diff][tier1] version={} total={} collect_sigs={} diff_slices={} paras={}/{} mid={}/{} hunks={} changed={}",
                    version,
                    PerfMs(t.elapsed()),
                    perf_us_display(stats.collect_sigs_us),
                    perf_us_display(stats.diff_slices_us),
                    stats.left_paras,
                    stats.right_paras,
                    stats.mid_left,
                    stats.mid_right,
                    stats.hunks,
                    stats.changed_hunks,
                );
            }
        }
    }

    /// `Ctrl+B` (and the `[ 原稿 ]` 差分比較 button): toggles split-diff
    /// in a distinct-document split; otherwise opens the primary
    /// document's `.bak` backup as a read-only Secondary comparison.
    pub fn toggle_split_diff(&mut self) -> RefreshMode {
        let distinct = self.workspace.is_split()
            && self.pane(PaneId::Primary).document_id != self.pane(PaneId::Secondary).document_id;
        if distinct {
            if self.workspace.split_diff_state().is_some() {
                self.workspace.disable_split_diff();
                self.set_notice("差分比較 OFF");
            } else {
                self.workspace.enable_split_diff();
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
        let Some(primary_idx) = self.workspace.document_index(primary_doc_id) else {
            return RefreshMode::None;
        };
        let primary_draft_id = self.workspace.documents[primary_idx].draft_id.clone();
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
        if !self.flush_dirty_secondary_if_distinct() {
            return RefreshMode::QualityGc16;
        }

        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.workspace
            .save_pane_cursor_from_buffer(self.workspace.active_pane);

        // The backup exists: only now may the outline close. Entering
        // split drops any live diff state (the old flag sequence set
        // `split_diff_enabled = false` here); it is re-enabled below
        // once the backup document is assigned.
        self.workspace.enter_split();
        self.workspace.active_pane = PaneId::Primary;
        self.workspace
            .restore_pane_cursor_to_buffer(PaneId::Primary);

        // The `.bak` document is a separate DocumentState (distinct
        // draft_id), loaded read-only; it is never shared with the
        // writable primary manuscript.
        let bak_draft_id = bak_record.summary.id.clone();
        let bak_doc_id = match self.document_by_draft_id(&bak_draft_id) {
            Some(existing) => existing.id,
            None => {
                self.workspace
                    .add_clean_document_from_tree(bak_draft_id, bak_record.tree, true)
            }
        };
        debug_assert_ne!(bak_doc_id, primary_doc_id);
        self.workspace
            .assign_document_to_pane(PaneId::Secondary, bak_doc_id);
        self.workspace.close_unreferenced_documents();

        self.workspace.enable_split_diff();
        self.ensure_diff_cache();
        self.set_notice("差分比較 ON");
        // Opening split-diff against the `.bak` aligns the Secondary
        // viewport with the Primary cursor paragraph (once; see
        // `toggle_split_diff`).
        self.sync_split_diff_other_viewport();
        RefreshMode::ForceFull
    }

    /// Start byte of paragraph `para_idx` in document `doc_id`
    /// (byte length for a past-end paragraph; `None` for a missing document).
    fn doc_para_start_byte(&self, doc_id: DocumentId, para_idx: usize) -> Option<usize> {
        let doc_idx = self.workspace.document_index(doc_id)?;
        let tree = self.workspace.documents[doc_idx].buffer.paragraph_tree();
        if para_idx >= tree.para_count() {
            Some(tree.byte_len())
        } else {
            Some(tree.paragraph_meta(para_idx).0)
        }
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
        self.doc_para_start_byte(doc_id, para_idx).unwrap_or(0)
    }

    /// Alt+PageDown / Alt+PageUp in split-diff mode; stroke parsing
    /// lives in `keymap.rs` (`JumpDiffHunk`), this only executes.
    pub(super) fn jump_to_diff_hunk(&mut self, forward: bool) -> RefreshMode {
        self.ensure_diff_cache();
        // Plan the jump inside an immutable-borrow scope so the notice
        // and pane writes below can borrow `self` mutably again.
        enum JumpPlan {
            NoDiff,
            Empty,
            Boundary(BoundaryEdge, usize),
            Jump {
                target: usize,
                target_pos: usize,
                total: usize,
                hunk: DiffHunk,
            },
        }
        let plan = {
            match self.workspace.split_diff_state() {
                None => JumpPlan::NoDiff,
                Some(diff_state) => {
                    let hunks: &[DiffHunk] = &diff_state.cache.hunks;
                    let previous_hunk = diff_state.current_hunk;
                    let diff_indices: Vec<usize> = hunks
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, hunk)| (hunk.kind != DiffKind::Equal).then_some(idx))
                        .collect();
                    if diff_indices.is_empty() {
                        JumpPlan::Empty
                    } else {
                        let total = diff_indices.len();
                        let from_left = self.workspace.active_pane == PaneId::Secondary;
                        let cursor_byte = self.doc_buffer().cursor();
                        let tree = self.doc_buffer().paragraph_tree();
                        let active_tree_para = tree.para_idx_at_byte(cursor_byte);
                        // Stateful anchor: cursor still at the previous jump's hunk start.
                        let pos_of = |idx: usize| diff_indices.iter().position(|&d| d == idx);
                        let at_hunk_start = |idx: usize| {
                            let hunk = &hunks[idx];
                            cursor_byte == self.diff_hunk_source_start_byte(hunk, from_left)
                        };
                        let current_pos = previous_hunk
                            .and_then(pos_of)
                            .filter(|&pos| at_hunk_start(diff_indices[pos]));
                        let anchor = if let Some(pos) = current_pos {
                            DiffAnchor::Current(pos)
                        } else if let Some(idx) =
                            diff_hunk_index_at(hunks, from_left, active_tree_para)
                                .filter(|&idx| hunks[idx].kind != DiffKind::Equal)
                        {
                            DiffAnchor::Containing {
                                pos: pos_of(idx).unwrap_or(0),
                                at_start: at_hunk_start(idx),
                            }
                        } else {
                            let fallback = if forward {
                                next_diff_hunk(hunks, from_left, active_tree_para)
                            } else {
                                prev_diff_hunk(hunks, from_left, active_tree_para)
                            };
                            DiffAnchor::Fallback(fallback.and_then(pos_of))
                        };
                        match resolve_diff_target_pos(total, forward, anchor) {
                            Ok(target_pos) => {
                                let target = diff_indices[target_pos];
                                JumpPlan::Jump {
                                    target,
                                    target_pos,
                                    total,
                                    hunk: hunks[target].clone(),
                                }
                            }
                            Err(edge) => JumpPlan::Boundary(edge, total),
                        }
                    }
                }
            }
        };
        match plan {
            JumpPlan::NoDiff => {
                self.set_notice("差分なし");
                RefreshMode::QualityGc16
            }
            JumpPlan::Empty => {
                if let Some(state) = self.workspace.split_diff_state_mut() {
                    state.current_hunk = None;
                }
                self.set_notice("差分なし");
                RefreshMode::QualityGc16
            }
            JumpPlan::Boundary(edge, total) => {
                let ordinal = match edge {
                    BoundaryEdge::First => 1,
                    BoundaryEdge::Last => total,
                };
                self.set_notice(format!("差分 {ordinal}/{total}"));
                RefreshMode::QualityGc16
            }
            JumpPlan::Jump {
                target,
                target_pos,
                total,
                hunk,
            } => {
                self.jump_both_panes_to_hunk(&hunk);
                if let Some(state) = self.workspace.split_diff_state_mut() {
                    state.current_hunk = Some(target);
                }
                self.set_notice(format!("差分 {}/{total}", target_pos + 1));
                RefreshMode::QualityGc16
            }
        }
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
            let Some(doc_idx) = self.workspace.document_index(doc_id) else {
                continue;
            };
            let buffer = &mut self.workspace.documents[doc_idx].buffer;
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
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.sync_inactive_pane_with_document();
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
        self.workspace.sync_active_pane_from_buffer();
        // Refresh both layout caches against their buffers first so the
        // unit numbering used below is current.
        for pane_id in PaneId::ALL {
            let doc_id = self.workspace.panes[pane_id.index()].document_id;
            if let Some(doc_idx) = self.workspace.document_index(doc_id) {
                self.workspace.panes[pane_id.index()]
                    .layout_cache
                    .sync_with_buffer(&self.workspace.documents[doc_idx].buffer);
            }
        }
        self.ensure_diff_cache();
        if !self.is_split_diff_active() {
            return;
        }

        let active_id = self.workspace.active_pane;
        let other_id = active_id.other();
        let from_left = active_id == PaneId::Secondary;

        let anchor_byte = {
            let active_idx = active_id.index();
            let pane = &self.workspace.panes[active_idx];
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
                .workspace
                .document_index(active_doc_id)
                .expect("active document open");
            self.workspace.documents[doc_idx]
                .buffer
                .paragraph_tree()
                .para_idx_at_byte(anchor_byte)
        };
        let Some(diff_state) = self.workspace.split_diff_state() else {
            return;
        };
        let mapped_para =
            map_para_across_diff(&diff_state.cache.hunks, from_left, active_tree_para);

        let other_doc_id = self.pane(other_id).document_id;
        let Some(other_byte) = self.doc_para_start_byte(other_doc_id, mapped_para) else {
            return;
        };
        let other_idx = other_id.index();
        let (layout_para, _) = self.workspace.panes[other_idx]
            .layout_cache
            .byte_to_para(other_byte);
        if let Some(info) = self.workspace.panes[other_idx]
            .layout_cache
            .paragraph_info(layout_para)
        {
            self.workspace.panes[other_idx]
                .viewport
                .set_manual_start_unit(info.para_start_unit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_diff_target_pos_covers_current_containing_and_fallback() {
        let containing = |pos: usize, at_start: bool| DiffAnchor::Containing { pos, at_start };
        let cases = [
            (true, DiffAnchor::Current(0), Ok(1)),
            (true, DiffAnchor::Current(2), Err(BoundaryEdge::Last)),
            (false, DiffAnchor::Current(2), Ok(1)),
            (false, DiffAnchor::Current(0), Err(BoundaryEdge::First)),
            (true, containing(1, true), Ok(1)),
            (true, containing(1, false), Ok(2)),
            (true, containing(2, false), Err(BoundaryEdge::Last)),
            (false, containing(1, false), Ok(1)),
            (false, containing(1, true), Ok(0)),
            (false, containing(0, true), Err(BoundaryEdge::First)),
            (true, DiffAnchor::Fallback(Some(0)), Ok(0)),
            (true, DiffAnchor::Fallback(Some(2)), Ok(2)),
            (true, DiffAnchor::Fallback(None), Err(BoundaryEdge::Last)),
            (false, DiffAnchor::Fallback(Some(0)), Ok(0)),
            (false, DiffAnchor::Fallback(None), Err(BoundaryEdge::First)),
        ];
        for (forward, anchor, expected) in cases {
            assert_eq!(resolve_diff_target_pos(3, forward, anchor), expected);
        }
        // Single diff hunk: it is both the first and the last boundary.
        let single_cases = [
            (true, DiffAnchor::Current(0), Err(BoundaryEdge::Last)),
            (false, DiffAnchor::Current(0), Err(BoundaryEdge::First)),
            (true, containing(0, true), Ok(0)),
            (true, containing(0, false), Err(BoundaryEdge::Last)),
            (false, containing(0, true), Err(BoundaryEdge::First)),
            (false, containing(0, false), Ok(0)),
            (true, DiffAnchor::Fallback(Some(0)), Ok(0)),
            (false, DiffAnchor::Fallback(Some(0)), Ok(0)),
            (true, DiffAnchor::Fallback(None), Err(BoundaryEdge::Last)),
            (false, DiffAnchor::Fallback(None), Err(BoundaryEdge::First)),
        ];
        for (forward, anchor, expected) in single_cases {
            assert_eq!(resolve_diff_target_pos(1, forward, anchor), expected);
        }
    }
}
