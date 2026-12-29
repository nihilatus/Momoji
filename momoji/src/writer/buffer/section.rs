use super::history::{EditPayload, EditRecord};
use super::{
    BufferEdit, DocumentEditKind, PendingBlockSwap, WriterDocumentBuffer, MAX_PENDING_SWAPS,
};
use crate::writer::paragraph_tree::{ParaMeta, TreeParaIdx};
use crate::writer::wal::SwapBlocksOp;

impl WriterDocumentBuffer {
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
        let old_body_end = |start: usize, meta: &ParaMeta| -> usize {
            let nl = meta.nl_len as usize;
            start + meta.byte_len as usize - nl + usize::from(nl == 2)
        };

        if direction < 0 {
            if block_start == 0 {
                return false;
            }
            let block_first_para = self.tree.para_idx_at_byte(block_start);
            let Some(prev_para_idx) = block_first_para.prev() else {
                return false;
            };
            let (prev_start, prev_meta) = self.tree.paragraph_meta(prev_para_idx);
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

    /// Exclusive paragraph end with the terminal empty paragraph of a
    /// `\n`-terminated document excluded (it carries no bytes and must
    /// not count as content when measuring a trailing block).
    fn effective_block_end_para(&self, end_para: TreeParaIdx) -> TreeParaIdx {
        let total = self.tree.para_count();
        if end_para.get() == total && total > 1 {
            let last = TreeParaIdx(total - 1);
            let (_, meta) = self.tree.paragraph_meta(last);
            if meta.byte_len == 0 && meta.nl_len == 0 {
                return last;
            }
        }
        end_para
    }

    /// `(block_start_byte, core_end_byte, block_end_byte)` for the
    /// paragraph block `start_para..end_para`. The "core" runs from the
    /// block start to the end of its last paragraph *body* (excluding
    /// that paragraph's terminator). When the block includes the
    /// terminal empty paragraph of a `\n`-terminated document, the
    /// effective last paragraph is the one before it, so the trailing
    /// terminator lands in the `core_end..block_end` span instead.
    fn block_core_bounds(
        &self,
        start_para: TreeParaIdx,
        end_para: TreeParaIdx,
    ) -> Option<(usize, usize, usize)> {
        let total = self.tree.para_count();
        if start_para >= end_para || end_para.get() > total {
            return None;
        }
        let (start_byte, _) = self.tree.paragraph_meta(start_para);
        let block_end = if end_para.get() < total {
            self.tree.paragraph_meta(end_para).0
        } else {
            self.tree.byte_len()
        };
        let effective_end = self.effective_block_end_para(end_para);
        if effective_end <= start_para {
            return None;
        }
        let effective_last = effective_end.prev()?;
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
        x_start_para: TreeParaIdx,
        x_end_para: TreeParaIdx,
        y_end_para: TreeParaIdx,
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
        let after_cursor = self.snap_to_editable_position_at(new_cursor.min(self.byte_len()));
        let after_sel_anchor = new_anchor.map(|a| self.snap_to_editable_position_at(a));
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
    pub fn move_section(&mut self, para_idx: TreeParaIdx, direction: isize) -> Option<TreeParaIdx> {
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
            let (cur_para, cur_end, next_end, next_len) = (
                cur.para_idx,
                cur.section_end_para,
                next.section_end_para,
                self.effective_block_end_para(next.section_end_para)
                    .offset_from(next.para_idx)?,
            );
            if self.swap_adjacent_paragraph_blocks(cur_para, cur_end, next_end) {
                Some(cur_para.checked_add(next_len)?)
            } else {
                None
            }
        }
    }
}
