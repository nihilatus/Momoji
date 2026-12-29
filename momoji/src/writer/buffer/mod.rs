mod edit;
mod history;
mod section;

use self::history::EditRecord;
use crate::writer::cjk_rules::{
    prev_cluster_start, snap_to_cluster_boundary, TextMetrics, TextMetricsConfig, TypesetProfile,
    TYPESET_PROFILE_JA,
};
use crate::writer::inline_text::{
    plan_backspace, plan_forward_delete, project_paragraph_with_mode, InlineProjectionMode,
    PlannedParagraphEdit,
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

/// Pure-Rust manuscript text buffer backed by a copy-on-write paragraph
/// B-tree: O(1) snapshots/metrics, leaf-local grapheme navigation, bounded
/// diff-based coalescing Undo/Redo, and CJK word-group navigation.
pub struct WriterDocumentBuffer {
    tree: ParagraphTree,
    cursor: usize,
    selection_anchor: Option<usize>,
    typeset_profile: TypesetProfile,
    projection_mode: InlineProjectionMode,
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
        Self::new_with_profile(initial, TYPESET_PROFILE_JA)
    }

    pub fn new_with_profile(initial: impl Into<String>, profile: TypesetProfile) -> Self {
        let text = initial.into();
        Self::from_tree_with_profile(
            ParagraphTree::from_str_with_metrics(&text, profile.metrics_config()),
            profile,
        )
    }

    /// Builds a buffer directly from a streamed [`ParagraphTree`] (no
    /// intermediate full-text `String`); the cursor starts at the end,
    /// exactly like [`Self::new`], and every other field matches `new`.
    pub fn from_tree(tree: ParagraphTree) -> Self {
        Self::from_tree_with_profile(tree, TYPESET_PROFILE_JA)
    }

    pub fn from_tree_with_profile(mut tree: ParagraphTree, profile: TypesetProfile) -> Self {
        tree.set_metrics_config(profile.metrics_config());
        let cursor = tree.byte_len();
        Self {
            tree,
            cursor,
            selection_anchor: None,
            typeset_profile: profile,
            projection_mode: profile.default_projection_mode,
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
    pub fn set_tree(&mut self, mut tree: ParagraphTree, new_cursor: Option<usize>) {
        tree.set_metrics_config(self.effective_metrics_config());
        let target_cursor = new_cursor.unwrap_or_else(|| tree.byte_len());
        self.tree = tree;
        self.cursor = self.snap_to_editable_position_at(target_cursor);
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

    fn effective_metrics_config(&self) -> TextMetricsConfig {
        TextMetricsConfig {
            projection_mode: self.projection_mode,
            genko_cols: self.typeset_profile.genko_cols,
        }
    }

    /// Active typesetting profile captured at buffer construction or last switch.
    pub fn typeset_profile(&self) -> TypesetProfile {
        self.typeset_profile
    }

    /// Updates the active typesetting profile and aligns `projection_mode` to
    /// `profile.default_projection_mode` (re-snapping cursor/selection if the
    /// projection changed) and tree metrics (even when only `genko_cols` changed).
    /// Returns `true` when `projection_mode` changed.
    pub fn set_typeset_profile(&mut self, profile: TypesetProfile) -> bool {
        let prev_mode = self.projection_mode;
        self.typeset_profile = profile;
        self.set_projection_mode(profile.default_projection_mode);
        self.tree
            .set_metrics_config(self.effective_metrics_config());
        self.projection_mode != prev_mode
    }

    /// Current inline projection mode for this buffer.
    pub fn projection_mode(&self) -> InlineProjectionMode {
        self.projection_mode
    }

    /// Updates the inline projection mode and re-snaps cursor and selection
    /// anchor to valid editable stops under the new projection.
    pub fn set_projection_mode(&mut self, mode: InlineProjectionMode) {
        if self.projection_mode == mode {
            return;
        }
        self.projection_mode = mode;
        self.tree
            .set_metrics_config(self.effective_metrics_config());
        let snapped_cursor = self.snap_to_editable_position_at(self.cursor);
        let snapped_anchor = self
            .selection_anchor
            .map(|a| self.snap_to_editable_position_at(a))
            .filter(|&a| a != snapped_cursor);
        self.cursor = snapped_cursor;
        self.selection_anchor = snapped_anchor;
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
        if len == 0 {
            return 0;
        }
        let clamped = byte_idx.min(len);
        let (para_start, body_end, para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped == len && clamped == para_end {
            return len;
        }
        if clamped >= body_end {
            return body_end;
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, self.projection_mode);
        para_start + projected.snap_raw_offset_to_editable(clamped - para_start)
    }

    pub(crate) fn step_editable_position_backward(&self, byte_idx: usize) -> usize {
        let pos = self.snap_to_editable_position_at(byte_idx);
        if pos == 0 {
            return 0;
        }
        let (para_start, body_end, _para_end) = self.paragraph_raw_bounds_at(pos);
        if pos > body_end {
            return body_end;
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, self.projection_mode);
        match projected.step_editable_cluster(pos - para_start, -1) {
            Some(rel) => para_start + rel,
            None if para_start > 0 => {
                let prev_para = self.tree.para_idx_at_byte(para_start - 1);
                let (prev_start, prev_meta) = self.tree.paragraph_meta(prev_para);
                let prev_body_end =
                    prev_start + prev_meta.byte_len as usize - prev_meta.nl_len as usize;
                self.snap_to_editable_position_at(prev_body_end)
            }
            None => 0,
        }
    }

    pub(crate) fn backspace_plan_at(&self, byte_idx: usize) -> Option<PlannedParagraphEdit> {
        let len = self.byte_len();
        let clamped = byte_idx.min(len);
        if clamped == 0 {
            return None;
        }
        let (para_start, body_end, para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped > body_end {
            return Some(PlannedParagraphEdit {
                raw_span: body_end..para_end,
                replacement: String::new(),
                post_cursor: body_end,
            });
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, self.projection_mode);
        match plan_backspace(&projected, clamped - para_start) {
            Some(mut plan) => {
                plan.raw_span.start += para_start;
                plan.raw_span.end += para_start;
                plan.post_cursor += para_start;
                Some(plan)
            }
            None if para_start > 0 => {
                let nl_start = self.prev_cluster_start_at(para_start);
                Some(PlannedParagraphEdit {
                    raw_span: nl_start..para_start,
                    replacement: String::new(),
                    post_cursor: self.snap_to_editable_position_at(nl_start),
                })
            }
            None => None,
        }
    }

    pub(crate) fn forward_delete_plan_at(&self, byte_idx: usize) -> Option<PlannedParagraphEdit> {
        let len = self.byte_len();
        let clamped = byte_idx.min(len);
        if clamped >= len {
            return None;
        }
        let (para_start, body_end, para_end) = self.paragraph_raw_bounds_at(clamped);
        if clamped >= body_end {
            return (para_end > body_end).then(|| PlannedParagraphEdit {
                raw_span: body_end..para_end,
                replacement: String::new(),
                post_cursor: body_end,
            });
        }
        let body = self.slice_cow(para_start..body_end);
        let projected = project_paragraph_with_mode(&body, self.projection_mode);
        match plan_forward_delete(&projected, clamped - para_start) {
            Some(mut plan) => {
                plan.raw_span.start += para_start;
                plan.raw_span.end += para_start;
                plan.post_cursor += para_start;
                Some(plan)
            }
            None if para_end > body_end => Some(PlannedParagraphEdit {
                raw_span: body_end..para_end,
                replacement: String::new(),
                post_cursor: body_end,
            }),
            None => None,
        }
    }

    /// Returns up to `max_graphemes` visible grapheme clusters preceding the
    /// cursor (or selection start), excluding non-editable Ruby markup/readings.
    pub fn preceding_context(&self, max_graphemes: usize) -> String {
        if max_graphemes == 0 {
            return String::new();
        }
        let target_end = self.snap_to_editable_position_at(
            self.selection_range()
                .map(|(s, _)| s)
                .unwrap_or(self.cursor)
                .min(self.byte_len()),
        );
        if target_end == 0 {
            return String::new();
        }
        let mut remaining = max_graphemes;
        let mut para_idx = self.tree.para_idx_at_byte(target_end);
        let mut chunks: Vec<String> = Vec::new();
        let mut rel_limit = {
            let (p_start, _) = self.tree.paragraph_meta(para_idx);
            Some(target_end - p_start)
        };

        loop {
            if remaining == 0 {
                break;
            }
            let (p_start, meta) = self.tree.paragraph_meta(para_idx);
            let p_len = meta.byte_len as usize;
            let body_len = p_len - meta.nl_len as usize;
            let limit = rel_limit.take().unwrap_or(p_len);

            if limit > body_len && remaining > 0 {
                chunks.push(
                    self.slice_cow(p_start + body_len..p_start + limit)
                        .into_owned(),
                );
                remaining -= 1;
            }
            let body_limit = limit.min(body_len);
            if remaining > 0 && body_limit > 0 {
                let body = self.slice_cow(p_start..p_start + body_len);
                let projected = project_paragraph_with_mode(&body, self.projection_mode);
                if projected.is_plain_identity() {
                    let mut pos = body_limit;
                    while remaining > 0 && pos > 0 {
                        let prev = prev_cluster_start(&body, pos);
                        if prev >= pos {
                            break;
                        }
                        pos = prev;
                        remaining -= 1;
                    }
                    chunks.push(body[pos..body_limit].to_string());
                } else {
                    let vis: Vec<_> = projected
                        .iter_visible_clusters()
                        .take_while(|c| c.raw_start < body_limit)
                        .collect();
                    let take = remaining.min(vis.len());
                    let mut seg = String::new();
                    for c in &vis[vis.len() - take..] {
                        seg.push_str(c.text);
                    }
                    remaining -= take;
                    chunks.push(seg);
                }
            }
            if remaining == 0 {
                break;
            }
            let Some(prev) = para_idx.prev() else {
                break;
            };
            para_idx = prev;
        }

        let total_len: usize = chunks.iter().map(String::len).sum();
        let mut out = String::with_capacity(total_len);
        for chunk in chunks.into_iter().rev() {
            out.push_str(&chunk);
        }
        out
    }

    /// Previous grapheme cluster (or editable deletion range) before `byte_idx`
    /// as `(start_byte, text)`.
    pub fn prev_cluster_before(&self, byte_idx: usize) -> Option<(usize, String)> {
        let plan = self.backspace_plan_at(byte_idx)?;
        if plan.raw_span.start >= plan.raw_span.end {
            return None;
        }
        Some((
            plan.raw_span.start,
            self.slice_cow(plan.raw_span).into_owned(),
        ))
    }

    /// Next grapheme cluster (or editable deletion range) at `byte_idx`
    /// as `(end_byte, text)`.
    pub fn next_cluster_at(&self, byte_idx: usize) -> Option<(usize, String)> {
        let plan = self.forward_delete_plan_at(byte_idx)?;
        if plan.raw_span.end <= plan.raw_span.start {
            return None;
        }
        Some((
            plan.raw_span.end,
            self.slice_cow(plan.raw_span).into_owned(),
        ))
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
