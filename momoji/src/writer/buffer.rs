use crate::writer::cjk_rules::{
    self, next_cluster_end, prev_cluster_start, snap_to_cluster_boundary, TextMetrics,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Newline,
    Whitespace,
    Kanji,
    Hiragana,
    Katakana,
    LatinDigit,
    Punctuation,
}

/// Undo payload: a plain text replacement, or a whole-section block
/// swap recorded as its O(1) [`SwapBlocksOp`] (40 bytes) instead of
/// retaining two full copies of the swapped chapters.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EditPayload {
    Replace {
        start: usize,
        removed_text: String,
        inserted_text: String,
    },
    Swap(SwapBlocksOp),
}

#[derive(Debug, Clone)]
struct EditRecord {
    payload: EditPayload,
    before_cursor: usize,
    before_sel_anchor: Option<usize>,
    after_cursor: usize,
    after_sel_anchor: Option<usize>,
    kind: DocumentEditKind,
    before_state_id: u64,
    after_state_id: u64,
}

fn edit_record_bytes(rec: &EditRecord) -> usize {
    match &rec.payload {
        EditPayload::Replace {
            removed_text,
            inserted_text,
            ..
        } => removed_text.len() + inserted_text.len(),
        EditPayload::Swap(_) => std::mem::size_of::<SwapBlocksOp>(),
    }
}

/// The exact inverse of a block swap: applying it to the swapped
/// document restores the original `[X][smid][Y][send]` order.
fn inverse_swap_op(op: &SwapBlocksOp) -> SwapBlocksOp {
    let x_core_end = op
        .seg_start
        .saturating_add(op.y_core_end.saturating_sub(op.y_start));
    let y_start = x_core_end.saturating_add(op.y_start.saturating_sub(op.x_core_end));
    SwapBlocksOp {
        seg_start: op.seg_start,
        x_core_end,
        y_start,
        y_core_end: op.y_core_end,
        seg_end: op.seg_end,
    }
}

/// Applies one block-swap op to `tree` (same reordering as the WAL
/// replay path). Offsets come from undo-stack discipline, so they are
/// in range; out-of-range input is ignored rather than panicking.
fn apply_swap_op_to_tree(tree: &mut ParagraphTree, op: &SwapBlocksOp) {
    let (Ok(seg_start), Ok(x_core_end), Ok(y_start), Ok(y_core_end), Ok(seg_end)) = (
        usize::try_from(op.seg_start),
        usize::try_from(op.x_core_end),
        usize::try_from(op.y_start),
        usize::try_from(op.y_core_end),
        usize::try_from(op.seg_end),
    ) else {
        return;
    };
    if !(seg_start <= x_core_end
        && x_core_end <= y_start
        && y_start <= y_core_end
        && y_core_end <= seg_end
        && seg_end <= tree.byte_len())
    {
        return;
    }
    let core_x = tree.slice_cow(seg_start..x_core_end).into_owned();
    let smid = tree.slice_cow(x_core_end..y_start).into_owned();
    let core_y = tree.slice_cow(y_start..y_core_end).into_owned();
    let send = tree.slice_cow(y_core_end..seg_end).into_owned();
    let mut reordered = String::with_capacity(seg_end - seg_start);
    reordered.push_str(&core_y);
    reordered.push_str(&smid);
    reordered.push_str(&core_x);
    reordered.push_str(&send);
    tree.replace_byte_range(seg_start, seg_end, &reordered);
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

    fn alloc_state_id(&mut self) -> u64 {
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

    fn record_text_edit(&mut self, edit: BufferEdit) {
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

    /// Sets cursor and selection anchor together, snapping both to grapheme
    /// cluster boundaries. Used to restore a pane's independent cursor when
    /// two panes share one document buffer. An anchor equal to the cursor
    /// is normalized away, matching `move_cursor` semantics.
    pub fn set_cursor_and_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        let snapped_cursor = self.snap_to_cluster_boundary_at(cursor.min(self.byte_len()));
        let snapped_anchor = anchor
            .map(|a| self.snap_to_cluster_boundary_at(a.min(self.byte_len())))
            .filter(|&a| a != snapped_cursor);
        self.cursor = snapped_cursor;
        self.selection_anchor = snapped_anchor;
    }

    /// Snaps an arbitrary byte offset to the nearest preceding grapheme
    /// cluster boundary inside the containing leaf.
    pub fn snap_position_to_cluster_boundary(&self, byte_idx: usize) -> usize {
        self.snap_to_cluster_boundary_at(byte_idx.min(self.byte_len()))
    }

    pub fn clear_selection(&mut self) -> bool {
        if self.selection_anchor.is_none() {
            return false;
        }
        self.selection_anchor = None;
        true
    }

    pub fn select_all(&mut self) -> bool {
        let len = self.byte_len();
        if len == 0 {
            return false;
        }
        if self.selection_anchor == Some(0) && self.cursor == len {
            return false;
        }
        self.selection_anchor = Some(0);
        self.cursor = len;
        true
    }

    pub fn set_text(
        &mut self,
        new_text: impl Into<String>,
        new_cursor: Option<usize>,
        clear_history: bool,
    ) {
        self.pending_swaps.clear();
        let new_text = new_text.into();
        let target_cursor =
            snap_to_cluster_boundary(&new_text, new_cursor.unwrap_or(new_text.len()));
        if clear_history {
            self.tree = ParagraphTree::from_str(&new_text);
            self.cursor = target_cursor;
            self.selection_anchor = None;
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.undo_bytes = 0;
            self.doc_generation += 1;
            self.edit_version = 0;
            self.recent_edits.clear();
            self.content_state_id = self.alloc_state_id();
            self.coalesce_barrier_state = Some(self.content_state_id);
            return;
        }
        let end = self.byte_len();
        self.replace_range(
            0,
            end,
            &new_text,
            Some(target_cursor),
            None,
            DocumentEditKind::Atomic,
        );
    }

    pub fn preceding_context(&self, max_graphemes: usize) -> String {
        let target_end = self
            .selection_range()
            .map(|(s, _)| s)
            .unwrap_or(self.cursor)
            .min(self.byte_len());
        // Walk back at most `max_graphemes` cluster boundaries to find the
        // start, then copy the whole span in a single `slice_cow` instead
        // of allocating one `String` per cluster.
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

    /// Previous grapheme cluster before `byte_idx` as `(start_byte, text)`.
    pub fn prev_cluster_before(&self, byte_idx: usize) -> Option<(usize, String)> {
        let byte_idx = byte_idx.min(self.byte_len());
        if byte_idx == 0 {
            return None;
        }
        let prev = self.prev_cluster_start_at(byte_idx);
        if prev >= byte_idx {
            return None;
        }
        Some((prev, self.slice_cow(prev..byte_idx).into_owned()))
    }

    /// Next grapheme cluster at `byte_idx` as `(end_byte, text)`.
    pub fn next_cluster_at(&self, byte_idx: usize) -> Option<(usize, String)> {
        let byte_idx = byte_idx.min(self.byte_len());
        if byte_idx >= self.byte_len() {
            return None;
        }
        let next = self.next_cluster_end_at(byte_idx);
        if next <= byte_idx {
            return None;
        }
        Some((next, self.slice_cow(byte_idx..next).into_owned()))
    }

    pub fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
        new_cursor: Option<usize>,
        new_sel_anchor: Option<usize>,
        kind: DocumentEditKind,
    ) -> bool {
        let len = self.byte_len();
        let safe_start = self.snap_to_cluster_boundary_at(start.min(len));
        let safe_end = self.snap_to_cluster_boundary_at(end.min(len).max(safe_start));
        let removed = self.slice_cow(safe_start..safe_end).into_owned();
        if removed == replacement {
            return false;
        }

        let before_cursor = self.cursor;
        let before_sel_anchor = self.selection_anchor;
        let before_state_id = self.content_state_id;
        let after_state_id = self.alloc_state_id();

        self.tree
            .replace_byte_range(safe_start, safe_end, replacement);
        self.record_text_edit(BufferEdit {
            start_byte: safe_start,
            old_end_byte: safe_end,
            new_end_byte: safe_start + replacement.len(),
        });

        let after_cursor = self.snap_to_cluster_boundary_at(
            new_cursor
                .unwrap_or(safe_start + replacement.len())
                .min(self.byte_len()),
        );
        let after_sel_anchor = new_sel_anchor.map(|a| self.snap_to_cluster_boundary_at(a));

        self.cursor = after_cursor;
        self.selection_anchor = after_sel_anchor;
        self.content_state_id = after_state_id;
        let rec = EditRecord {
            payload: EditPayload::Replace {
                start: safe_start,
                removed_text: removed,
                inserted_text: replacement.to_string(),
            },
            before_cursor,
            before_sel_anchor,
            after_cursor,
            after_sel_anchor,
            kind,
            before_state_id,
            after_state_id,
        };
        self.push_undo(rec);
        self.redo_stack.clear();
        true
    }

    fn enforce_undo_budget(&mut self) {
        // Above twice the byte budget, eviction may shrink history to
        // the single most recent step: the last operation stays
        // undoable without pinning unbounded memory on a 304 MiB device.
        while self.undo_stack.len() > MAX_UNDO_STEPS
            || (self.undo_bytes > MAX_UNDO_BYTES
                && self.undo_stack.len()
                    > if self.undo_bytes > MAX_UNDO_BYTES * 2 {
                        1
                    } else {
                        MIN_GUARANTEED_UNDO_STEPS
                    })
        {
            match self.undo_stack.pop_front() {
                Some(old) => self.undo_bytes -= edit_record_bytes(&old),
                None => break,
            }
        }
    }

    fn push_undo(&mut self, rec: EditRecord) {
        if let Some(last) = self.undo_stack.back_mut() {
            let barrier_hit = self.coalesce_barrier_state == Some(last.after_state_id);
            if !barrier_hit {
                if let Some(merged) = try_coalesce(last, &rec) {
                    self.undo_bytes =
                        self.undo_bytes - edit_record_bytes(last) + edit_record_bytes(&merged);
                    *last = merged;
                    self.enforce_undo_budget();
                    return;
                }
            }
        }
        self.undo_bytes += edit_record_bytes(&rec);
        self.undo_stack.push_back(rec);
        self.enforce_undo_budget();
    }

    pub fn undo(&mut self) -> bool {
        let Some(rec) = self.undo_stack.pop_back() else {
            return false;
        };
        self.pending_swaps.clear();
        self.undo_bytes -= edit_record_bytes(&rec);
        match &rec.payload {
            EditPayload::Replace {
                start,
                removed_text,
                inserted_text,
            } => {
                let end = (*start + inserted_text.len()).min(self.byte_len());
                self.tree.replace_byte_range(*start, end, removed_text);
                self.record_text_edit(BufferEdit {
                    start_byte: *start,
                    old_end_byte: end,
                    new_end_byte: *start + removed_text.len(),
                });
            }
            EditPayload::Swap(op) => {
                let inverse = inverse_swap_op(op);
                apply_swap_op_to_tree(&mut self.tree, &inverse);
                self.record_text_edit(BufferEdit {
                    start_byte: usize::try_from(inverse.seg_start).unwrap_or(usize::MAX),
                    old_end_byte: usize::try_from(inverse.seg_end).unwrap_or(usize::MAX),
                    new_end_byte: usize::try_from(inverse.seg_end).unwrap_or(usize::MAX),
                });
            }
        }
        self.cursor = self.snap_to_cluster_boundary_at(rec.before_cursor);
        self.selection_anchor = rec
            .before_sel_anchor
            .map(|a| self.snap_to_cluster_boundary_at(a));
        self.content_state_id = rec.before_state_id;
        self.redo_stack.push_back(rec);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(rec) = self.redo_stack.pop_back() else {
            return false;
        };
        self.pending_swaps.clear();
        match &rec.payload {
            EditPayload::Replace {
                start,
                removed_text,
                inserted_text,
            } => {
                let end = (*start + removed_text.len()).min(self.byte_len());
                self.tree.replace_byte_range(*start, end, inserted_text);
                self.record_text_edit(BufferEdit {
                    start_byte: *start,
                    old_end_byte: end,
                    new_end_byte: *start + inserted_text.len(),
                });
            }
            EditPayload::Swap(op) => {
                apply_swap_op_to_tree(&mut self.tree, op);
                self.record_text_edit(BufferEdit {
                    start_byte: usize::try_from(op.seg_start).unwrap_or(usize::MAX),
                    old_end_byte: usize::try_from(op.seg_end).unwrap_or(usize::MAX),
                    new_end_byte: usize::try_from(op.seg_end).unwrap_or(usize::MAX),
                });
            }
        }
        self.cursor = self.snap_to_cluster_boundary_at(rec.after_cursor);
        self.selection_anchor = rec
            .after_sel_anchor
            .map(|a| self.snap_to_cluster_boundary_at(a));
        self.content_state_id = rec.after_state_id;
        self.undo_bytes += edit_record_bytes(&rec);
        self.undo_stack.push_back(rec);
        self.enforce_undo_budget();
        true
    }

    pub fn insert(&mut self, s: &str) -> bool {
        let inserted = crate::writer::drafts::normalize_line_endings(s);
        if inserted.is_empty() && !self.has_selection() {
            return false;
        }
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let kind = if start != end {
            DocumentEditKind::Replace
        } else {
            DocumentEditKind::Insert
        };
        self.replace_range(start, end, &inserted, None, None, kind)
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection_range() else {
            return false;
        };
        self.replace_range(s, e, "", Some(s), None, DocumentEditKind::Replace)
    }

    pub fn apply_ime_commit(&mut self, commit_text: &str, delete_before_chars: usize) -> bool {
        let (base_start, base_end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let mut start = base_start;
        if base_start == base_end && delete_before_chars > 0 {
            for _ in 0..delete_before_chars {
                start = self.prev_cluster_start_at(start);
            }
        }
        if start == base_end && commit_text.is_empty() {
            return false;
        }
        let kind = if start == base_end {
            DocumentEditKind::Insert
        } else {
            DocumentEditKind::Replace
        };
        self.replace_range(start, base_end, commit_text, None, None, kind)
    }

    pub fn backspace(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        if self.cursor == 0 {
            return false;
        }
        let prev = self.prev_cluster_start_at(self.cursor);
        self.replace_range(
            prev,
            self.cursor,
            "",
            Some(prev),
            None,
            DocumentEditKind::Backspace,
        )
    }

    pub fn delete_forward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        if self.cursor >= self.byte_len() {
            return false;
        }
        let next = self.next_cluster_end_at(self.cursor);
        self.replace_range(
            self.cursor,
            next,
            "",
            Some(self.cursor),
            None,
            DocumentEditKind::DeleteForward,
        )
    }

    pub fn move_cursor(&mut self, target_byte: usize, extend_selection: bool) -> bool {
        let snapped = self.snap_to_cluster_boundary_at(target_byte.min(self.byte_len()));
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
            if snapped == self.cursor {
                return false;
            }
            self.cursor = snapped;
            if self.selection_anchor == Some(self.cursor) {
                self.selection_anchor = None;
            }
            return true;
        }
        let had_sel = self.selection_anchor.is_some();
        self.selection_anchor = None;
        if snapped == self.cursor && !had_sel {
            return false;
        }
        self.cursor = snapped;
        true
    }

    #[cfg(test)]
    pub fn move_left(&mut self, extend_selection: bool) -> bool {
        if !extend_selection {
            if let Some((s, _)) = self.selection_range() {
                self.selection_anchor = None;
                self.cursor = s;
                return true;
            }
        }
        let prev = self.prev_cluster_start_at(self.cursor);
        self.move_cursor(prev, extend_selection)
    }

    pub fn move_word_left(&mut self, extend_selection: bool) -> bool {
        let mut pos = self.cursor;
        if pos == 0 {
            return self.move_cursor(0, extend_selection);
        }
        pos = self.prev_cluster_start_at(pos);
        let target_class = self.char_class_at_byte(pos);
        while pos > 0 {
            let p = self.prev_cluster_start_at(pos);
            if self.char_class_at_byte(p) != target_class {
                break;
            }
            pos = p;
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_word_right(&mut self, extend_selection: bool) -> bool {
        let len = self.byte_len();
        let mut pos = self.cursor;
        if pos >= len {
            return self.move_cursor(len, extend_selection);
        }
        let target_class = self.char_class_at_byte(pos);
        pos = self.next_cluster_end_at(pos);
        while pos < len && self.char_class_at_byte(pos) == target_class {
            pos = self.next_cluster_end_at(pos);
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_line_start(&mut self, extend_selection: bool) -> bool {
        let start = self.paragraph_bounds_at(self.cursor).0;
        self.move_cursor(start, extend_selection)
    }

    pub fn move_line_end(&mut self, extend_selection: bool) -> bool {
        let end = self.paragraph_bounds_at(self.cursor).1;
        self.move_cursor(end, extend_selection)
    }

    pub fn copy_selection_or_paragraph(&self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            return Some(ClipboardOpResult {
                text: self.slice_cow(s..e).into_owned(),
                is_whole_paragraph: false,
            });
        }
        if self.byte_len() == 0 {
            return None;
        }
        let para_idx = self.tree.para_idx_at_byte(self.cursor);
        let (p_start, meta) = self.tree.paragraph_meta(para_idx);
        let text = self
            .slice_cow(p_start..p_start + meta.byte_len as usize)
            .into_owned();
        Some(ClipboardOpResult {
            text,
            is_whole_paragraph: true,
        })
    }

    pub fn cut_selection_or_paragraph(&mut self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            let cut = self.slice_cow(s..e).into_owned();
            self.replace_range(s, e, "", Some(s), None, DocumentEditKind::Atomic);
            return Some(ClipboardOpResult {
                text: cut,
                is_whole_paragraph: false,
            });
        }
        if self.byte_len() == 0 {
            return None;
        }
        let para_idx = self.tree.para_idx_at_byte(self.cursor);
        let (p_start, meta) = self.tree.paragraph_meta(para_idx);
        let del_end = p_start + meta.byte_len as usize;
        let del_start = if del_end == self.byte_len() && p_start > 0 {
            p_start - 1
        } else {
            p_start
        };
        let cut = self.slice_cow(p_start..del_end).into_owned();
        self.replace_range(
            del_start,
            del_end,
            "",
            Some(del_start),
            None,
            DocumentEditKind::Atomic,
        );
        Some(ClipboardOpResult {
            text: cut,
            is_whole_paragraph: true,
        })
    }

    pub fn move_selected_paragraphs(&mut self, direction: isize) -> bool {
        if direction == 0 || self.byte_len() == 0 {
            return false;
        }
        let (sel_start, sel_end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let block_start = self.paragraph_bounds_at(sel_start).0;
        let eff_end = if sel_end > sel_start && self.tree.byte_at(sel_end - 1) == Some(b'\n') {
            sel_end - 1
        } else {
            sel_end
        };
        let block_end = self.paragraph_bounds_at(eff_end).1;

        // Old-style body end: position of `\n` (a `\r` of `\r\n` is included).
        let old_body_end =
            |start: usize, meta: &crate::writer::paragraph_tree::ParaMeta| -> usize {
                let nl = meta.nl_len as usize;
                start + meta.byte_len as usize - nl + usize::from(nl == 2)
            };

        if direction < 0 {
            if block_start == 0 {
                return false;
            }
            let block_first_para = self.tree.para_idx_at_byte(block_start);
            if block_first_para == 0 {
                return false;
            }
            let (prev_start, prev_meta) = self.tree.paragraph_meta(block_first_para - 1);
            let prev_end = old_body_end(prev_start, &prev_meta);
            let prev_para = self.slice_cow(prev_start..prev_end).into_owned();
            let cur_block = self.slice_cow(block_start..block_end).into_owned();
            let replacement = format!("{}\n{}", cur_block, prev_para);
            let shift = block_start - prev_start;
            let new_cursor = self.cursor.saturating_sub(shift);
            let new_anchor = self.selection_anchor.map(|a| a.saturating_sub(shift));
            self.replace_range(
                prev_start,
                block_end,
                &replacement,
                Some(new_cursor),
                new_anchor,
                DocumentEditKind::Atomic,
            )
        } else {
            if block_end >= self.byte_len() {
                return false;
            }
            let next_start = block_end + 1;
            let next_para_idx = self.tree.para_idx_at_byte(next_start);
            let (ns, next_meta) = self.tree.paragraph_meta(next_para_idx);
            debug_assert_eq!(ns, next_start);
            let next_end = old_body_end(next_start, &next_meta);
            let cur_block = self.slice_cow(block_start..block_end).into_owned();
            let next_para = self.slice_cow(next_start..next_end).into_owned();
            let replacement = format!("{}\n{}", next_para, cur_block);
            let shift = (next_end - next_start) + 1;
            let new_cursor = self.cursor + shift;
            let new_anchor = self.selection_anchor.map(|a| a + shift);
            self.replace_range(
                block_start,
                next_end,
                &replacement,
                Some(new_cursor),
                new_anchor,
                DocumentEditKind::Atomic,
            )
        }
    }

    /// `(block_start_byte, core_end_byte, block_end_byte)` for the
    /// paragraph block `start_para..end_para`. The "core" runs from the
    /// block start to the end of its last paragraph *body* (excluding
    /// that paragraph's terminator). When the block includes the
    /// terminal empty paragraph of a `\n`-terminated document, the
    /// effective last paragraph is the one before it, so the trailing
    /// terminator lands in the `core_end..block_end` span instead.
    /// Exclusive paragraph end with the terminal empty paragraph of a
    /// `\n`-terminated document excluded (it carries no bytes and must
    /// not count as content when measuring a trailing block).
    fn effective_block_end_para(&self, end_para: usize) -> usize {
        let total = self.tree.para_count();
        if end_para == total && total > 1 {
            let (_, meta) = self.tree.paragraph_meta(total - 1);
            if meta.byte_len == 0 && meta.nl_len == 0 {
                return total - 1;
            }
        }
        end_para
    }

    fn block_core_bounds(
        &self,
        start_para: usize,
        end_para: usize,
    ) -> Option<(usize, usize, usize)> {
        let total = self.tree.para_count();
        if start_para >= end_para || end_para > total {
            return None;
        }
        let (start_byte, _) = self.tree.paragraph_meta(start_para);
        let block_end = if end_para < total {
            self.tree.paragraph_meta(end_para).0
        } else {
            self.tree.byte_len()
        };
        let effective_end = self.effective_block_end_para(end_para);
        if effective_end <= start_para {
            return None;
        }
        let effective_last = effective_end - 1;
        let (eff_start, eff_meta) = self.tree.paragraph_meta(effective_last);
        let core_end = eff_start + eff_meta.byte_len as usize - eff_meta.nl_len as usize;
        Some((start_byte, core_end, block_end))
    }

    /// Swaps the adjacent paragraph blocks `x_start..x_end` and
    /// `x_end..y_end` as a single `Atomic` edit. The segment is
    /// re-emitted as `[Y core][X/Y separator][X core][trailing
    /// terminator]`, which keeps the two blocks on separate lines
    /// whether or not the document ends with `\n`, never invents an
    /// extra empty line, and preserves the trailing-newline status of
    /// the segment exactly.
    fn swap_adjacent_paragraph_blocks(
        &mut self,
        x_start_para: usize,
        x_end_para: usize,
        y_end_para: usize,
    ) -> bool {
        let Some((seg_start, x_core_end, _)) = self.block_core_bounds(x_start_para, x_end_para)
        else {
            return false;
        };
        let Some((y_start, y_core_end, seg_end)) = self.block_core_bounds(x_end_para, y_end_para)
        else {
            return false;
        };
        debug_assert_eq!(y_start, {
            // Y starts exactly where X's raw block ended.
            match self.block_core_bounds(x_start_para, x_end_para) {
                Some((_, _, block_end)) => block_end,
                None => usize::MAX,
            }
        });
        let core_x = self.slice_cow(seg_start..x_core_end).into_owned();
        let smid = self.slice_cow(x_core_end..y_start).into_owned();
        let core_y = self.slice_cow(y_start..y_core_end).into_owned();
        let send = self.slice_cow(y_core_end..seg_end).into_owned();
        let mut replacement = String::with_capacity(seg_end - seg_start);
        replacement.push_str(&core_y);
        replacement.push_str(&smid);
        replacement.push_str(&core_x);
        replacement.push_str(&send);

        let map_pos = |pos: usize| -> usize {
            if pos < seg_start {
                pos
            } else if pos <= x_core_end {
                // Inside X's core: follows X to its new home.
                seg_start + core_y.len() + smid.len() + (pos - seg_start)
            } else if pos < y_start {
                // Inside the X/Y separator (only reachable between
                // '\r' and '\n'): keep the same offset in the separator.
                seg_start + core_y.len() + (pos - x_core_end)
            } else if pos <= y_core_end {
                // Inside Y's core: follows Y to the segment head.
                seg_start + (pos - y_start)
            } else {
                // Inside the trailing terminator: its absolute offset
                // is unchanged because the segment length is preserved.
                pos
            }
        };
        if core_x == core_y {
            return false;
        }
        let new_cursor = map_pos(self.cursor);
        let new_anchor = self.selection_anchor.map(map_pos);
        let before_snapshot = self.tree.snapshot();
        let before_cursor = self.cursor;
        let before_sel_anchor = self.selection_anchor;
        let before_state_id = self.content_state_id;
        let after_state_id = self.alloc_state_id();

        self.tree
            .replace_byte_range(seg_start, seg_end, &replacement);
        self.record_text_edit(BufferEdit {
            start_byte: seg_start,
            old_end_byte: seg_end,
            new_end_byte: seg_end,
        });
        let after_cursor = self.snap_to_cluster_boundary_at(new_cursor.min(self.byte_len()));
        let after_sel_anchor = new_anchor.map(|a| self.snap_to_cluster_boundary_at(a));
        self.cursor = after_cursor;
        self.selection_anchor = after_sel_anchor;
        self.content_state_id = after_state_id;

        let op = SwapBlocksOp {
            seg_start: u64::try_from(seg_start).unwrap_or(u64::MAX),
            x_core_end: u64::try_from(x_core_end).unwrap_or(u64::MAX),
            y_start: u64::try_from(y_start).unwrap_or(u64::MAX),
            y_core_end: u64::try_from(y_core_end).unwrap_or(u64::MAX),
            seg_end: u64::try_from(seg_end).unwrap_or(u64::MAX),
        };
        self.push_undo(EditRecord {
            payload: EditPayload::Swap(op),
            before_cursor,
            before_sel_anchor,
            after_cursor,
            after_sel_anchor,
            kind: DocumentEditKind::Atomic,
            before_state_id,
            after_state_id,
        });
        self.redo_stack.clear();
        if self.pending_swaps.len() < MAX_PENDING_SWAPS {
            self.pending_swaps.push(PendingBlockSwap {
                before_snapshot,
                op,
                after_snapshot: self.tree.snapshot(),
                after_state_id: self.content_state_id,
            });
        }
        true
    }

    /// Moves the whole section headed by paragraph `para_idx`
    /// (including all sub-headings) up (`direction < 0`) or down
    /// (`direction > 0`), swapping it with the previous/next sibling
    /// section (the nearest heading of the same level with no
    /// lower-level heading in between). Returns the heading's new
    /// paragraph index, or `None` when there is no sibling to swap
    /// with (already first/last) or `para_idx` is not a heading.
    /// The swap is a single `Atomic` edit: one `undo()` restores the
    /// exact original text, including trailing-newline status.
    pub fn move_section(&mut self, para_idx: usize, direction: isize) -> Option<usize> {
        if direction == 0 || self.byte_len() == 0 {
            return None;
        }
        let outline = self.tree.collect_outline();
        let idx = outline.iter().position(|e| e.para_idx == para_idx)?;
        let cur = &outline[idx];
        if direction < 0 {
            let mut prev = None;
            for entry in outline[..idx].iter().rev() {
                if entry.level == cur.level {
                    prev = Some(entry);
                    break;
                }
                if entry.level < cur.level {
                    break;
                }
            }
            let prev = prev?;
            if prev.section_end_para != cur.para_idx {
                return None;
            }
            let (prev_para, cur_end) = (prev.para_idx, cur.section_end_para);
            if self.swap_adjacent_paragraph_blocks(prev_para, cur.para_idx, cur_end) {
                Some(prev_para)
            } else {
                None
            }
        } else {
            let mut next = None;
            for entry in &outline[idx + 1..] {
                if entry.level == cur.level {
                    next = Some(entry);
                    break;
                }
                if entry.level < cur.level {
                    break;
                }
            }
            let next = next?;
            if cur.section_end_para != next.para_idx {
                return None;
            }
            // The next section's length excludes the terminal empty
            // paragraph (see `effective_block_end_para`): when the
            // last chapter of a '\n'-terminated document is the swap
            // partner, counting it would report a heading position
            // one paragraph too far (inside the moved body text).
            let (cur_para, cur_end, next_end, next_len) = (
                cur.para_idx,
                cur.section_end_para,
                next.section_end_para,
                self.effective_block_end_para(next.section_end_para) - next.para_idx,
            );
            if self.swap_adjacent_paragraph_blocks(cur_para, cur_end, next_end) {
                Some(cur_para + next_len)
            } else {
                None
            }
        }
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

    fn char_class_at_byte(&self, byte_idx: usize) -> CharClass {
        if byte_idx >= self.byte_len() {
            return CharClass::Punctuation;
        }
        let (leaf_start, leaf_text) = self.tree.leaf_containing(byte_idx);
        let Some(ch) = leaf_text[byte_idx - leaf_start..].chars().next() else {
            return CharClass::Punctuation;
        };
        char_class_of(ch)
    }

    /// `(para_start, body_end)` where `body_end` is the position of the `\n`
    /// terminator (a preceding `\r` is included), matching legacy semantics.
    pub(crate) fn paragraph_bounds_at(&self, at: usize) -> (usize, usize) {
        let at = at.min(self.byte_len());
        let para_idx = self.tree.para_idx_at_byte(at);
        let (start, meta) = self.tree.paragraph_meta(para_idx);
        let nl = meta.nl_len as usize;
        let end = start + meta.byte_len as usize - nl + usize::from(nl == 2);
        (start, end)
    }
}

fn try_coalesce(prev: &EditRecord, next: &EditRecord) -> Option<EditRecord> {
    if prev.kind != next.kind {
        return None;
    }
    // Only plain text replacements coalesce; block swaps never merge
    // into (or absorb) a neighbouring edit.
    let (
        EditPayload::Replace {
            start: prev_start,
            removed_text: prev_removed,
            inserted_text: prev_inserted,
        },
        EditPayload::Replace {
            start: next_start,
            removed_text: next_removed,
            inserted_text: next_inserted,
        },
    ) = (&prev.payload, &next.payload)
    else {
        return None;
    };
    match prev.kind {
        DocumentEditKind::Insert => {
            if prev_removed.is_empty()
                && next_removed.is_empty()
                && *next_start == *prev_start + prev_inserted.len()
                && !next_inserted.contains('\n')
                && cjk_rules::grapheme_count(prev_inserted)
                    + cjk_rules::grapheme_count(next_inserted)
                    <= MAX_COALESCED_CHARS
            {
                let mut merged = prev.clone();
                if let EditPayload::Replace { inserted_text, .. } = &mut merged.payload {
                    inserted_text.push_str(next_inserted);
                }
                merged.after_cursor = next.after_cursor;
                merged.after_sel_anchor = next.after_sel_anchor;
                merged.after_state_id = next.after_state_id;
                return Some(merged);
            }
        }
        DocumentEditKind::Backspace => {
            if prev_inserted.is_empty()
                && next_inserted.is_empty()
                && *next_start + next_removed.len() == *prev_start
                && !next_removed.contains('\n')
                && cjk_rules::grapheme_count(prev_removed) + cjk_rules::grapheme_count(next_removed)
                    <= MAX_COALESCED_CHARS
            {
                let mut merged = prev.clone();
                if let EditPayload::Replace {
                    start,
                    removed_text,
                    ..
                } = &mut merged.payload
                {
                    *start = *next_start;
                    *removed_text = format!("{}{}", next_removed, prev_removed);
                }
                merged.after_cursor = next.after_cursor;
                merged.after_sel_anchor = next.after_sel_anchor;
                merged.after_state_id = next.after_state_id;
                return Some(merged);
            }
        }
        DocumentEditKind::DeleteForward
            if prev_inserted.is_empty()
                && next_inserted.is_empty()
                && *next_start == *prev_start
                && !next_removed.contains('\n')
                && cjk_rules::grapheme_count(prev_removed)
                    + cjk_rules::grapheme_count(next_removed)
                    <= MAX_COALESCED_CHARS =>
        {
            let mut merged = prev.clone();
            if let EditPayload::Replace { removed_text, .. } = &mut merged.payload {
                removed_text.push_str(next_removed);
            }
            merged.after_cursor = next.after_cursor;
            merged.after_sel_anchor = next.after_sel_anchor;
            merged.after_state_id = next.after_state_id;
            return Some(merged);
        }
        _ => {}
    }
    None
}

fn char_class_of(ch: char) -> CharClass {
    if ch == '\n' {
        return CharClass::Newline;
    }
    if ch.is_whitespace() || ch == '\u{3000}' {
        return CharClass::Whitespace;
    }
    let cp = ch as u32;
    if (0x3041..=0x309F).contains(&cp) {
        return CharClass::Hiragana;
    }
    if (0x30A0..=0x30FF).contains(&cp) || (0xFF66..=0xFF9F).contains(&cp) {
        return CharClass::Katakana;
    }
    if (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2EBEF).contains(&cp)
    {
        return CharClass::Kanji;
    }
    if ch.is_ascii_alphanumeric() {
        return CharClass::LatinDigit;
    }
    CharClass::Punctuation
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_metrics_match_text(buf: &WriterDocumentBuffer) {
        assert_eq!(buf.text_metrics(), cjk_rules::measure_text(&buf.text()));
    }

    #[test]
    fn cached_text_metrics_follow_document_edits() {
        let mut buf = WriterDocumentBuffer::new("あ");
        assert_metrics_match_text(&buf);

        assert!(buf.insert("い"));
        assert_metrics_match_text(&buf);
        assert!(buf.backspace());
        assert_metrics_match_text(&buf);
        assert!(buf.undo());
        assert_metrics_match_text(&buf);
        assert!(buf.redo());
        assert_metrics_match_text(&buf);

        buf.set_text("か\nき", None, true);
        assert_metrics_match_text(&buf);
    }

    #[test]
    fn preceding_context_returns_last_n_grapheme_clusters_including_cross_leaf() {
        // Multi-codepoint clusters (NFD dakuten, IVS, ZWJ sequence, regional
        // -indicator flag) repeated over many leaves: walking back from any
        // cursor must land on grapheme boundaries and copy whole clusters.
        let para = "あか\u{3099}葛\u{E0100}👨\u{200D}👩🇯🇵\n";
        let text = para.repeat(200);
        let boundaries = cjk_rules::grapheme_boundaries(&text);
        let mut buf = WriterDocumentBuffer::new(&text);
        for (idx, &cursor) in boundaries.iter().enumerate() {
            buf.move_cursor(cursor, false);
            for n in [0usize, 1, 3, 7, 64] {
                let start = boundaries[idx.saturating_sub(n)];
                assert_eq!(
                    buf.preceding_context(n),
                    &text[start..cursor],
                    "cursor={cursor} n={n}"
                );
            }
        }
        // With an active selection the context ends at the selection start.
        buf.move_cursor(boundaries[10], false);
        buf.move_cursor(boundaries[20], true);
        assert_eq!(
            buf.preceding_context(3),
            &text[boundaries[7]..boundaries[10]]
        );
        assert_eq!(buf.preceding_context(0), "");
    }

    fn assert_edit_sequence(original: &str, replacements: &[(&str, &str)]) {
        let mut old = original.to_string();
        let mut merged: Option<BufferEdit> = None;
        for (removed, inserted) in replacements {
            let start = old.find(removed).unwrap_or(0);
            let end = start + removed.len();
            let edit = BufferEdit {
                start_byte: start,
                old_end_byte: end,
                new_end_byte: start + inserted.len(),
            };
            old.replace_range(start..end, inserted);
            merged = Some(match merged {
                Some(previous) => previous.merge(edit),
                None => edit,
            });
        }
        let merged = merged.unwrap();
        assert_eq!(&original[..merged.start_byte], &old[..merged.start_byte]);
        assert_eq!(
            &original[merged.old_end_byte..],
            &old[merged.new_end_byte..]
        );
        let mut reapplied = original.to_string();
        reapplied.replace_range(
            merged.start_byte..merged.old_end_byte,
            &old[merged.start_byte..merged.new_end_byte],
        );
        assert_eq!(reapplied, old);
    }

    #[test]
    fn buffer_edit_merge_covers_adjacent_nested_disjoint_and_undo_redo_sequences() {
        assert_edit_sequence("abcdef", &[("cd", "X"), ("e", "YZ")]);
        assert_edit_sequence("abcdef", &[("bc", "WXYZ"), ("WXYZ", "Q")]);
        assert_edit_sequence("abcdef", &[("ab", "X"), ("ef", "Y")]);
        assert_edit_sequence("abcdef", &[("bcd", ""), ("a", "AA"), ("f", "FF")]);
        assert_edit_sequence("abcdef", &[("c", "C"), ("C", ""), ("", "Z")]);

        let mut buf = WriterDocumentBuffer::new("abc");
        assert_eq!(buf.merged_edit_since(0), Ok(None));
        buf.insert("D");
        buf.backspace();
        buf.undo();
        buf.redo();
        let merged = buf.merged_edit_since(0).unwrap().unwrap();
        let original = "abc";
        assert_eq!(
            &original[..merged.start_byte],
            &buf.text()[..merged.start_byte]
        );
        assert_eq!(
            &original[merged.old_end_byte..],
            &buf.text()[merged.new_end_byte..]
        );
        for _ in 0..super::MAX_RECENT_EDITS + 2 {
            buf.insert("x");
        }
        assert_eq!(buf.merged_edit_since(0), Err(()));
        assert_eq!(buf.merged_edit_since(buf.edit_version() + 1), Err(()));
        let generation = buf.doc_generation();
        buf.set_text("reset", None, true);
        assert_eq!(buf.doc_generation(), generation + 1);
        assert_eq!(buf.edit_version(), 0);
        assert_eq!(buf.merged_edit_since(0), Ok(None));
    }

    #[test]
    fn inserted_windows_line_endings_are_normalized() {
        let mut buf = WriterDocumentBuffer::new("");
        assert!(buf.insert("甲\r\n乙\r丙"));
        assert_eq!(buf.text(), "甲\n乙\n丙");
        assert_metrics_match_text(&buf);
    }

    #[test]
    fn six_hundred_undo_and_redo_steps_roundtrip() {
        let mut buf = WriterDocumentBuffer::new("");
        let mut expected = String::new();
        // Newline-terminated chunks stay separate undo steps (no
        // coalescing); 600 steps exceed the former 500-step cap.
        for i in 0..600 {
            let line = format!("文{i}\n");
            assert!(buf.insert(&line));
            expected.push_str(&line);
        }
        assert_eq!(buf.text(), expected.as_str());
        let end_cursor = buf.cursor();
        assert_eq!(end_cursor, expected.len());

        for _ in 0..600 {
            assert!(buf.undo());
        }
        assert_eq!(buf.text(), "");
        assert_eq!(buf.cursor(), 0);
        assert!(!buf.undo());

        for _ in 0..600 {
            assert!(buf.redo());
        }
        assert_eq!(buf.text(), expected.as_str());
        assert_eq!(buf.cursor(), end_cursor);
        assert!(!buf.redo());
    }

    #[test]
    fn undo_budget_evicts_oldest_beyond_eight_megabytes_but_keeps_minimum_steps() {
        let mut buf = WriterDocumentBuffer::new("");
        // Newline-terminated paragraph chunks: each insert stays leaf-local
        // and the embedded `\n` also prevents undo coalescing.
        let chunk = format!("{}\n", "あ".repeat(10_000)); // 30_001 bytes per record
        for _ in 0..300 {
            assert!(buf.insert(&chunk));
        }
        assert!(
            buf.undo_bytes <= MAX_UNDO_BYTES,
            "undo_bytes={} exceeds budget",
            buf.undo_bytes
        );
        assert!(buf.undo_stack.len() >= MIN_GUARANTEED_UNDO_STEPS);
        // The newest steps remain undoable.
        for _ in 0..MIN_GUARANTEED_UNDO_STEPS {
            assert!(buf.undo());
        }
    }

    #[test]
    fn mark_save_point_prevents_coalescing_across_the_barrier() {
        let mut buf = WriterDocumentBuffer::new("");
        assert!(buf.insert("a"));
        let saved_state = buf.content_state_id();
        buf.mark_save_point();
        assert!(buf.insert("b"));
        assert_ne!(buf.content_state_id(), saved_state);
        assert_eq!(buf.text().as_ref(), "ab");
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), "a");
        assert_eq!(buf.content_state_id(), saved_state);
        assert!(buf.redo());
        assert_eq!(buf.text().as_ref(), "ab");
    }

    #[test]
    fn paragraph_copy_cut_on_consecutive_empty_lines_preserves_lines() {
        let mut buf = WriterDocumentBuffer::new("甲\n\n乙");
        buf.move_cursor("甲\n".len(), false);
        let copied = buf.copy_selection_or_paragraph().unwrap();
        assert_eq!(copied.text, "\n");
        assert!(copied.is_whole_paragraph);
        // Cut the empty middle paragraph: the following line must survive.
        let cut = buf.cut_selection_or_paragraph().unwrap();
        assert!(cut.is_whole_paragraph);
        assert_eq!(buf.text().as_ref(), "甲\n乙");
    }

    /// Paragraph index of the heading line `marker` in `text`.
    fn heading_para(text: &str, marker: &str) -> usize {
        text.split('\n')
            .position(|line| line.trim_end_matches('\r') == marker)
            .expect("heading line must exist")
    }

    #[test]
    fn move_section_swaps_sibling_sections_with_subheadings_atomically() {
        let original = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                        # 第二章\n本文二\n# 第三章\n本文三";
        // Middle chapter up: the whole first chapter (with its
        // sub-headings) travels with it, still intact and in order.
        let mut buf = WriterDocumentBuffer::new(original);
        let second = heading_para(original, "# 第二章");
        assert_eq!(buf.move_section(second, -1), Some(0));
        let moved_up = "# 第二章\n本文二\n# 第一章\n本文一\n## 1-1\n本文1-1\n\
                        ## 1-2\n本文1-2\n# 第三章\n本文三";
        assert_eq!(buf.text().as_ref(), moved_up);
        assert_metrics_match_text(&buf);
        // One undo restores the exact original; no second record exists.
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);
        assert!(!buf.undo(), "chapter move must be a single Atomic edit");
        assert!(buf.redo());
        assert_eq!(buf.text().as_ref(), moved_up);

        // Middle chapter down (no trailing '\n' in the document).
        let mut buf = WriterDocumentBuffer::new(original);
        assert_eq!(buf.move_section(second, 1), Some(8));
        let moved_down = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                          # 第三章\n本文三\n# 第二章\n本文二";
        assert_eq!(buf.text().as_ref(), moved_down);
        assert!(!buf.text().as_ref().ends_with('\n'));
        assert_metrics_match_text(&buf);
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);
        assert!(!buf.undo());

        // First chapter up / last chapter down are no-ops, as is a
        // non-heading paragraph.
        let mut buf = WriterDocumentBuffer::new(original);
        assert_eq!(
            buf.move_section(heading_para(original, "# 第一章"), -1),
            None
        );
        assert_eq!(
            buf.move_section(heading_para(original, "# 第三章"), 1),
            None
        );
        assert_eq!(buf.move_section(1, -1), None);
        assert_eq!(buf.text().as_ref(), original);
        assert!(!buf.undo());

        // Sub-sections swap among themselves only.
        let mut buf = WriterDocumentBuffer::new(original);
        let sub12 = heading_para(original, "## 1-2");
        assert_eq!(buf.move_section(sub12, -1), Some(2));
        assert_eq!(
            buf.text().as_ref(),
            "# 第一章\n本文一\n## 1-2\n本文1-2\n## 1-1\n本文1-1\n\
             # 第二章\n本文二\n# 第三章\n本文三"
        );
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);

        let mut buf = WriterDocumentBuffer::new(original);
        let sub11 = heading_para(original, "## 1-1");
        assert_eq!(buf.move_section(sub11, 1), Some(4));
        assert_eq!(
            buf.text().as_ref(),
            "# 第一章\n本文一\n## 1-2\n本文1-2\n## 1-1\n本文1-1\n\
             # 第二章\n本文二\n# 第三章\n本文三"
        );
        // First sub-section cannot move up past its parent heading;
        // last sub-section cannot move down past the next chapter.
        let mut buf = WriterDocumentBuffer::new(original);
        assert_eq!(buf.move_section(sub11, -1), None);
        let sub12 = heading_para(original, "## 1-2");
        assert_eq!(buf.move_section(sub12, 1), None);
        assert_eq!(buf.text().as_ref(), original);
    }

    #[test]
    fn move_large_section_undo_redo_restores_text_without_retaining_chapters() {
        let first_body = "あ".repeat(10_000);
        let second_body = "い".repeat(10_000);
        let original = format!("# 第一章\n{first_body}\n# 第二章\n{second_body}\n");
        let swapped = format!("# 第二章\n{second_body}\n# 第一章\n{first_body}\n");

        let mut buf = WriterDocumentBuffer::new(&original);
        let second = heading_para(&original, "# 第二章");
        assert_eq!(buf.move_section(second, -1), Some(0));
        assert_eq!(buf.text().as_ref(), swapped);
        // The undo record is the 40-byte swap op, not two chapter copies.
        assert_eq!(buf.undo_bytes, std::mem::size_of::<SwapBlocksOp>());

        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);
        assert!(buf.redo());
        assert_eq!(buf.text().as_ref(), swapped);
        assert_eq!(buf.undo_bytes, std::mem::size_of::<SwapBlocksOp>());
        assert_metrics_match_text(&buf);
    }

    #[test]
    fn move_section_down_to_last_chapter_excludes_terminal_empty_para() {
        // With a trailing '\n', the last chapter's section range
        // includes the terminal empty paragraph; the reported new
        // heading position must exclude it, pointing at the heading
        // paragraph itself.
        let original = "# 第一章\n本文一\n# 第二章\n本文二\n";
        let mut buf = WriterDocumentBuffer::new(original);
        assert_eq!(buf.move_section(0, 1), Some(2));
        assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一\n");
        assert_eq!(buf.paragraph_tree().paragraph_body(2), "# 第一章");
        assert_metrics_match_text(&buf);
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);
        assert!(!buf.undo());

        // Moving the last chapter up reports the prev sibling's
        // heading position symmetrically.
        let mut buf = WriterDocumentBuffer::new(original);
        assert_eq!(buf.move_section(2, -1), Some(0));
        assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一\n");
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), original);
    }

    #[test]
    fn move_section_preserves_trailing_newline_status_and_cursor() {
        let terminated = "# 第一章\n本文一\n# 第二章\n本文二\n# 第三章\n本文三\n";
        // Last chapter (with '\n'-terminated document) up: the trailing
        // '\n' stays at the very end, no extra empty line appears.
        let mut buf = WriterDocumentBuffer::new(terminated);
        let third = heading_para(terminated, "# 第三章");
        // Park the cursor inside the third chapter's body.
        let body_at = terminated.find("本文三").unwrap();
        buf.move_cursor(body_at, false);
        assert_eq!(buf.move_section(third, -1), Some(2));
        let expected = "# 第一章\n本文一\n# 第三章\n本文三\n# 第二章\n本文二\n";
        assert_eq!(buf.text().as_ref(), expected);
        assert_eq!(buf.cursor(), expected.find("本文三").unwrap());
        assert_metrics_match_text(&buf);
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), terminated);
        assert_eq!(buf.cursor(), body_at);
        assert!(!buf.undo());

        // First chapter down onto the '\n'-terminated last chapter.
        let mut buf = WriterDocumentBuffer::new(terminated);
        assert_eq!(buf.move_section(0, 1), Some(2));
        assert_eq!(
            buf.text().as_ref(),
            "# 第二章\n本文二\n# 第一章\n本文一\n# 第三章\n本文三\n"
        );
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), terminated);

        // Without trailing '\n': moving the first chapter after the
        // unterminated last chapter keeps it on its own line and does
        // not append a trailing '\n'.
        let unterminated = "# 第一章\n本文一\n# 第二章\n本文二";
        let mut buf = WriterDocumentBuffer::new(unterminated);
        assert_eq!(buf.move_section(0, 1), Some(2));
        let expected = "# 第二章\n本文二\n# 第一章\n本文一";
        assert_eq!(buf.text().as_ref(), expected);
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), unterminated);
        assert!(!buf.undo());

        // Moving the unterminated last chapter to the front likewise.
        let mut buf = WriterDocumentBuffer::new(unterminated);
        assert_eq!(buf.move_section(2, -1), Some(0));
        assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一");
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), unterminated);

        // CRLF documents keep their terminators through the swap.
        let crlf = "# 一\r\n本文一\r\n# 二\r\n本文二\r\n";
        let mut buf = WriterDocumentBuffer::new(crlf);
        assert_eq!(buf.move_section(2, -1), Some(0));
        assert_eq!(buf.text().as_ref(), "# 二\r\n本文二\r\n# 一\r\n本文一\r\n");
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), crlf);
        assert_metrics_match_text(&buf);
    }
}
