mod edit;
mod history;
mod section;

use self::history::EditRecord;
use crate::writer::cjk_rules::{
    next_cluster_end, prev_cluster_start, snap_to_cluster_boundary, TextMetrics,
};
use crate::writer::inline_text::project_paragraph;
use crate::writer::paragraph_tree::{DocumentSnapshot, ParagraphTree};
use crate::writer::wal::SwapBlocksOp;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

const MAX_UNDO_STEPS: usize = 1_000;
pub(crate) const MAX_UNDO_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MIN_GUARANTEED_UNDO_STEPS: usize = 4;
const MAX_COALESCED_CHARS: usize = 32;
const MAX_RECENT_EDITS: usize = 256;
pub(crate) const MAX_PENDING_SWAPS: usize = 32;

/// A captured whole-section block swap (outline `move_section`),
/// recorded so the background saver can emit an O(1) `SwapBlocks`
/// WAL op instead of a paragraph diff over two huge chapters. The
/// snapshots are O(1) CoW `Arc` clones bracketing the swap edit; the
/// chain `prev -> before -> [swap] -> after -> current` stays valid
/// across intervening edits because every other step is diffed.
#[derive(Debug, Clone)]
pub(crate) struct PendingBlockSwap {
    pub before_snapshot: DocumentSnapshot,
    pub op: SwapBlocksOp,
    pub after_snapshot: DocumentSnapshot,
    pub after_state_id: u64,
}

/// A replacement in old-document coordinates, paired with its new-document end.
///
/// The unchanged prefix is `..start_byte`; the unchanged suffix starts at
/// `old_end_byte` in the old document and `new_end_byte` in the new document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
}

/// Maps a byte offset from old-document coordinates through `edit` into
/// new-document coordinates (Phase 4A shared-document cursor translation).
/// Offsets at or before the edit start keep left affinity (they stay before
/// inserted text); offsets at or after the old end shift by the length
/// delta; offsets inside a replaced range clamp to the edit start. The
/// caller is responsible for grapheme snapping against the new buffer.
pub fn translate_position_through_edit(pos: usize, edit: BufferEdit) -> usize {
    if pos <= edit.start_byte {
        pos
    } else if pos >= edit.old_end_byte {
        pos - edit.old_end_byte + edit.new_end_byte
    } else {
        edit.start_byte
    }
}

impl BufferEdit {
    /// Composes two consecutive edits into one old-to-new replacement range.
    pub fn merge(self, next: Self) -> Self {
        Self {
            start_byte: self.start_byte.min(next.start_byte),
            old_end_byte: self.old_end_byte + next.old_end_byte.saturating_sub(self.new_end_byte),
            new_end_byte: next.new_end_byte + self.new_end_byte.saturating_sub(next.old_end_byte),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsoluteClauseSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub is_focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardOpResult {
    pub text: String,
    pub is_whole_paragraph: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentEditKind {
    Insert,
    Backspace,
    DeleteForward,
    Replace,
    Atomic,
}

/// Pure-Rust manuscript text buffer backed by a copy-on-write paragraph
/// B-tree: O(1) snapshots/metrics, leaf-local grapheme navigation, bounded
/// diff-based coalescing Undo/Redo, and CJK word-group navigation.
pub struct WriterDocumentBuffer {
    tree: ParagraphTree,
    cursor: usize,
    selection_anchor: Option<usize>,
    undo_stack: VecDeque<EditRecord>,
    redo_stack: VecDeque<EditRecord>,
    undo_bytes: usize,
    doc_generation: u64,
    edit_version: u64,
    recent_edits: VecDeque<(u64, BufferEdit)>,
    content_state_id: u64,
    next_state_id: u64,
    coalesce_barrier_state: Option<u64>,
    pending_swaps: Vec<PendingBlockSwap>,
}

impl WriterDocumentBuffer {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let cursor = text.len();
        Self {
            tree: ParagraphTree::from_str(&text),
            cursor,
            selection_anchor: None,
            undo_stack: VecDeque::with_capacity(64),
            redo_stack: VecDeque::with_capacity(32),
            undo_bytes: 0,
            doc_generation: 1,
            edit_version: 0,
            recent_edits: VecDeque::with_capacity(MAX_RECENT_EDITS),
            content_state_id: 1,
            next_state_id: 2,
            coalesce_barrier_state: None,
            pending_swaps: Vec::new(),
        }
    }

    /// Builds a buffer directly from a streamed [`ParagraphTree`] (no
    /// intermediate full-text `String`); the cursor starts at the end,
    /// exactly like [`Self::new`], and every other field matches `new`.
    pub fn from_tree(tree: ParagraphTree) -> Self {
        let cursor = tree.byte_len();
        Self {
            tree,
            cursor,
            selection_anchor: None,
            undo_stack: VecDeque::with_capacity(64),
            redo_stack: VecDeque::with_capacity(32),
            undo_bytes: 0,
            doc_generation: 1,
            edit_version: 0,
            recent_edits: VecDeque::with_capacity(MAX_RECENT_EDITS),
            content_state_id: 1,
            next_state_id: 2,
            coalesce_barrier_state: None,
            pending_swaps: Vec::new(),
        }
    }

    /// Replaces the whole document with `tree`, equivalent to
    /// `set_text(..., clear_history: true)`: the cursor is snapped to a
    /// grapheme boundary, selection/history/recent edits are cleared,
    /// `doc_generation` advances and a fresh save-point state is minted.
    pub fn set_tree(&mut self, tree: ParagraphTree, new_cursor: Option<usize>) {
        let target_cursor = new_cursor.unwrap_or_else(|| tree.byte_len());
        self.tree = tree;
        self.cursor = self.snap_to_cluster_boundary_at(target_cursor);
        self.selection_anchor = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_bytes = 0;
        self.recent_edits.clear();
        self.pending_swaps.clear();
        self.doc_generation = self.doc_generation.wrapping_add(1);
        self.edit_version = 0;
        self.content_state_id = self.alloc_state_id();
        self.coalesce_barrier_state = Some(self.content_state_id);
    }

    /// Full text as `Cow`: borrowed when the document lives in a single leaf,
    /// owned (assembled) otherwise. Hot paths should prefer `slice_cow`.
    pub fn text(&self) -> Cow<'_, str> {
        match self.tree.as_contiguous_str() {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(self.tree.to_string_full()),
        }
    }

    pub fn to_string_full(&self) -> String {
        self.tree.to_string_full()
    }

    pub fn byte_len(&self) -> usize {
        self.tree.byte_len()
    }

    pub fn slice_cow(&self, range: Range<usize>) -> Cow<'_, str> {
        self.tree.slice_cow(range)
    }

    pub(crate) fn byte_at(&self, byte: usize) -> Option<u8> {
        self.tree.byte_at(byte)
    }

    pub fn snapshot(&self) -> DocumentSnapshot {
        self.tree.snapshot()
    }

    pub fn paragraph_tree(&self) -> &ParagraphTree {
        &self.tree
    }

    /// Clones the recorded block swaps (O(1) `Arc` clones inside)
    /// without removing them, so a failed background save never loses
    /// the ability to emit compact `SwapBlocks` WAL ops next tick.
    pub(crate) fn pending_swaps_snapshot(&self) -> Vec<PendingBlockSwap> {
        self.pending_swaps.clone()
    }

    /// Drops swaps already covered by a persisted state (spec: keep
    /// only `after_state_id > persisted_state_id` so swaps recorded
    /// while a background write was in flight survive its completion).
    pub(crate) fn retain_swaps_after_state(&mut self, persisted_state_id: u64) {
        self.pending_swaps
            .retain(|swap| swap.after_state_id > persisted_state_id);
    }

    pub(crate) fn clear_pending_swaps(&mut self) {
        self.pending_swaps.clear();
    }

    pub fn doc_generation(&self) -> u64 {
        self.doc_generation
    }

    pub fn edit_version(&self) -> u64 {
        self.edit_version
    }

    pub fn content_state_id(&self) -> u64 {
        self.content_state_id
    }

    /// Marks the current content state as a coalescing barrier: typing after a
    /// save point never merges into the undo record that produced the saved
    /// state, so one Undo returns exactly to the saved state.
    pub fn mark_save_point(&mut self) {
        self.coalesce_barrier_state = Some(self.content_state_id);
    }

    pub(super) fn alloc_state_id(&mut self) -> u64 {
        let id = self.next_state_id;
        self.next_state_id = self.next_state_id.wrapping_add(1).max(1);
        id
    }

    /// Returns the exact merged edit since `since_version`, or `Err(())` when
    /// the requested history has fallen outside the bounded edit window.
    #[allow(clippy::result_unit_err)] // `Err(())` is the window-miss signal for edit-version sync callers
    pub fn merged_edit_since(&self, since_version: u64) -> Result<Option<BufferEdit>, ()> {
        if since_version == self.edit_version {
            return Ok(None);
        }
        if since_version > self.edit_version {
            return Err(());
        }
        let first_version = since_version
            .checked_add(1)
            .expect("a version less than edit_version cannot overflow");
        let Some(&(front_version, _)) = self.recent_edits.front() else {
            return Err(());
        };
        if front_version > first_version {
            return Err(());
        }
        let mut merged: Option<BufferEdit> = None;
        let mut expected_version = first_version;
        for &(version, edit) in &self.recent_edits {
            if version < first_version {
                continue;
            }
            if version != expected_version {
                return Err(());
            }
            merged = Some(match merged {
                Some(previous) => previous.merge(edit),
                None => edit,
            });
            expected_version += 1;
        }
        if expected_version == self.edit_version + 1 {
            Ok(merged)
        } else {
            Err(())
        }
    }

    /// Returns every edit since `since_version`, in version order, or
    /// `Err(())` when the requested history has fallen outside the
    /// bounded edit window.
    #[allow(clippy::result_unit_err)] // `Err(())` is the window-miss signal for edit-version sync callers
    pub fn edits_since(&self, since_version: u64) -> Result<Vec<BufferEdit>, ()> {
        if since_version == self.edit_version {
            return Ok(Vec::new());
        }
        if since_version > self.edit_version {
            return Err(());
        }
        let first_version = since_version
            .checked_add(1)
            .expect("a version less than edit_version cannot overflow");
        let Some(&(front_version, _)) = self.recent_edits.front() else {
            return Err(());
        };
        if front_version > first_version {
            return Err(());
        }
        let mut edits = Vec::new();
        let mut expected_version = first_version;
        for &(version, edit) in &self.recent_edits {
            if version < first_version {
                continue;
            }
            if version != expected_version {
                return Err(());
            }
            edits.push(edit);
            expected_version += 1;
        }
        if expected_version == self.edit_version + 1 {
            Ok(edits)
        } else {
            Err(())
        }
    }

    pub(super) fn record_text_edit(&mut self, edit: BufferEdit) {
        self.edit_version += 1;
        self.recent_edits.push_back((self.edit_version, edit));
        if self.recent_edits.len() > MAX_RECENT_EDITS {
            self.recent_edits.pop_front();
        }
    }

    /// O(1) exact metrics from the paragraph tree summaries.
    pub fn text_metrics(&self) -> TextMetrics {
        self.tree.text_metrics()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn has_selection(&self) -> bool {
        matches!(self.selection_anchor, Some(a) if a != self.cursor)
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let a = self.selection_anchor?;
        if a == self.cursor {
            None
        } else {
            Some((a.min(self.cursor), a.max(self.cursor)))
        }
    }

    /// Current selection anchor, if any (Phase 4A per-pane cursor state).
    pub fn selection_anchor(&self) -> Option<usize> {
        self.selection_anchor
    }

    /// Snaps an arbitrary byte offset to the nearest preceding grapheme
    /// cluster boundary inside the containing leaf.
    pub fn snap_position_to_cluster_boundary(&self, byte_idx: usize) -> usize {
        self.snap_to_cluster_boundary_at(byte_idx.min(self.byte_len()))
    }

    /// Snaps an arbitrary byte offset to a valid editable grapheme boundary,
    /// skipping any non-editable inline markup/reading spans.
    pub fn snap_to_editable_position_at(&self, byte_idx: usize) -> usize {
        let len = self.byte_len();
        let clamped = byte_idx.min(len);
        if clamped == 0 || clamped == len {
            return clamped;
        }
        let (para_start, body_end, _para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped >= body_end {
            return body_end;
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph(&body);
        para_start + projected.snap_raw_offset_to_editable(clamped - para_start)
    }

    pub(crate) fn backspace_range_at(&self, byte_idx: usize) -> Option<(usize, usize)> {
        let len = self.byte_len();
        let clamped = byte_idx.min(len);
        if clamped == 0 {
            return None;
        }
        let (para_start, body_end, para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped > body_end {
            return Some((body_end, para_end));
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph(&body);
        match projected.backspace_deletion_range(clamped - para_start) {
            Some(range) => Some((para_start + range.start, para_start + range.end)),
            None if para_start > 0 => Some((self.prev_cluster_start_at(para_start), para_start)),
            None => None,
        }
    }

    pub(crate) fn forward_delete_range_at(&self, byte_idx: usize) -> Option<(usize, usize)> {
        let len = self.byte_len();
        let clamped = byte_idx.min(len);
        if clamped >= len {
            return None;
        }
        let (para_start, body_end, para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped >= body_end {
            return (para_end > body_end).then_some((body_end, para_end));
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph(&body);
        match projected.forward_delete_range(clamped - para_start) {
            Some(range) => Some((para_start + range.start, para_start + range.end)),
            None if para_end > body_end => Some((body_end, para_end)),
            None => None,
        }
    }

    pub(crate) fn normalize_editable_deletion_range(
        &self,
        start: usize,
        end: usize,
    ) -> (usize, usize) {
        let len = self.byte_len();
        let mut s = start.min(len);
        let mut e = end.min(len).max(s);
        if s == e {
            return (s, e);
        }
        let (sp_start, sp_body_end, _) = self.paragraph_raw_bounds_at(s);
        if s < sp_body_end {
            let local_end = e.min(sp_body_end) - sp_start;
            let body = self.slice_cow(sp_start..sp_body_end);
            let projected = project_paragraph(&body);
            let norm = projected.normalize_deletion_range((s - sp_start)..local_end);
            if e <= sp_body_end {
                return (sp_start + norm.start, sp_start + norm.end);
            }
            s = sp_start + norm.start;
        }
        let (ep_start, ep_body_end, _) = self.paragraph_raw_bounds_at(e);
        if ep_start != sp_start && e > ep_start && e <= ep_body_end {
            let body = self.slice_cow(ep_start..ep_body_end);
            let projected = project_paragraph(&body);
            let norm = projected.normalize_deletion_range(0..(e - ep_start));
            e = ep_start + norm.end;
        }
        (s, e)
    }

    pub fn preceding_context(&self, max_graphemes: usize) -> String {
        let target_end = self
            .selection_range()
            .map(|(s, _)| s)
            .unwrap_or(self.cursor)
            .min(self.byte_len());
        let mut pos = target_end;
        for _ in 0..max_graphemes {
            if pos == 0 {
                break;
            }
            let prev = self.prev_cluster_start_at(pos);
            if prev >= pos {
                break;
            }
            pos = prev;
        }
        self.slice_cow(pos..target_end).into_owned()
    }

    /// Previous grapheme cluster (or editable deletion range) before `byte_idx`
    /// as `(start_byte, text)`.
    pub fn prev_cluster_before(&self, byte_idx: usize) -> Option<(usize, String)> {
        let (start, end) = self.backspace_range_at(byte_idx)?;
        if start >= end {
            return None;
        }
        Some((start, self.slice_cow(start..end).into_owned()))
    }

    /// Next grapheme cluster (or editable deletion range) at `byte_idx`
    /// as `(end_byte, text)`.
    pub fn next_cluster_at(&self, byte_idx: usize) -> Option<(usize, String)> {
        let (start, end) = self.forward_delete_range_at(byte_idx)?;
        if end <= start {
            return None;
        }
        Some((end, self.slice_cow(start..end).into_owned()))
    }

    // ---- Leaf-local grapheme helpers (clusters never cross leaf edges) ----

    pub(crate) fn snap_to_cluster_boundary_at(&self, byte_idx: usize) -> usize {
        let byte_idx = byte_idx.min(self.byte_len());
        if byte_idx == 0 || byte_idx == self.byte_len() {
            return byte_idx;
        }
        let (leaf_start, leaf_text) = self.tree.leaf_containing(byte_idx);
        leaf_start + snap_to_cluster_boundary(leaf_text, byte_idx - leaf_start)
    }

    pub(crate) fn prev_cluster_start_at(&self, byte_idx: usize) -> usize {
        if byte_idx == 0 || self.byte_len() == 0 {
            return 0;
        }
        let byte_idx = byte_idx.min(self.byte_len());
        let (leaf_start, leaf_text) = self.tree.leaf_before_byte(byte_idx);
        leaf_start + prev_cluster_start(leaf_text, byte_idx - leaf_start)
    }

    pub(crate) fn next_cluster_end_at(&self, byte_idx: usize) -> usize {
        let len = self.byte_len();
        if byte_idx >= len {
            return len;
        }
        let (leaf_start, leaf_text) = self.tree.leaf_containing(byte_idx);
        leaf_start + next_cluster_end(leaf_text, byte_idx - leaf_start)
    }

    /// `(para_start, body_end)` where `body_end` is the position of the `\n`
    /// terminator, so any preceding `\r` remains inside `para_start..body_end`.
    pub(crate) fn paragraph_bounds_at(&self, at: usize) -> (usize, usize) {
        let at = at.min(self.byte_len());
        let para_idx = self.tree.para_idx_at_byte(at);
        let (start, meta) = self.tree.paragraph_meta(para_idx);
        let nl = meta.nl_len as usize;
        let end = start + meta.byte_len as usize - nl + usize::from(nl == 2);
        (start, end)
    }

    /// `(para_start, body_end, para_end)` where `body_end` excludes the full
    /// paragraph line ending (`\n` or `\r\n`) and `para_end` includes it.
    pub(crate) fn paragraph_raw_bounds_at(&self, at: usize) -> (usize, usize, usize) {
        let at = at.min(self.byte_len());
        let para_idx = self.tree.para_idx_at_byte(at);
        let (start, meta) = self.tree.paragraph_meta(para_idx);
        let para_end = start + meta.byte_len as usize;
        let body_end = para_end - meta.nl_len as usize;
        (start, body_end, para_end)
    }
}

#[cfg(test)]
mod tests;
