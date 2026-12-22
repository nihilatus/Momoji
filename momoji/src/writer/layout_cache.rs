use crate::config::WriterFontFamily;
use crate::ime::WritingDirection;
use crate::sys_util::LruCache;
use crate::writer::buffer::{translate_position_through_edit, BufferEdit, WriterDocumentBuffer};
use crate::writer::layout::{
    measure_horizontal_paragraph_units, measure_vertical_paragraph_units,
    place_horizontal_paragraph, place_vertical_paragraph, CursorMoveDirection, ParagraphLayout,
    ParagraphPlaced, TextMeasurer,
};
use std::time::{Duration, Instant};

const BLOCK_TARGET: usize = 128;
const BLOCK_MAX: usize = 256;
const BLOCK_MIN: usize = 64;
const MAX_CACHED_PARAS: usize = 512;
const MAX_CACHED_ITEMS: usize = 65_536;
const SHORT_DOCUMENT_PARAS: usize = 64;
/// Byte cap for synchronous short-document layout preparation so a file with
/// few but huge paragraphs (e.g. hundreds of KiB in horizontal mode) cannot
/// stall the single-core main thread inside `sync_and_prepare`.
const SHORT_DOCUMENT_MAX_BYTES: usize = 32 * 1024;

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
    para_version: u64,
    layout: ParagraphLayout,
}

/// Paragraph-layout LRU: counting wrapper over the shared
/// [`LruCache`](crate::sys_util::LruCache) (keyed by paragraph id),
/// enforcing the paragraph/item caps and the per-version check.
#[derive(Debug, Default)]
struct ParagraphLru {
    inner: LruCache<u64, CachedParagraph>,
    cached_items: usize,
}

impl ParagraphLru {
    fn clear(&mut self) {
        self.inner = LruCache::default();
        self.cached_items = 0;
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.len()
    }

    fn contains_version(&self, para_id: u64, para_version: u64) -> bool {
        self.inner
            .peek(&para_id)
            .is_some_and(|cached| cached.para_version == para_version)
    }

    fn get(&mut self, para_id: u64, para_version: u64) -> Option<&ParagraphLayout> {
        if !self.contains_version(para_id, para_version) {
            self.remove(para_id);
            return None;
        }
        self.inner.get(&para_id).map(|cached| &cached.layout)
    }

    fn remove(&mut self, para_id: u64) -> Option<ParagraphLayout> {
        let (_, cached) = self.inner.remove(&para_id)?;
        self.cached_items -= layout_item_count(&cached.layout);
        Some(cached.layout)
    }

    fn insert(&mut self, para_id: u64, para_version: u64, layout: ParagraphLayout) {
        self.remove(para_id);
        let item_count = layout_item_count(&layout);
        while !self.inner.is_empty()
            && (self.inner.len() >= MAX_CACHED_PARAS
                || self.cached_items.saturating_add(item_count) > MAX_CACHED_ITEMS)
        {
            let (_, tail) = self
                .inner
                .remove_lru()
                .expect("non-empty LRU must have a tail");
            self.cached_items -= layout_item_count(&tail.layout);
        }
        // A single oversized paragraph is still admitted after all
        // older entries have been evicted; the loop above can never
        // spin on that paragraph.
        self.cached_items += item_count;
        self.inner.insert(
            para_id,
            CachedParagraph {
                para_version,
                layout,
            },
        );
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
    index_epoch: u64,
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
            index_epoch: 0,
            #[cfg(test)]
            layout_computations: 0,
        }
    }

    pub fn index_epoch(&self) -> u64 {
        self.index_epoch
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
            self.index_epoch = self.index_epoch.wrapping_add(1);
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
                self.index_epoch = self.index_epoch.wrapping_add(1);
            }
        }
    }

    /// Synchronizes and exactly measures short documents (within both paragraph
    /// and byte bounds) in the current frame; larger ones refine incrementally.
    pub fn sync_and_prepare<M: TextMeasurer + ?Sized>(
        &mut self,
        buf: &WriterDocumentBuffer,
        key: LayoutKey,
        measurer: &mut M,
    ) {
        self.set_layout_key(key);
        self.sync_with_buffer(buf);
        if self.total_paras() <= SHORT_DOCUMENT_PARAS && buf.byte_len() <= SHORT_DOCUMENT_MAX_BYTES
        {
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
        let cache_hit = self.lru.contains_version(info.para_id, info.para_version);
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

    #[allow(clippy::too_many_arguments)] // cursor-move parameters mirror the viewport call shape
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
        self.lru.len()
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
mod tests;
