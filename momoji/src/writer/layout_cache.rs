use crate::config::WriterFontFamily;
use crate::ime::WritingDirection;
use crate::writer::buffer::{translate_position_through_edit, BufferEdit, WriterDocumentBuffer};
use crate::writer::layout::{
    measure_horizontal_paragraph_units, measure_vertical_paragraph_units,
    place_horizontal_paragraph, place_vertical_paragraph, CursorMoveDirection, ParagraphLayout,
    ParagraphPlaced, TextMeasurer,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const BLOCK_TARGET: usize = 128;
const BLOCK_MAX: usize = 256;
const BLOCK_MIN: usize = 64;
const MAX_CACHED_PARAS: usize = 128;
const MAX_CACHED_ITEMS: usize = 32_768;
const SHORT_DOCUMENT_PARAS: usize = 64;

/// Measurer for vertical layouts, which never measure glyphs: the vertical
/// path passes `None` (typed via this placeholder) instead of a real
/// measurer, and it is never invoked.
struct VerticalNoopMeasurer;

impl TextMeasurer for VerticalNoopMeasurer {
    fn measure_text(
        &mut self,
        _text: &str,
        _family: WriterFontFamily,
        _size_px: f32,
        _weight: i8,
    ) -> f32 {
        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutKey {
    pub direction: WritingDirection,
    pub font_family: WriterFontFamily,
    pub font_size_px: u16,
    pub font_weight: i8,
    /// Vertical: rows per column. Horizontal: exact `f32::to_bits()` max width.
    pub constraint_bits: u32,
}

impl LayoutKey {
    pub fn vertical(rows_per_col: usize) -> Self {
        Self {
            direction: WritingDirection::VerticalRl,
            // Vertical layout does not measure glyphs, so normalize irrelevant key fields.
            font_family: WriterFontFamily::Mincho,
            font_size_px: 0,
            font_weight: 0,
            constraint_bits: u32::try_from(rows_per_col.max(1)).unwrap_or(u32::MAX),
        }
    }

    pub fn horizontal(
        max_width: f32,
        font_family: WriterFontFamily,
        font_size_px: f32,
        font_weight: i8,
    ) -> Self {
        Self {
            direction: WritingDirection::Horizontal,
            font_family,
            font_size_px: font_size_px.max(0.0).round().min(u16::MAX as f32) as u16,
            font_weight,
            constraint_bits: max_width.to_bits(),
        }
    }

    fn rows_per_col(self) -> usize {
        debug_assert_eq!(self.direction, WritingDirection::VerticalRl);
        self.constraint_bits as usize
    }

    fn max_width(self) -> f32 {
        debug_assert_eq!(self.direction, WritingDirection::Horizontal);
        f32::from_bits(self.constraint_bits)
    }

    fn font_size(self) -> f32 {
        self.font_size_px as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportAnchor {
    pub para_id: u64,
    pub para_idx_hint: usize,
    pub local_unit: usize,
}

#[derive(Debug, Clone, Copy)]
struct ParaIndexEntry {
    para_id: u64,
    para_version: u64,
    byte_len: u32,
    nl_len: u8,
    visual_units: u32,
    is_exact: bool,
}

impl ParaIndexEntry {
    fn body_len(self) -> usize {
        self.byte_len as usize - self.nl_len as usize
    }
}

#[derive(Debug, Clone)]
struct ParaBlock {
    total_bytes: usize,
    total_units: usize,
    unmeasured_count: u32,
    entries: Vec<ParaIndexEntry>,
}

impl ParaBlock {
    fn new(entries: Vec<ParaIndexEntry>) -> Self {
        let total_bytes = entries.iter().map(|entry| entry.byte_len as usize).sum();
        let total_units = entries
            .iter()
            .map(|entry| entry.visual_units as usize)
            .sum();
        let unmeasured_count = entries.iter().filter(|entry| !entry.is_exact).count() as u32;
        Self {
            total_bytes,
            total_units,
            unmeasured_count,
            entries,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParagraphInfo {
    pub para_id: u64,
    pub para_version: u64,
    pub para_start_byte: usize,
    pub para_body_end_byte: usize,
    pub para_end_byte: usize,
    pub para_start_unit: usize,
    pub visual_units: usize,
    pub is_exact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitParaLocation {
    pub para_idx: usize,
    pub para_start_byte: usize,
    pub para_start_unit: usize,
    pub local_unit: usize,
}

/// One disjoint replacement segment of a multi-edit batch, in both
/// pre-batch (index) and final (buffer) coordinates.
#[derive(Debug, Clone, Copy)]
struct DisjointEditSpan {
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
    first_para: usize,
    last_para: usize,
}

#[derive(Debug)]
struct BlockedParagraphIndex {
    blocks: Vec<ParaBlock>,
    key: LayoutKey,
    total_bytes: usize,
    total_units: usize,
    total_paras: usize,
    unmeasured_total: usize,
    next_para_id: u64,
}

impl BlockedParagraphIndex {
    /// Builds the index by linearly scanning snapshot leaf chunks (never
    /// assembling the full text). Lone `\r` still terminates a layout
    /// paragraph here, exactly like the legacy full-text scan — this is
    /// intentionally independent of `ParagraphTree`'s `\n`-only splitting.
    fn new_from_chunks<'a>(
        chunks: impl Iterator<Item = &'a str>,
        total_bytes: usize,
        key: LayoutKey,
    ) -> Self {
        Self::from_parts(
            scan_paragraph_chunks(chunks, total_bytes, true),
            total_bytes,
            key,
        )
    }

    fn from_parts(parts: Vec<(usize, u8)>, total_bytes: usize, key: LayoutKey) -> Self {
        let mut next_para_id = 1;
        let entries = parts
            .into_iter()
            .map(|(byte_len, nl_len)| {
                let para_id = next_para_id;
                next_para_id += 1;
                estimated_entry(para_id, byte_len, nl_len, key)
            })
            .collect();
        let mut index = Self {
            blocks: pack_blocks(entries),
            key,
            total_bytes: 0,
            total_units: 0,
            total_paras: 0,
            unmeasured_total: 0,
            next_para_id,
        };
        index.recompute_totals();
        index.debug_assert_consistent(total_bytes);
        index
    }

    fn reestimate_all(&mut self, key: LayoutKey) {
        self.key = key;
        for block in &mut self.blocks {
            for entry in &mut block.entries {
                entry.visual_units = estimate_units(entry.byte_len as usize, entry.nl_len, key);
                entry.is_exact = false;
            }
            *block = ParaBlock::new(std::mem::take(&mut block.entries));
        }
        self.recompute_totals();
    }

    fn recompute_totals(&mut self) {
        self.total_bytes = self.blocks.iter().map(|block| block.total_bytes).sum();
        self.total_units = self.blocks.iter().map(|block| block.total_units).sum();
        self.total_paras = self.blocks.iter().map(|block| block.entries.len()).sum();
        self.unmeasured_total = self
            .blocks
            .iter()
            .map(|block| block.unmeasured_count as usize)
            .sum();
    }

    fn debug_assert_consistent(&self, expected_bytes: usize) {
        debug_assert_eq!(self.total_bytes, expected_bytes);
        debug_assert!(self.total_paras >= 1);
        debug_assert_eq!(
            self.total_bytes,
            self.blocks
                .iter()
                .map(|block| block.total_bytes)
                .sum::<usize>()
        );
        debug_assert_eq!(
            self.total_units,
            self.blocks
                .iter()
                .map(|block| block.total_units)
                .sum::<usize>()
        );
        debug_assert_eq!(
            self.unmeasured_total,
            self.blocks
                .iter()
                .map(|block| block.unmeasured_count as usize)
                .sum::<usize>()
        );
        for block in &self.blocks {
            debug_assert!(!block.entries.is_empty());
            debug_assert!(block.entries.len() <= BLOCK_MAX);
            debug_assert!(self.blocks.len() == 1 || block.entries.len() >= BLOCK_MIN);
            debug_assert_eq!(
                block.total_bytes,
                block
                    .entries
                    .iter()
                    .map(|entry| entry.byte_len as usize)
                    .sum::<usize>()
            );
            debug_assert_eq!(
                block.total_units,
                block
                    .entries
                    .iter()
                    .map(|entry| entry.visual_units as usize)
                    .sum::<usize>()
            );
            debug_assert!(block.entries.iter().all(|entry| entry.visual_units >= 1));
        }
    }

    fn entry_location(&self, para_idx: usize) -> Option<(usize, usize)> {
        let mut base = 0usize;
        for (block_idx, block) in self.blocks.iter().enumerate() {
            if para_idx < base + block.entries.len() {
                return Some((block_idx, para_idx - base));
            }
            base += block.entries.len();
        }
        None
    }

    fn entry(&self, para_idx: usize) -> Option<&ParaIndexEntry> {
        let (block_idx, entry_idx) = self.entry_location(para_idx)?;
        self.blocks[block_idx].entries.get(entry_idx)
    }

    fn block_para_base(&self, target_block: usize) -> usize {
        self.blocks
            .iter()
            .take(target_block)
            .map(|block| block.entries.len())
            .sum()
    }

    fn paragraph_info(&self, para_idx: usize) -> Option<ParagraphInfo> {
        let (target_block, target_entry) = self.entry_location(para_idx)?;
        let mut para_start_byte = 0usize;
        let mut para_start_unit = 0usize;
        for block in self.blocks.iter().take(target_block) {
            para_start_byte += block.total_bytes;
            para_start_unit += block.total_units;
        }
        for entry in self.blocks[target_block].entries.iter().take(target_entry) {
            para_start_byte += entry.byte_len as usize;
            para_start_unit += entry.visual_units as usize;
        }
        let entry = self.blocks[target_block].entries[target_entry];
        let para_body_end_byte = para_start_byte + entry.body_len();
        Some(ParagraphInfo {
            para_id: entry.para_id,
            para_version: entry.para_version,
            para_start_byte,
            para_body_end_byte,
            para_end_byte: para_start_byte + entry.byte_len as usize,
            para_start_unit,
            visual_units: entry.visual_units as usize,
            is_exact: entry.is_exact,
        })
    }

    fn byte_to_para(&self, byte_offset: usize) -> (usize, usize) {
        let byte_offset = byte_offset.min(self.total_bytes);
        if byte_offset == self.total_bytes {
            let last_idx = self.total_paras - 1;
            let info = self
                .paragraph_info(last_idx)
                .expect("a non-empty paragraph index has a final paragraph");
            return (last_idx, info.para_start_byte);
        }
        let mut para_idx = 0usize;
        let mut para_start = 0usize;
        for block in &self.blocks {
            if byte_offset >= para_start + block.total_bytes {
                para_idx += block.entries.len();
                para_start += block.total_bytes;
                continue;
            }
            for entry in &block.entries {
                let para_end = para_start + entry.byte_len as usize;
                if byte_offset < para_end {
                    return (para_idx, para_start);
                }
                para_idx += 1;
                para_start = para_end;
            }
        }
        unreachable!("a clamped byte offset belongs to a paragraph")
    }

    fn unit_to_para(&self, global_unit: usize) -> UnitParaLocation {
        let global_unit = global_unit.min(self.total_units.saturating_sub(1));
        let mut para_idx = 0usize;
        let mut para_start_byte = 0usize;
        let mut para_start_unit = 0usize;
        for block in &self.blocks {
            if global_unit >= para_start_unit + block.total_units {
                para_idx += block.entries.len();
                para_start_byte += block.total_bytes;
                para_start_unit += block.total_units;
                continue;
            }
            for entry in &block.entries {
                let units = entry.visual_units as usize;
                if global_unit < para_start_unit + units {
                    return UnitParaLocation {
                        para_idx,
                        para_start_byte,
                        para_start_unit,
                        local_unit: global_unit - para_start_unit,
                    };
                }
                para_idx += 1;
                para_start_byte += entry.byte_len as usize;
                para_start_unit += units;
            }
        }
        unreachable!("a clamped visual unit belongs to a paragraph")
    }

    fn locate_para_id(&self, para_id: u64, idx_hint: usize) -> Option<usize> {
        if self
            .entry(idx_hint)
            .is_some_and(|entry| entry.para_id == para_id)
        {
            return Some(idx_hint);
        }
        let mut para_idx = 0usize;
        for block in &self.blocks {
            for entry in &block.entries {
                if entry.para_id == para_id {
                    return Some(para_idx);
                }
                para_idx += 1;
            }
        }
        None
    }

    fn set_exact_units(&mut self, para_idx: usize, exact_units: u32) {
        let Some((block_idx, entry_idx)) = self.entry_location(para_idx) else {
            return;
        };
        let block = &mut self.blocks[block_idx];
        let entry = &mut block.entries[entry_idx];
        let old_units = entry.visual_units as usize;
        let new_units = exact_units.max(1) as usize;
        block.total_units = block.total_units - old_units + new_units;
        self.total_units = self.total_units - old_units + new_units;
        entry.visual_units = exact_units.max(1);
        if !entry.is_exact {
            entry.is_exact = true;
            block.unmeasured_count -= 1;
            self.unmeasured_total -= 1;
        }
    }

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
    fn apply_edit_span(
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

        let (mut first_para, _) = self.byte_to_para(old_start);
        let (mut last_para, _) = self.byte_to_para(old_end);
        // Only a lone CR immediately before the edit can combine with a newly
        // inserted LF. Other paragraph-start edits retain the single-paragraph
        // fast path and the current paragraph's ID.
        let first_info = self.paragraph_info(first_para).unwrap();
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

        let old_span_start = self.paragraph_info(first_para).unwrap().para_start_byte;
        let mut old_span_end = self.paragraph_info(last_para).unwrap().para_end_byte;
        if old_span_end == old_total && last_para + 1 < self.total_paras {
            // Rescanning through EOF synthesizes the required terminal empty
            // paragraph after a trailing line ending. Consume the old terminal
            // paragraph too, or that synthesized entry would be duplicated.
            last_para = self.total_paras - 1;
            old_span_end = self.paragraph_info(last_para).unwrap().para_end_byte;
        }
        // Final-coordinate paragraph span: the start shifts by every
        // edit before this segment, and the end is the segment's
        // final end plus the unchanged suffix of the paragraph span.
        let new_span_start =
            usize::try_from(new_start as i64 - (old_start - old_span_start) as i64).unwrap_or(0);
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
            && new_parts[0].1 == old_first_entry.nl_len;
        if single_fast_path {
            let (byte_len, nl_len) = new_parts[0];
            let (block_idx, entry_idx) = self.entry_location(first_para).unwrap();
            let entry = &mut self.blocks[block_idx].entries[entry_idx];
            entry.byte_len = u32::try_from(byte_len).expect("paragraph exceeds 32-bit length");
            entry.para_version += 1;
            entry.visual_units = estimate_units(entry.byte_len as usize, nl_len, key);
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
        for (new_idx, (byte_len, nl_len)) in new_parts.into_iter().enumerate() {
            let (para_id, para_version) = if new_idx == 0 {
                (old_first_entry.para_id, old_first_entry.para_version + 1)
            } else {
                let id = self.next_para_id;
                self.next_para_id += 1;
                (id, 1)
            };
            let mut entry = estimated_entry(para_id, byte_len, nl_len, key);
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
    fn disjoint_edit_spans(&self, edits: &[BufferEdit]) -> Vec<DisjointEditSpan> {
        fn map_back(mut pos: usize, prev_edits: &[BufferEdit]) -> usize {
            for edit in prev_edits.iter().rev() {
                if pos >= edit.new_end_byte {
                    pos = usize::try_from(
                        pos as i64 + edit.old_end_byte as i64 - edit.new_end_byte as i64,
                    )
                    .unwrap_or(0);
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
            let (first_para, _) = self.byte_to_para(old_start);
            let (last_para, _) = self.byte_to_para(old_end);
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

    fn normalize_small_block(&mut self, block_idx: usize) {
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

/// Chunked paragraph segmentation over the concatenated chunks without
/// assembling them: same `\n`/`\r\n`/lone-`\r` splitting as the single-span
/// scan below. `document_end` mirrors that scan: only at the true document
/// end does a trailing line ending synthesize a final empty paragraph.
fn scan_paragraph_chunks<'a>(
    chunks: impl Iterator<Item = &'a str>,
    total_bytes: usize,
    document_end: bool,
) -> Vec<(usize, u8)> {
    let mut parts: Vec<(usize, u8)> = Vec::new();
    let mut para_start = 0usize;
    let mut global = 0usize;
    let mut pending_cr: Option<usize> = None;
    let mut last_byte: Option<u8> = None;
    for chunk in chunks {
        let bytes = chunk.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            let gi = global + i;
            last_byte = Some(b);
            if let Some(cr_idx) = pending_cr.take() {
                if b == b'\n' {
                    parts.push((gi + 1 - para_start, 2));
                    para_start = gi + 1;
                    continue;
                }
                parts.push((cr_idx + 1 - para_start, 1));
                para_start = cr_idx + 1;
            }
            match b {
                b'\n' => {
                    let nl_len = if i > 0 && bytes[i - 1] == b'\r' { 2 } else { 1 };
                    parts.push((gi + 1 - para_start, nl_len));
                    para_start = gi + 1;
                }
                b'\r' => {
                    if i + 1 < bytes.len() {
                        if bytes[i + 1] != b'\n' {
                            parts.push((gi + 1 - para_start, 1));
                            para_start = gi + 1;
                        }
                    } else {
                        pending_cr = Some(gi);
                    }
                }
                _ => {}
            }
        }
        global += bytes.len();
    }
    if let Some(cr_idx) = pending_cr {
        parts.push((cr_idx + 1 - para_start, 1));
        para_start = cr_idx + 1;
    }
    if para_start < total_bytes
        || parts.is_empty()
        || (document_end && matches!(last_byte, Some(b'\n' | b'\r')))
    {
        parts.push((total_bytes - para_start, 0));
    }
    parts
}

fn scan_paragraph_span(text: &str, document_end: bool) -> Vec<(usize, u8)> {
    scan_paragraph_chunks(std::iter::once(text), text.len(), document_end)
}

fn estimate_units(byte_len: usize, nl_len: u8, key: LayoutKey) -> u32 {
    let body_len = byte_len - nl_len as usize;
    if body_len == 0 {
        return 1;
    }
    let estimated_chars = body_len.div_ceil(3).max(1);
    let units = match key.direction {
        WritingDirection::VerticalRl => estimated_chars.div_ceil(key.rows_per_col()),
        WritingDirection::Horizontal => {
            let chars_per_line = (key.max_width() / key.font_size().max(1.0))
                .floor()
                .max(1.0) as usize;
            estimated_chars.div_ceil(chars_per_line)
        }
    };
    u32::try_from(units.max(1)).unwrap_or(u32::MAX)
}

fn estimated_entry(para_id: u64, byte_len: usize, nl_len: u8, key: LayoutKey) -> ParaIndexEntry {
    ParaIndexEntry {
        para_id,
        para_version: 1,
        byte_len: u32::try_from(byte_len).expect("paragraph exceeds 32-bit length"),
        nl_len,
        visual_units: estimate_units(byte_len, nl_len, key),
        is_exact: false,
    }
}

fn pack_blocks(entries: Vec<ParaIndexEntry>) -> Vec<ParaBlock> {
    debug_assert!(!entries.is_empty());
    let mut iter = entries.into_iter();
    let mut blocks = Vec::new();
    loop {
        let chunk: Vec<_> = iter.by_ref().take(BLOCK_TARGET).collect();
        if chunk.is_empty() {
            break;
        }
        blocks.push(ParaBlock::new(chunk));
    }
    if blocks.len() >= 2 && blocks.last().unwrap().entries.len() < BLOCK_MIN {
        let tail = blocks.pop().unwrap();
        let previous = blocks.last_mut().unwrap();
        debug_assert!(previous.entries.len() + tail.entries.len() <= BLOCK_MAX);
        previous.entries.extend(tail.entries);
        *previous = ParaBlock::new(std::mem::take(&mut previous.entries));
    }
    blocks
}

#[derive(Debug)]
struct CachedParagraph {
    para_id: u64,
    para_version: u64,
    layout: ParagraphLayout,
    previous: Option<usize>,
    next: Option<usize>,
}

/// Safe-Rust O(1) hash map + doubly linked LRU. Nodes are stable vector slots;
/// removed slots are recycled, so no pointer or `unsafe` machinery is needed.
#[derive(Debug, Default)]
struct ParagraphLru {
    by_id: HashMap<u64, usize>,
    nodes: Vec<Option<CachedParagraph>>,
    free_slots: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    cached_items: usize,
}

impl ParagraphLru {
    fn clear(&mut self) {
        self.by_id.clear();
        self.nodes.clear();
        self.free_slots.clear();
        self.head = None;
        self.tail = None;
        self.cached_items = 0;
    }

    fn detach(&mut self, node_idx: usize) {
        let node = self.nodes[node_idx].as_ref().unwrap();
        let previous = node.previous;
        let next = node.next;
        if let Some(previous) = previous {
            self.nodes[previous].as_mut().unwrap().next = next;
        } else {
            self.head = next;
        }
        if let Some(next) = next {
            self.nodes[next].as_mut().unwrap().previous = previous;
        } else {
            self.tail = previous;
        }
        let node = self.nodes[node_idx].as_mut().unwrap();
        node.previous = None;
        node.next = None;
    }

    fn attach_front(&mut self, node_idx: usize) {
        let old_head = self.head;
        {
            let node = self.nodes[node_idx].as_mut().unwrap();
            node.previous = None;
            node.next = old_head;
        }
        if let Some(old_head) = old_head {
            self.nodes[old_head].as_mut().unwrap().previous = Some(node_idx);
        } else {
            self.tail = Some(node_idx);
        }
        self.head = Some(node_idx);
    }

    fn make_mru(&mut self, node_idx: usize) {
        if self.head != Some(node_idx) {
            self.detach(node_idx);
            self.attach_front(node_idx);
        }
    }

    fn get(&mut self, para_id: u64, para_version: u64) -> Option<&ParagraphLayout> {
        let node_idx = *self.by_id.get(&para_id)?;
        if self.nodes[node_idx].as_ref().unwrap().para_version != para_version {
            self.remove(para_id);
            return None;
        }
        self.make_mru(node_idx);
        Some(&self.nodes[node_idx].as_ref().unwrap().layout)
    }

    fn remove(&mut self, para_id: u64) -> Option<ParagraphLayout> {
        let node_idx = self.by_id.remove(&para_id)?;
        self.detach(node_idx);
        let node = self.nodes[node_idx].take().unwrap();
        self.free_slots.push(node_idx);
        self.cached_items -= layout_item_count(&node.layout);
        Some(node.layout)
    }

    fn insert(&mut self, para_id: u64, para_version: u64, layout: ParagraphLayout) {
        self.remove(para_id);
        let item_count = layout_item_count(&layout);
        while !self.by_id.is_empty()
            && (self.by_id.len() >= MAX_CACHED_PARAS
                || self.cached_items.saturating_add(item_count) > MAX_CACHED_ITEMS)
        {
            let tail_idx = self.tail.unwrap();
            let tail_id = self.nodes[tail_idx].as_ref().unwrap().para_id;
            self.remove(tail_id);
        }
        // A single oversized paragraph is still admitted after all older entries
        // have been evicted; the loop above can never spin on that paragraph.
        let node = CachedParagraph {
            para_id,
            para_version,
            layout,
            previous: None,
            next: None,
        };
        let node_idx = if let Some(slot) = self.free_slots.pop() {
            self.nodes[slot] = Some(node);
            slot
        } else {
            self.nodes.push(Some(node));
            self.nodes.len() - 1
        };
        self.cached_items += item_count;
        self.by_id.insert(para_id, node_idx);
        self.attach_front(node_idx);
    }
}

fn layout_item_count(layout: &ParagraphLayout) -> usize {
    match &layout.data {
        ParagraphPlaced::Vertical { placed, .. } => placed.len(),
        ParagraphPlaced::Horizontal { placed, .. } => placed.len(),
    }
}

#[derive(Debug)]
pub struct PaneLayoutCache {
    index: Option<BlockedParagraphIndex>,
    layout_key: Option<LayoutKey>,
    doc_generation: u64,
    synced_edit_version: u64,
    lru: ParagraphLru,
    refine_cursor: usize,
    #[cfg(test)]
    layout_computations: usize,
}

impl Default for PaneLayoutCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PaneLayoutCache {
    pub fn new() -> Self {
        Self {
            index: None,
            layout_key: None,
            doc_generation: 0,
            synced_edit_version: 0,
            lru: ParagraphLru::default(),
            refine_cursor: 0,
            #[cfg(test)]
            layout_computations: 0,
        }
    }

    pub fn layout_key(&self) -> Option<LayoutKey> {
        self.layout_key
    }

    pub fn set_layout_key(&mut self, key: LayoutKey) {
        if self.layout_key == Some(key) {
            return;
        }
        self.layout_key = Some(key);
        self.lru.clear();
        self.refine_cursor = 0;
        if let Some(index) = &mut self.index {
            // Paragraph IDs, versions, line endings, and byte lengths survive a
            // key change; only layout-dependent unit counts are re-estimated.
            index.reestimate_all(key);
        }
    }

    pub fn sync_with_buffer(&mut self, buf: &WriterDocumentBuffer) {
        let key = self.layout_key.unwrap_or_else(|| {
            let key = LayoutKey::vertical(18);
            self.layout_key = Some(key);
            key
        });
        let needs_rebuild = self.index.is_none() || self.doc_generation != buf.doc_generation();
        if needs_rebuild {
            let snapshot = buf.snapshot();
            self.index = Some(BlockedParagraphIndex::new_from_chunks(
                snapshot.chunks(),
                snapshot.byte_len(),
                key,
            ));
            self.doc_generation = buf.doc_generation();
            self.synced_edit_version = buf.edit_version();
            self.lru.clear();
            self.refine_cursor = 0;
            return;
        }
        if self.synced_edit_version == buf.edit_version() {
            return;
        }
        let index = self.index.as_mut().unwrap();
        match buf.edits_since(self.synced_edit_version) {
            Ok(edits) if edits.is_empty() => {
                self.synced_edit_version = buf.edit_version();
            }
            Ok(edits) => {
                // Apply disjoint segments in reverse document order:
                // later segments never shift the pre-batch coordinates
                // of earlier ones, and paragraphs between segments
                // keep their entries (IDs and exactness) untouched.
                let spans = index.disjoint_edit_spans(&edits);
                let mut invalidated_all = Vec::new();
                for span in spans.iter().rev() {
                    let invalidated = index.apply_edit_span(
                        buf,
                        span.old_start,
                        span.old_end,
                        span.new_start,
                        span.new_end,
                    );
                    invalidated_all.extend(invalidated);
                }
                index.debug_assert_consistent(buf.byte_len());
                for para_id in invalidated_all {
                    self.lru.remove(para_id);
                }
                self.synced_edit_version = buf.edit_version();
                self.refine_cursor = self.refine_cursor.min(index.total_paras - 1);
            }
            Err(()) => {
                let snapshot = buf.snapshot();
                self.index = Some(BlockedParagraphIndex::new_from_chunks(
                    snapshot.chunks(),
                    snapshot.byte_len(),
                    key,
                ));
                self.doc_generation = buf.doc_generation();
                self.synced_edit_version = buf.edit_version();
                self.lru.clear();
                self.refine_cursor = 0;
            }
        }
    }

    /// Synchronizes and exactly measures short documents in the current frame.
    pub fn sync_and_prepare<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        key: LayoutKey,
        measurer: &mut M,
    ) {
        self.set_layout_key(key);
        self.sync_with_buffer(buf);
        if self.total_paras() <= SHORT_DOCUMENT_PARAS {
            let max_paras = self.total_paras();
            self.refine_batch_buf(buf, measurer, max_paras, Duration::from_secs(60));
        }
    }

    pub fn total_units(&self) -> usize {
        self.index.as_ref().map_or(1, |index| index.total_units)
    }

    pub fn total_paras(&self) -> usize {
        self.index.as_ref().map_or(0, |index| index.total_paras)
    }

    pub fn has_unmeasured(&self) -> bool {
        self.index
            .as_ref()
            .is_some_and(|index| index.unmeasured_total > 0)
    }

    pub fn paragraph_info(&self, para_idx: usize) -> Option<ParagraphInfo> {
        self.index.as_ref()?.paragraph_info(para_idx)
    }

    pub fn para_info(&self, para_idx: usize) -> Option<(u64, usize, usize, usize, u32)> {
        let info = self.paragraph_info(para_idx)?;
        Some((
            info.para_id,
            info.para_start_byte,
            info.para_body_end_byte,
            info.para_start_unit,
            info.visual_units as u32,
        ))
    }

    pub fn byte_to_para(&self, byte_offset: usize) -> (usize, usize) {
        self.index
            .as_ref()
            .expect("layout cache must be synchronized before byte lookup")
            .byte_to_para(byte_offset)
    }

    pub fn unit_to_para(&self, global_unit: usize) -> UnitParaLocation {
        self.index
            .as_ref()
            .expect("layout cache must be synchronized before unit lookup")
            .unit_to_para(global_unit)
    }

    pub fn locate_para_id(&self, para_id: u64, idx_hint: usize) -> Option<usize> {
        self.index.as_ref()?.locate_para_id(para_id, idx_hint)
    }

    pub fn resolve_anchor(&self, anchor: ViewportAnchor) -> Option<(usize, ViewportAnchor)> {
        let para_idx = self.locate_para_id(anchor.para_id, anchor.para_idx_hint)?;
        let info = self.paragraph_info(para_idx)?;
        let local_unit = anchor.local_unit.min(info.visual_units.saturating_sub(1));
        let resolved = ViewportAnchor {
            para_id: anchor.para_id,
            para_idx_hint: para_idx,
            local_unit,
        };
        Some((info.para_start_unit + local_unit, resolved))
    }

    pub fn ensure_paragraph_layout_buf<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        para_idx: usize,
        measurer: &mut M,
    ) -> &ParagraphLayout {
        let info = self
            .paragraph_info(para_idx)
            .expect("visible paragraph index must exist");
        let body = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
        self.ensure_from_body(&body, para_idx, Some(measurer))
    }

    /// Vertical-only variant that never touches a text measurer: vertical
    /// placement measures no glyphs, so callers (cursor movement) pass
    /// `None` instead of constructing a throwaway measurer.
    fn ensure_vertical_paragraph_layout_buf(
        &mut self,
        buf: &WriterDocumentBuffer,
        para_idx: usize,
    ) -> &ParagraphLayout {
        let info = self
            .paragraph_info(para_idx)
            .expect("visible paragraph index must exist");
        let body = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
        self.ensure_from_body(&body, para_idx, None::<&mut VerticalNoopMeasurer>)
    }

    fn ensure_from_body<M: TextMeasurer + ?Sized>(
        &mut self,
        body: &str,
        para_idx: usize,
        measurer: Option<&mut M>,
    ) -> &ParagraphLayout {
        let info = self
            .paragraph_info(para_idx)
            .expect("visible paragraph index must exist");
        let cache_hit = self.lru.by_id.get(&info.para_id).is_some_and(|&node_idx| {
            self.lru.nodes[node_idx].as_ref().unwrap().para_version == info.para_version
        });
        if cache_hit {
            return self.lru.get(info.para_id, info.para_version).unwrap();
        }
        let key = self.layout_key.expect("layout key must be initialized");
        #[cfg(test)]
        {
            self.layout_computations += 1;
        }
        let layout = match key.direction {
            WritingDirection::VerticalRl => place_vertical_paragraph(body, key.rows_per_col()),
            WritingDirection::Horizontal => {
                let measurer = measurer.expect("horizontal layout requires a text measurer");
                place_horizontal_paragraph(body, key.max_width(), key.font_size(), |cluster| {
                    measurer.measure_text(
                        cluster,
                        key.font_family,
                        key.font_size(),
                        key.font_weight,
                    )
                })
            }
        };
        self.index
            .as_mut()
            .unwrap()
            .set_exact_units(para_idx, layout.visual_units);
        self.lru.insert(info.para_id, info.para_version, layout);
        self.lru
            .get(info.para_id, info.para_version)
            .expect("newly inserted paragraph layout must be present")
    }

    pub fn refine_batch_buf<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        measurer: &mut M,
        max_paras: usize,
        time_budget: Duration,
    ) -> bool {
        self.refine_batch_inner(
            |s, e| buf.slice_cow(s..e),
            buf.byte_len(),
            measurer,
            max_paras,
            time_budget,
        )
    }

    fn refine_batch_inner<'a, M: TextMeasurer + ?Sized>(
        &mut self,
        get_body: impl Fn(usize, usize) -> std::borrow::Cow<'a, str>,
        total_bytes: usize,
        measurer: &mut M,
        max_paras: usize,
        time_budget: Duration,
    ) -> bool {
        if self.layout_key.is_none() || !self.has_unmeasured() || max_paras == 0 {
            return false;
        }
        let started = Instant::now();
        let total_paras = self.total_paras();
        let key = self.layout_key.unwrap();
        let index = self.index.as_mut().unwrap();
        debug_assert_eq!(total_bytes, index.total_bytes);
        let (mut block_idx, _) = index
            .entry_location(self.refine_cursor % total_paras)
            .expect("a non-empty paragraph index has a refinement cursor");
        let block_count = index.blocks.len();
        let mut block_para_base = index.block_para_base(block_idx);
        let mut block_start_byte = index
            .blocks
            .iter()
            .take(block_idx)
            .map(|block| block.total_bytes)
            .sum::<usize>();
        let mut previous_block_paras = 0usize;
        let mut previous_block_bytes = 0usize;
        let mut refined = 0usize;

        'blocks: for block_offset in 0..block_count {
            if block_offset > 0 {
                if block_idx == 0 {
                    block_para_base = 0;
                    block_start_byte = 0;
                } else {
                    block_para_base += previous_block_paras;
                    block_start_byte += previous_block_bytes;
                }
            }
            let block = &mut index.blocks[block_idx];
            previous_block_paras = block.entries.len();
            previous_block_bytes = block.total_bytes;
            if block.unmeasured_count == 0 {
                block_idx = (block_idx + 1) % block_count;
                continue;
            }

            let mut para_start_byte = block_start_byte;
            for (entry_idx, entry) in block.entries.iter_mut().enumerate() {
                let entry_start_byte = para_start_byte;
                para_start_byte += entry.byte_len as usize;
                if entry.is_exact {
                    continue;
                }
                if refined > 0 && started.elapsed() >= time_budget {
                    break 'blocks;
                }
                let body_cow = get_body(entry_start_byte, entry_start_byte + entry.body_len());
                let body: &str = &body_cow;
                let exact_units = match key.direction {
                    WritingDirection::VerticalRl => {
                        measure_vertical_paragraph_units(body, key.rows_per_col())
                    }
                    WritingDirection::Horizontal => measure_horizontal_paragraph_units(
                        body,
                        key.max_width(),
                        key.font_size(),
                        |cluster| {
                            measurer.measure_text(
                                cluster,
                                key.font_family,
                                key.font_size(),
                                key.font_weight,
                            )
                        },
                    ),
                };
                let old_units = entry.visual_units as usize;
                let new_units = exact_units.max(1) as usize;
                block.total_units = block.total_units - old_units + new_units;
                index.total_units = index.total_units - old_units + new_units;
                entry.visual_units = exact_units.max(1);
                entry.is_exact = true;
                block.unmeasured_count -= 1;
                index.unmeasured_total -= 1;
                self.refine_cursor = (block_para_base + entry_idx + 1) % total_paras;
                refined += 1;
                if refined >= max_paras {
                    break 'blocks;
                }
            }
            block_idx = (block_idx + 1) % block_count;
        }
        refined > 0
    }

    pub(crate) fn cursor_start_unit_buf<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        cursor_byte: usize,
        units_per_page: usize,
        measurer: &mut M,
    ) -> usize {
        let key = self.layout_key.expect("layout key must be initialized");
        let cursor = buf.snap_to_cluster_boundary_at(cursor_byte.min(buf.byte_len()));
        let (para_idx, para_start) = self.byte_to_para(cursor);
        let local_unit = {
            let layout = self.ensure_paragraph_layout_buf(buf, para_idx, measurer);
            match &layout.data {
                ParagraphPlaced::Vertical { stops, .. } => {
                    debug_assert_eq!(key.direction, WritingDirection::VerticalRl);
                    find_stop(stops, cursor - para_start, |stop| stop.rel_byte).local_col as usize
                }
                ParagraphPlaced::Horizontal { stops, .. } => {
                    debug_assert_eq!(key.direction, WritingDirection::Horizontal);
                    find_stop(stops, cursor - para_start, |stop| stop.rel_byte).local_line as usize
                }
            }
        };
        let cursor_unit = self.paragraph_info(para_idx).unwrap().para_start_unit + local_unit;
        cursor_unit.saturating_sub(units_per_page.max(1).saturating_sub(1))
    }

    fn sync_and_locate_cursor(
        &mut self,
        buf: &WriterDocumentBuffer,
        key: LayoutKey,
        clamped_cursor: usize,
    ) -> (usize, usize, usize) {
        self.set_layout_key(key);
        self.sync_with_buffer(buf);
        let cursor = buf.snap_to_cluster_boundary_at(clamped_cursor);
        let (para_idx, para_start) = self.byte_to_para(cursor);
        (cursor, para_idx, para_start)
    }

    pub fn move_cursor_vertical_rl(
        &mut self,
        buf: &WriterDocumentBuffer,
        rows_per_col: usize,
        dir: CursorMoveDirection,
    ) -> usize {
        let clamped = buf.cursor().min(buf.byte_len());
        match dir {
            CursorMoveDirection::Up => step_cursor_cluster(buf, clamped, false),
            CursorMoveDirection::Down => step_cursor_cluster(buf, clamped, true),
            CursorMoveDirection::Right | CursorMoveDirection::Left => {
                let (cursor, para_idx, para_start) =
                    self.sync_and_locate_cursor(buf, LayoutKey::vertical(rows_per_col), clamped);
                let rel_cursor = cursor - para_start;
                let (current_unit, current_pos, current_units) = {
                    let layout = self.ensure_vertical_paragraph_layout_buf(buf, para_idx);
                    let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                        unreachable!("vertical key produces vertical layout")
                    };
                    let stop = find_stop(stops, rel_cursor, |stop| stop.rel_byte);
                    (
                        stop.local_col as usize,
                        stop.row as usize,
                        layout.visual_units as usize,
                    )
                };
                // Vertical RL: Left advances to the next column, Right goes back.
                let forward = dir == CursorMoveDirection::Left;
                let Some((target_para, target_unit)) =
                    adjacent_paragraph_unit(self, para_idx, current_unit, current_units, forward)
                else {
                    return cursor;
                };
                let target_start = self.paragraph_info(target_para).unwrap().para_start_byte;
                let layout = self.ensure_vertical_paragraph_layout_buf(buf, target_para);
                let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                    unreachable!("vertical key produces vertical layout")
                };
                let target_unit = target_unit.resolve(layout.visual_units as usize);
                nearest_stop_byte(
                    stops.iter().map(|stop| {
                        (
                            stop.local_col as usize,
                            stop.row as usize,
                            stop.rel_byte as usize,
                        )
                    }),
                    target_start,
                    target_unit,
                    current_pos,
                    cursor,
                    usize::MAX,
                    |a, b| a.abs_diff(b),
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn move_cursor_horizontal<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        max_width: f32,
        font_family: WriterFontFamily,
        font_size_px: f32,
        font_weight: i8,
        measurer: &mut M,
        dir: CursorMoveDirection,
    ) -> usize {
        let clamped = buf.cursor().min(buf.byte_len());
        match dir {
            CursorMoveDirection::Left => step_cursor_cluster(buf, clamped, false),
            CursorMoveDirection::Right => step_cursor_cluster(buf, clamped, true),
            CursorMoveDirection::Up | CursorMoveDirection::Down => {
                let (cursor, para_idx, para_start) = self.sync_and_locate_cursor(
                    buf,
                    LayoutKey::horizontal(max_width, font_family, font_size_px, font_weight),
                    clamped,
                );
                let rel_cursor = cursor - para_start;
                let (current_unit, current_pos, current_units) = {
                    let layout = self.ensure_paragraph_layout_buf(buf, para_idx, measurer);
                    let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                        unreachable!("horizontal key produces horizontal layout")
                    };
                    let stop = find_stop(stops, rel_cursor, |stop| stop.rel_byte);
                    (
                        stop.local_line as usize,
                        stop.x,
                        layout.visual_units as usize,
                    )
                };
                let forward = dir == CursorMoveDirection::Down;
                let Some((target_para, target_unit)) =
                    adjacent_paragraph_unit(self, para_idx, current_unit, current_units, forward)
                else {
                    return cursor;
                };
                let target_start = self.paragraph_info(target_para).unwrap().para_start_byte;
                let layout = self.ensure_paragraph_layout_buf(buf, target_para, measurer);
                let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                    unreachable!("horizontal key produces horizontal layout")
                };
                let target_unit = target_unit.resolve(layout.visual_units as usize);
                nearest_stop_byte(
                    stops
                        .iter()
                        .map(|stop| (stop.local_line as usize, stop.x, stop.rel_byte as usize)),
                    target_start,
                    target_unit,
                    current_pos,
                    cursor,
                    f32::MAX,
                    |a, b| (a - b).abs(),
                )
            }
        }
    }

    #[cfg(test)]
    pub fn layout_computations(&self) -> usize {
        self.layout_computations
    }

    #[cfg(test)]
    fn cached_paragraph_count(&self) -> usize {
        self.lru.by_id.len()
    }
}

fn find_stop<T>(stops: &[T], rel_byte: usize, stop_rel_byte: impl Fn(&T) -> u32) -> &T {
    match stops.binary_search_by_key(&(rel_byte as u32), stop_rel_byte) {
        Ok(idx) => &stops[idx],
        Err(insertion) => &stops[insertion.saturating_sub(1)],
    }
}

fn step_cursor_cluster(buf: &WriterDocumentBuffer, clamped_cursor: usize, forward: bool) -> usize {
    let cursor = buf.snap_to_cluster_boundary_at(clamped_cursor);
    if forward {
        if cursor < buf.byte_len() {
            buf.next_cluster_end_at(cursor)
        } else {
            buf.byte_len()
        }
    } else if cursor > 0 {
        buf.prev_cluster_start_at(cursor)
    } else {
        0
    }
}

fn nearest_stop_byte<Pos, Dist>(
    stops: impl IntoIterator<Item = (usize, Pos, usize)>,
    target_start: usize,
    target_unit: usize,
    current_pos: Pos,
    fallback: usize,
    mut best_dist: Dist,
    mut distance: impl FnMut(Pos, Pos) -> Dist,
) -> usize
where
    Pos: Copy,
    Dist: PartialOrd,
{
    let mut best_stop = fallback;
    for (unit, pos, rel_byte) in stops {
        if unit == target_unit {
            let dist = distance(pos, current_pos);
            if dist < best_dist {
                best_dist = dist;
                best_stop = target_start + rel_byte;
            }
        }
    }
    best_stop
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetUnit {
    Exact(usize),
    Last,
}

impl TargetUnit {
    fn resolve(self, exact_units: usize) -> usize {
        match self {
            Self::Exact(unit) => unit.min(exact_units.saturating_sub(1)),
            Self::Last => exact_units.saturating_sub(1),
        }
    }
}

fn adjacent_paragraph_unit(
    cache: &PaneLayoutCache,
    para_idx: usize,
    current_unit: usize,
    current_units: usize,
    forward: bool,
) -> Option<(usize, TargetUnit)> {
    if forward {
        if current_unit + 1 < current_units {
            Some((para_idx, TargetUnit::Exact(current_unit + 1)))
        } else if para_idx + 1 < cache.total_paras() {
            Some((para_idx + 1, TargetUnit::Exact(0)))
        } else {
            None
        }
    } else if current_unit > 0 {
        Some((para_idx, TargetUnit::Exact(current_unit - 1)))
    } else if para_idx > 0 {
        // The previous paragraph may still be an underestimate. Resolve its
        // final unit only after the caller has materialized the exact layout.
        Some((para_idx - 1, TargetUnit::Last))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::buffer::DocumentEditKind;
    use crate::writer::cjk_rules::grapheme_boundaries;
    use crate::writer::layout::{
        move_cursor_horizontal as reference_move_horizontal,
        move_cursor_vertical_rl as reference_move_vertical, place_horizontal, place_vertical,
        HorizontalPlacement, PlacedHorizontalChar, PlacedVerticalChar, VerticalPlacement,
    };

    /// Placeholder measurer for cache tests (one font-size advance per
    /// grapheme cluster). Cache and full-text references share it, so
    /// layout equivalence is exercised independently of real advances.
    #[derive(Debug, Clone, Copy)]
    struct TestTextMeasurer;

    fn test_measure_text(text: &str, _family: WriterFontFamily, size_px: f32, _weight: i8) -> f32 {
        crate::writer::cjk_rules::grapheme_count(text) as f32 * size_px
    }

    impl TestTextMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            family: WriterFontFamily,
            size_px: f32,
            weight: i8,
        ) -> f32 {
            test_measure_text(text, family, size_px, weight)
        }
    }

    impl TextMeasurer for TestTextMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            family: WriterFontFamily,
            size_px: f32,
            weight: i8,
        ) -> f32 {
            test_measure_text(text, family, size_px, weight)
        }
    }

    fn prepare_vertical(
        cache: &mut PaneLayoutCache,
        buf: &WriterDocumentBuffer,
        rows: usize,
    ) -> String {
        let mut fonts = TestTextMeasurer;
        cache.sync_and_prepare(buf, LayoutKey::vertical(rows), &mut fonts);
        while cache.has_unmeasured() {
            cache.refine_batch_buf(buf, &mut fonts, 256, Duration::from_secs(60));
        }
        buf.to_string_full()
    }

    fn assert_vertical_matches(
        cache: &mut PaneLayoutCache,
        buf: &WriterDocumentBuffer,
        rows: usize,
    ) {
        let text = prepare_vertical(cache, buf, rows);
        let expected = place_vertical(&text, rows);
        let mut placed = Vec::new();
        let mut stop_cols = vec![0usize; text.len() + 1];
        let mut stop_rows = vec![0usize; text.len() + 1];
        let mut fonts = TestTextMeasurer;
        for para_idx in 0..cache.total_paras() {
            let info = cache.paragraph_info(para_idx).unwrap();
            let layout = cache.ensure_paragraph_layout_buf(buf, para_idx, &mut fonts);
            let ParagraphPlaced::Vertical {
                placed: para_placed,
                stops,
                ..
            } = &layout.data
            else {
                unreachable!()
            };
            for item in para_placed {
                placed.push(PlacedVerticalChar {
                    col: info.para_start_unit + item.local_col as usize,
                    row: item.row as usize,
                    start_byte: info.para_start_byte + item.rel_start_byte as usize,
                    end_byte: info.para_start_byte + item.rel_end_byte as usize,
                });
            }
            for stop in stops {
                let global = info.para_start_byte + stop.rel_byte as usize;
                stop_cols[global] = info.para_start_unit + stop.local_col as usize;
                stop_rows[global] = stop.row as usize;
            }
        }
        let actual = VerticalPlacement {
            placed,
            stop_cols,
            stop_rows,
            total_cols: cache.total_units(),
        };
        assert_eq!(actual.total_cols, expected.total_cols, "text={text:?}");
        assert_eq!(actual.placed, expected.placed, "text={text:?}");
        for stop in grapheme_boundaries(&text) {
            assert_eq!(
                actual.stop_cols[stop], expected.stop_cols[stop],
                "col at {stop}, text={text:?}"
            );
            assert_eq!(
                actual.stop_rows[stop], expected.stop_rows[stop],
                "row at {stop}, text={text:?}"
            );
        }
    }

    fn assert_horizontal_matches(
        cache: &mut PaneLayoutCache,
        buf: &WriterDocumentBuffer,
        max_width: f32,
    ) {
        let mut fonts = TestTextMeasurer;
        cache.sync_and_prepare(
            buf,
            LayoutKey::horizontal(max_width, WriterFontFamily::Mincho, 22.0, 0),
            &mut fonts,
        );
        while cache.has_unmeasured() {
            cache.refine_batch_buf(buf, &mut fonts, 256, Duration::from_secs(60));
        }
        let text = buf.to_string_full();
        let mut reference_fonts = TestTextMeasurer;
        let expected = place_horizontal(&text, max_width, 22.0, |cluster| {
            reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
        });
        let mut placed = Vec::new();
        let mut stop_lines = vec![0usize; text.len() + 1];
        let mut stop_x = vec![0.0f32; text.len() + 1];
        for para_idx in 0..cache.total_paras() {
            let info = cache.paragraph_info(para_idx).unwrap();
            let layout = cache.ensure_paragraph_layout_buf(buf, para_idx, &mut fonts);
            let ParagraphPlaced::Horizontal {
                placed: para_placed,
                stops,
                ..
            } = &layout.data
            else {
                unreachable!()
            };
            for item in para_placed {
                placed.push(PlacedHorizontalChar {
                    line: info.para_start_unit + item.local_line as usize,
                    x: item.x,
                    w: item.w,
                    start_byte: info.para_start_byte + item.rel_start_byte as usize,
                    end_byte: info.para_start_byte + item.rel_end_byte as usize,
                });
            }
            for stop in stops {
                let global = info.para_start_byte + stop.rel_byte as usize;
                stop_lines[global] = info.para_start_unit + stop.local_line as usize;
                stop_x[global] = stop.x;
            }
        }
        let actual = HorizontalPlacement {
            placed,
            stop_lines,
            stop_x,
            total_lines: cache.total_units(),
        };
        assert_eq!(actual.total_lines, expected.total_lines, "text={text:?}");
        assert_eq!(actual.placed, expected.placed, "text={text:?}");
        for stop in grapheme_boundaries(&text) {
            assert_eq!(
                actual.stop_lines[stop], expected.stop_lines[stop],
                "line at {stop}, text={text:?}"
            );
            assert_eq!(
                actual.stop_x[stop], expected.stop_x[stop],
                "x at {stop}, text={text:?}"
            );
        }
    }

    #[test]
    fn aggregate_layout_matches_full_reference_on_edge_cases_and_long_text() {
        let complex = concat!(
            "あいう。\nえ",
            "か\u{3099}葛\u{E0100}👨\u{200D}👩\u{200D}👧\u{200D}👦🇯🇵 ",
            "supercalifragilisticexpialidocious well-known path/to/file \t \r\n",
            "末尾空白  \r孤立\r\n\n"
        );
        let long = complex.repeat(30);
        assert!(grapheme_boundaries(&long).len() > 2_000);
        for text in ["", "\n\n", "\r\n\r\n", "\r", "a\n", complex, &long] {
            let buf = WriterDocumentBuffer::new(text);
            let mut cache = PaneLayoutCache::new();
            for rows in [1, 3, 5, 20] {
                assert_vertical_matches(&mut cache, &buf, rows);
            }
            for width in [60.0, 140.0, 320.0] {
                assert_horizontal_matches(&mut cache, &buf, width);
            }
        }
    }

    #[test]
    fn incremental_edits_undo_and_redo_match_full_references() {
        let mut buf = WriterDocumentBuffer::new(
            "あいう。\nえおか\r\nsupercalifragilistic expialidocious\r末尾",
        );
        let mut cache = PaneLayoutCache::new();
        assert_vertical_matches(&mut cache, &buf, 3);
        assert_horizontal_matches(&mut cache, &buf, 90.0);

        let edits = [
            (3, 3, "挿入"),
            (4, 10, "置換\n改行"),
            (0, 2, ""),
            (5, 5, "\r\n"),
            (1, 4, "X"),
        ];
        for (start, end, replacement) in edits {
            let old_len = buf.byte_len();
            buf.replace_range(
                start.min(old_len),
                end.min(old_len),
                replacement,
                None,
                None,
                DocumentEditKind::Atomic,
            );
            assert_vertical_matches(&mut cache, &buf, 3);
            assert_horizontal_matches(&mut cache, &buf, 90.0);
        }
        assert!(buf.undo());
        assert_vertical_matches(&mut cache, &buf, 3);
        assert_horizontal_matches(&mut cache, &buf, 90.0);
        assert!(buf.redo());
        assert_vertical_matches(&mut cache, &buf, 3);
        assert_horizontal_matches(&mut cache, &buf, 90.0);
    }

    #[test]
    fn cached_cursor_navigation_matches_reference_at_every_cluster_stop() {
        let text = "あいう。\nえおかっ、！？\r\n\rsupercalifragilisticexpialidocious well-known\nか\u{3099}🇯🇵👨\u{200D}👩\u{200D}👧\u{200D}👦";
        let mut cache = PaneLayoutCache::new();
        let mut fonts = TestTextMeasurer;
        for cursor in grapheme_boundaries(text) {
            for key in [
                CursorMoveDirection::Up,
                CursorMoveDirection::Down,
                CursorMoveDirection::Left,
                CursorMoveDirection::Right,
            ] {
                let mut buf = WriterDocumentBuffer::new(text);
                buf.move_cursor(cursor, false);
                let actual = cache.move_cursor_vertical_rl(&buf, 3, key);
                let expected = reference_move_vertical(text, cursor, 3, key);
                assert_eq!(actual, expected, "vertical cursor={cursor} key={key:?}");
            }
        }
        for cursor in grapheme_boundaries(text) {
            for key in [
                CursorMoveDirection::Up,
                CursorMoveDirection::Down,
                CursorMoveDirection::Left,
                CursorMoveDirection::Right,
            ] {
                let mut buf = WriterDocumentBuffer::new(text);
                buf.move_cursor(cursor, false);
                let actual = cache.move_cursor_horizontal(
                    &buf,
                    90.0,
                    WriterFontFamily::Mincho,
                    22.0,
                    0,
                    &mut fonts,
                    key,
                );
                let mut reference_fonts = TestTextMeasurer;
                let expected =
                    reference_move_horizontal(text, cursor, 90.0, 22.0, key, |cluster| {
                        reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
                    });
                assert_eq!(actual, expected, "horizontal cursor={cursor} key={key:?}");
            }
        }
    }

    #[test]
    fn unmeasured_backward_cross_paragraph_navigation_matches_reference() {
        let vertical_text = "abcdef\nx";
        let mut vertical_buf = WriterDocumentBuffer::new(vertical_text);
        vertical_buf.move_cursor("abcdef\n".len(), false);
        let mut vertical_cache = PaneLayoutCache::new();
        vertical_cache.set_layout_key(LayoutKey::vertical(3));
        vertical_cache.sync_with_buffer(&vertical_buf);
        assert!(vertical_cache.has_unmeasured());
        let actual =
            vertical_cache.move_cursor_vertical_rl(&vertical_buf, 3, CursorMoveDirection::Right);
        let expected = reference_move_vertical(
            vertical_text,
            vertical_buf.cursor(),
            3,
            CursorMoveDirection::Right,
        );
        assert_eq!(actual, expected);
        assert_ne!(actual, 0, "the final column must not be skipped");

        let horizontal_text = "abcdefghijkl\nx";
        let mut horizontal_buf = WriterDocumentBuffer::new(horizontal_text);
        horizontal_buf.move_cursor("abcdefghijkl\n".len(), false);
        let mut horizontal_cache = PaneLayoutCache::new();
        horizontal_cache.set_layout_key(LayoutKey::horizontal(
            60.0,
            WriterFontFamily::Mincho,
            22.0,
            0,
        ));
        horizontal_cache.sync_with_buffer(&horizontal_buf);
        assert!(horizontal_cache.has_unmeasured());
        let mut fonts = TestTextMeasurer;
        let actual = horizontal_cache.move_cursor_horizontal(
            &horizontal_buf,
            60.0,
            WriterFontFamily::Mincho,
            22.0,
            0,
            &mut fonts,
            CursorMoveDirection::Up,
        );
        let mut reference_fonts = TestTextMeasurer;
        let expected = reference_move_horizontal(
            horizontal_text,
            horizontal_buf.cursor(),
            60.0,
            22.0,
            CursorMoveDirection::Up,
            |cluster| reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0),
        );
        assert_eq!(actual, expected);
        assert_ne!(actual, 0, "the final line must not be skipped");
    }

    #[test]
    fn scripted_cross_block_edits_and_history_fallback_stay_bit_equivalent() {
        let text = (0..300)
            .map(|idx| format!("{idx:03}-あいうえお-ABC/def/gh\n"))
            .collect::<String>();
        let mut buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        let mut seed = 0x4D4F_4D4F_4A49u64;
        let replacements = ["挿", "\n", "XYZ", "\r\n", "", "。", "\r"];
        for step in 0..72 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = buf.byte_len();
            let start = (seed as usize) % (len + 1);
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let span = (seed as usize) % 400;
            let end = (start + span).min(len);
            let replacement = replacements[step % replacements.len()];
            buf.replace_range(
                start.min(end),
                start.max(end),
                replacement,
                None,
                None,
                DocumentEditKind::Atomic,
            );
            if step % 9 == 4 {
                assert!(buf.undo());
                assert!(buf.redo());
            }
            cache.sync_with_buffer(&buf);
            let full_text = buf.to_string_full();
            assert_eq!(
                cache.total_paras(),
                scan_paragraph_span(&full_text, true).len(),
                "paragraph count diverged at scripted step {step}"
            );
            assert_vertical_matches(&mut cache, &buf, 7);
            if step % 12 == 0 {
                assert_horizontal_matches(&mut cache, &buf, 110.0);
            }
        }

        // Exceed the 64-entry edit window before the next synchronization; the
        // cache must take its full-rebuild fallback and still match exactly.
        for _ in 0..70 {
            buf.insert("x");
        }
        assert_vertical_matches(&mut cache, &buf, 7);
        buf.set_text("新しい\r\n文書\r", None, true);
        assert_vertical_matches(&mut cache, &buf, 7);
        assert_horizontal_matches(&mut cache, &buf, 110.0);
    }

    #[test]
    fn lone_cr_seams_match_full_layout_after_incremental_edits() {
        for (initial, start, end, replacement) in [
            ("a\rb", 2, 2, "\n"),
            ("a\r\nb", 1, 2, ""),
            ("a\r\nb", 2, 3, ""),
        ] {
            let mut buf = WriterDocumentBuffer::new(initial);
            let mut cache = PaneLayoutCache::new();
            cache.set_layout_key(LayoutKey::vertical(3));
            cache.sync_with_buffer(&buf);
            buf.replace_range(
                start,
                end,
                replacement,
                None,
                None,
                DocumentEditKind::Atomic,
            );
            cache.sync_with_buffer(&buf);
            assert_vertical_matches(&mut cache, &buf, 3);
            assert_horizontal_matches(&mut cache, &buf, 60.0);
        }
    }

    #[test]
    fn merged_nonoverlapping_edit_batch_matches_full_layout() {
        let text = (0..20)
            .map(|idx| {
                let ending = match idx % 3 {
                    0 => "\r\n",
                    1 => "\n",
                    _ => "\r",
                };
                format!("p{idx:02}abcdef{ending}")
            })
            .collect::<String>();
        let mut buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(4));
        cache.sync_with_buffer(&buf);

        let replacements = ["X", "", "挿入", "\n", "\r\n", "YZ"];
        for step in 0..12 {
            let needle = format!("p{step:02}");
            let start = buf.to_string_full().find(&needle).unwrap();
            buf.replace_range(
                start,
                start + needle.len(),
                replacements[step % replacements.len()],
                None,
                None,
                DocumentEditKind::Atomic,
            );
        }
        assert_eq!(buf.edit_version(), 12);
        cache.sync_with_buffer(&buf);
        assert_vertical_matches(&mut cache, &buf, 4);
        assert_horizontal_matches(&mut cache, &buf, 90.0);
    }

    #[test]
    fn disjoint_head_and_tail_edits_preserve_middle_paragraph_entries() {
        let text = (0..600)
            .map(|idx| format!("段落{idx:03} abcdef\n"))
            .collect::<String>();
        let mut buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(5));
        cache.sync_with_buffer(&buf);
        let mut fonts = TestTextMeasurer;
        while cache.has_unmeasured() {
            cache.refine_batch_buf(&buf, &mut fonts, 256, Duration::from_secs(60));
        }

        let sampled = [1usize, 250, 499, 501, 599];
        let before: Vec<ParagraphInfo> = sampled
            .iter()
            .map(|&idx| cache.paragraph_info(idx).unwrap())
            .collect();
        assert!(before.iter().all(|info| info.is_exact));

        // One edit in paragraph 0 and one in paragraph 500, synced in
        // a single batch: the untouched middle must not be rescanned.
        let first = buf.to_string_full().find("段落000").unwrap();
        buf.replace_range(
            first,
            first + "段".len(),
            "X",
            None,
            None,
            DocumentEditKind::Atomic,
        );
        let last = buf.to_string_full().find("段落500").unwrap();
        buf.replace_range(
            last,
            last + "段".len(),
            "X",
            None,
            None,
            DocumentEditKind::Atomic,
        );
        cache.sync_with_buffer(&buf);

        for (idx, old) in sampled.iter().zip(before.iter()) {
            let info = cache.paragraph_info(*idx).unwrap();
            assert_eq!(info.para_id, old.para_id, "para {idx} id must be preserved");
            assert!(info.is_exact, "para {idx} must stay exact");
            // Paragraph 0 shrank by 2 bytes ("段" -> "X"), and so did
            // paragraph 500: starts shift by -2, or -4 after para 500.
            let delta = if *idx > 500 { 4 } else { 2 };
            assert_eq!(info.para_start_byte, old.para_start_byte - delta);
        }
        assert_vertical_matches(&mut cache, &buf, 5);
    }

    #[test]
    fn layout_key_changes_preserve_paragraph_ids_and_anchor_resolution() {
        let text = (0..300)
            .map(|idx| format!("段落{idx:03} abcdef\n"))
            .collect::<String>();
        let buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(5));
        cache.sync_with_buffer(&buf);
        let indices = [0, 63, 127, 128, 255, 299];
        let anchors: Vec<ViewportAnchor> = indices
            .into_iter()
            .map(|para_idx| {
                let info = cache.paragraph_info(para_idx).unwrap();
                ViewportAnchor {
                    para_id: info.para_id,
                    para_idx_hint: para_idx,
                    local_unit: 0,
                }
            })
            .collect();

        for key in [
            LayoutKey::vertical(2),
            LayoutKey::horizontal(90.0, WriterFontFamily::Mincho, 20.0, 0),
            LayoutKey::vertical(9),
        ] {
            cache.set_layout_key(key);
            for (para_idx, anchor) in indices.into_iter().zip(anchors.iter().copied()) {
                assert_eq!(
                    cache.paragraph_info(para_idx).unwrap().para_id,
                    anchor.para_id
                );
                let (start, resolved) = cache.resolve_anchor(anchor).unwrap();
                assert_eq!(resolved.para_id, anchor.para_id);
                assert_eq!(resolved.para_idx_hint, para_idx);
                assert_eq!(
                    start,
                    cache.paragraph_info(para_idx).unwrap().para_start_unit
                );
            }
        }
    }

    #[test]
    fn vertical_left_right_crosses_columns_and_paragraphs_without_fonts() {
        // Fresh caches (no font engine ever supplied) must resolve both
        // the within-paragraph column moves and the cross-paragraph moves
        // exactly like the full-text reference.
        let text = "abcdef\nxy\nz";
        for cursor in grapheme_boundaries(text) {
            for key in [CursorMoveDirection::Left, CursorMoveDirection::Right] {
                let buf = {
                    let mut buf = WriterDocumentBuffer::new(text);
                    buf.move_cursor(cursor, false);
                    buf
                };
                let mut cache = PaneLayoutCache::new();
                let actual = cache.move_cursor_vertical_rl(&buf, 2, key);
                let expected = reference_move_vertical(text, cursor, 2, key);
                assert_eq!(actual, expected, "cursor={cursor} key={key:?}");
            }
        }
        // Explicit cross-paragraph spot check: in vertical RL, Right from
        // the first column of paragraph 2 moves backward to the last
        // column of paragraph 1.
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("abcdef\n".len(), false);
        let mut cache = PaneLayoutCache::new();
        let crossed_back = cache.move_cursor_vertical_rl(&buf, 3, CursorMoveDirection::Right);
        assert_eq!(
            crossed_back,
            reference_move_vertical(text, buf.cursor(), 3, CursorMoveDirection::Right)
        );
        assert_ne!(crossed_back, 0, "the final column must not be skipped");
    }

    #[test]
    fn bounded_lru_retains_one_oversized_paragraph() {
        let text = "あ".repeat(MAX_CACHED_ITEMS + 100);
        let buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        prepare_vertical(&mut cache, &buf, 3);
        let mut fonts = TestTextMeasurer;
        cache.ensure_paragraph_layout_buf(&buf, 0, &mut fonts);
        assert_eq!(cache.cached_paragraph_count(), 1);
    }
}
