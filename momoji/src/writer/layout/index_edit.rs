use super::index::{
    estimate_units, estimated_entry, pack_blocks, scan_paragraph_span, BlockedParagraphIndex,
    ParaBlock, BLOCK_MAX, BLOCK_MIN,
};
use super::model::LayoutParaIdx;
use crate::writer::buffer::{translate_position_through_edit, BufferEdit, WriterDocumentBuffer};

/// One disjoint replacement segment of a multi-edit batch, in both
/// pre-batch (index) and final (buffer) coordinates.
#[derive(Debug, Clone, Copy)]
pub(super) struct DisjointEditSpan {
    pub(super) old_start: usize,
    pub(super) old_end: usize,
    pub(super) new_start: usize,
    pub(super) new_end: usize,
    pub(super) first_para: usize,
    pub(super) last_para: usize,
}

impl BlockedParagraphIndex {
    /// Applies one disjoint old-to-new replacement segment and returns
    /// paragraph IDs whose Tier-2 entries must be invalidated. Only
    /// the affected blocks are re-packed. `old_start..old_end` are in
    /// this index's (pre-segment) coordinates and
    /// `new_start..new_end` is the matching span in `buf`'s final
    /// coordinates, so several segments from one edit batch can be
    /// applied independently (in reverse document order) without
    /// rescanning the untouched paragraphs between them. The affected
    /// span is read through `buf.slice_cow` (zero-copy when it falls
    /// inside one tree leaf).
    pub(super) fn apply_edit_span(
        &mut self,
        buf: &WriterDocumentBuffer,
        old_start: usize,
        old_end: usize,
        new_start: usize,
        new_end: usize,
    ) -> Vec<u64> {
        let old_total = self.total_bytes;
        debug_assert!(old_start <= old_end);
        debug_assert!(old_end <= old_total);
        debug_assert!(new_start <= new_end);
        debug_assert!(new_end <= buf.byte_len());

        let (first_para, _) = self.byte_to_para(old_start);
        let (last_para, _) = self.byte_to_para(old_end);
        let mut first_para = first_para.get();
        let mut last_para = last_para.get();
        // Only a lone CR immediately before the edit can combine with a newly
        // inserted LF. Other paragraph-start edits retain the single-paragraph
        // fast path and the current paragraph's ID.
        let first_info = self.paragraph_info(LayoutParaIdx(first_para)).unwrap();
        if first_para > 0
            && old_start == first_info.para_start_byte
            && new_start > 0
            && buf.byte_at(new_start - 1) == Some(b'\r')
        {
            first_para -= 1;
        }
        if last_para < first_para {
            last_para = first_para;
        }

        let old_span_start = self
            .paragraph_info(LayoutParaIdx(first_para))
            .unwrap()
            .para_start_byte;
        let mut old_span_end = self
            .paragraph_info(LayoutParaIdx(last_para))
            .unwrap()
            .para_end_byte;
        if old_span_end == old_total && last_para + 1 < self.total_paras {
            // Rescanning through EOF synthesizes the required terminal empty
            // paragraph after a trailing line ending. Consume the old terminal
            // paragraph too, or that synthesized entry would be duplicated.
            last_para = self.total_paras - 1;
            old_span_end = self
                .paragraph_info(LayoutParaIdx(last_para))
                .unwrap()
                .para_end_byte;
        }
        // Final-coordinate paragraph span: the start shifts by every
        // edit before this segment, and the end is the segment's
        // final end plus the unchanged suffix of the paragraph span.
        let new_span_start = new_start - (old_start - old_span_start);
        let new_span_end = new_end + (old_span_end - old_end);
        debug_assert!(old_span_start <= old_start);
        debug_assert!(new_span_start <= new_start);
        debug_assert!(new_span_end >= new_end);
        debug_assert!(new_span_end <= buf.byte_len());
        let span_cow = buf.slice_cow(new_span_start..new_span_end);
        let new_parts = scan_paragraph_span(&span_cow, new_span_end == buf.byte_len());

        let old_first_entry = *self.entry(first_para).unwrap();
        let key = self.key;
        let single_fast_path = first_para == last_para
            && new_parts.len() == 1
            && new_parts[0].nl_len == old_first_entry.nl_len;
        if single_fast_path {
            let part = new_parts[0];
            let (block_idx, entry_idx) = self.entry_location(first_para).unwrap();
            let entry = &mut self.blocks[block_idx].entries[entry_idx];
            entry.byte_len = u32::try_from(part.byte_len).expect("paragraph exceeds 32-bit length");
            entry.visible_body_bytes = u32::try_from(part.visible_body_bytes)
                .expect("paragraph visible bytes exceed 32-bit length");
            entry.para_version += 1;
            entry.visual_units = estimate_units(
                entry.byte_len as usize,
                entry.visible_body_bytes as usize,
                part.nl_len,
                key,
            );
            entry.is_exact = false;
            let replacement = ParaBlock::new(std::mem::take(&mut self.blocks[block_idx].entries));
            self.blocks[block_idx] = replacement;
            self.recompute_totals();
            // Intermediate state: later/earlier segments of the same
            // batch may not be applied yet, so only internal
            // consistency is asserted here; the caller asserts the
            // final length once the whole batch is applied.
            self.debug_assert_consistent(self.total_bytes);
            return vec![old_first_entry.para_id];
        }

        let invalidated: Vec<u64> = (first_para..=last_para)
            .map(|idx| self.entry(idx).unwrap().para_id)
            .collect();
        let mut new_entries = Vec::with_capacity(new_parts.len());
        for (new_idx, part) in new_parts.into_iter().enumerate() {
            let (para_id, para_version) = if new_idx == 0 {
                (old_first_entry.para_id, old_first_entry.para_version + 1)
            } else {
                let id = self.next_para_id;
                self.next_para_id += 1;
                (id, 1)
            };
            let mut entry = estimated_entry(
                para_id,
                part.byte_len,
                part.visible_body_bytes,
                part.nl_len,
                key,
            );
            entry.para_version = para_version;
            new_entries.push(entry);
        }

        let (first_block, first_entry) = self.entry_location(first_para).unwrap();
        let (last_block, last_entry) = self.entry_location(last_para).unwrap();
        let first_block_para_base = self.block_para_base(first_block);
        let last_block_para_base = self.block_para_base(last_block);
        let local_first = first_para - first_block_para_base;
        let local_last = last_block_para_base - first_block_para_base + last_entry;
        debug_assert_eq!(local_first, first_entry);

        let mut combined = Vec::new();
        for block in &self.blocks[first_block..=last_block] {
            combined.extend_from_slice(&block.entries);
        }
        combined.splice(local_first..=local_last, new_entries);
        let replacement_blocks = pack_blocks(combined);
        let replacement_count = replacement_blocks.len();
        self.blocks
            .splice(first_block..=last_block, replacement_blocks);
        if replacement_count > 0 {
            self.normalize_small_block(first_block.min(self.blocks.len() - 1));
        }
        self.recompute_totals();
        self.debug_assert_consistent(self.total_bytes);
        invalidated
    }

    /// Normalizes a version-ordered edit batch into disjoint
    /// segments sorted by pre-batch coordinate. Each edit's span is
    /// mapped back to pre-batch coordinates through the edits before
    /// it and forward to final coordinates through the edits after
    /// it; edits whose affected paragraph ranges overlap or touch
    /// (including `\r`-adjacent paragraphs) merge into one segment,
    /// all others stay separate so untouched paragraphs between them
    /// are never rescanned.
    pub(super) fn disjoint_edit_spans(&self, edits: &[BufferEdit]) -> Vec<DisjointEditSpan> {
        fn map_back(mut pos: usize, prev_edits: &[BufferEdit]) -> usize {
            for edit in prev_edits.iter().rev() {
                if pos >= edit.new_end_byte {
                    pos = (pos - edit.new_end_byte) + edit.old_end_byte;
                } else if pos > edit.start_byte {
                    pos = edit.start_byte;
                }
            }
            pos
        }

        let mut spans: Vec<DisjointEditSpan> = Vec::with_capacity(edits.len());
        for (idx, edit) in edits.iter().enumerate() {
            let old_start = map_back(edit.start_byte, &edits[..idx]);
            let old_end = map_back(edit.old_end_byte, &edits[..idx]);
            let new_start = edits[idx + 1..].iter().fold(edit.start_byte, |pos, later| {
                translate_position_through_edit(pos, *later)
            });
            let new_end = edits[idx + 1..]
                .iter()
                .fold(edit.new_end_byte, |pos, later| {
                    translate_position_through_edit(pos, *later)
                });
            let first_para = self.byte_to_para(old_start).0.get();
            let last_para = self.byte_to_para(old_end).0.get();
            spans.push(DisjointEditSpan {
                old_start,
                old_end,
                new_start,
                new_end,
                first_para,
                last_para,
            });
        }
        spans.sort_by_key(|span| (span.old_start, span.old_end));

        let mut merged: Vec<DisjointEditSpan> = Vec::with_capacity(spans.len());
        for span in spans {
            match merged.last_mut() {
                Some(last) if span.first_para <= last.last_para + 1 => {
                    last.old_end = last.old_end.max(span.old_end);
                    last.new_start = last.new_start.min(span.new_start);
                    last.new_end = last.new_end.max(span.new_end);
                    last.last_para = last.last_para.max(span.last_para);
                }
                _ => merged.push(span),
            }
        }
        merged
    }

    pub(super) fn normalize_small_block(&mut self, block_idx: usize) {
        if self.blocks.len() <= 1 || self.blocks[block_idx].entries.len() >= BLOCK_MIN {
            return;
        }
        let other_idx = if block_idx > 0 {
            block_idx - 1
        } else {
            block_idx + 1
        };
        let (left_idx, right_idx) = if other_idx < block_idx {
            (other_idx, block_idx)
        } else {
            (block_idx, other_idx)
        };
        let mut combined = self.blocks[left_idx].entries.clone();
        combined.extend_from_slice(&self.blocks[right_idx].entries);
        let replacements = if combined.len() <= BLOCK_MAX {
            pack_blocks(combined)
        } else {
            let split = combined.len() / 2;
            let right = combined.split_off(split);
            vec![ParaBlock::new(combined), ParaBlock::new(right)]
        };
        self.blocks.splice(left_idx..=right_idx, replacements);
    }
}
