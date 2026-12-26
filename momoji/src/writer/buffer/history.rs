use super::{
    BufferEdit, DocumentEditKind, WriterDocumentBuffer, MAX_COALESCED_CHARS, MAX_UNDO_BYTES,
    MAX_UNDO_STEPS, MIN_GUARANTEED_UNDO_STEPS,
};
use crate::writer::cjk_rules;
use crate::writer::paragraph_tree::ParagraphTree;
use crate::writer::wal::SwapBlocksOp;

/// Undo payload: a plain text replacement, or a whole-section block
/// swap recorded as its O(1) [`SwapBlocksOp`] (40 bytes) instead of
/// retaining two full copies of the swapped chapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EditPayload {
    Replace {
        start: usize,
        removed_text: String,
        inserted_text: String,
    },
    Swap(SwapBlocksOp),
}

#[derive(Debug, Clone)]
pub(super) struct EditRecord {
    pub(super) payload: EditPayload,
    pub(super) before_cursor: usize,
    pub(super) before_sel_anchor: Option<usize>,
    pub(super) after_cursor: usize,
    pub(super) after_sel_anchor: Option<usize>,
    pub(super) kind: DocumentEditKind,
    pub(super) before_state_id: u64,
    pub(super) after_state_id: u64,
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

impl WriterDocumentBuffer {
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

    pub(super) fn push_undo(&mut self, rec: EditRecord) {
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
        self.cursor = self.snap_to_editable_position_at(rec.before_cursor);
        self.selection_anchor = rec
            .before_sel_anchor
            .map(|a| self.snap_to_editable_position_at(a));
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
        self.cursor = self.snap_to_editable_position_at(rec.after_cursor);
        self.selection_anchor = rec
            .after_sel_anchor
            .map(|a| self.snap_to_editable_position_at(a));
        self.content_state_id = rec.after_state_id;
        self.undo_bytes += edit_record_bytes(&rec);
        self.undo_stack.push_back(rec);
        self.enforce_undo_budget();
        true
    }
}
