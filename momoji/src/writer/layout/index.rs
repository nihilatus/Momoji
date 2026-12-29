use super::model::{LayoutKey, LayoutParaIdx, ParagraphInfo, UnitParaLocation};
use crate::kernel::WritingDirection;
use crate::writer::inline_text::{InlineProjectionMode, RubySkipTracker};

pub(super) const BLOCK_TARGET: usize = 128;
pub(super) const BLOCK_MAX: usize = 256;
pub(super) const BLOCK_MIN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScannedParaPart {
    pub(super) byte_len: usize,
    pub(super) visible_body_bytes: usize,
    pub(super) nl_len: u8,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ParaIndexEntry {
    pub(super) para_id: u64,
    pub(super) para_version: u64,
    pub(super) byte_len: u32,
    pub(super) visible_body_bytes: u32,
    pub(super) nl_len: u8,
    pub(super) visual_units: u32,
    pub(super) is_exact: bool,
}

impl ParaIndexEntry {
    pub(super) fn body_len(self) -> usize {
        self.byte_len as usize - self.nl_len as usize
    }
}

#[derive(Debug, Clone)]
pub(super) struct ParaBlock {
    pub(super) total_bytes: usize,
    pub(super) total_units: usize,
    pub(super) unmeasured_count: u32,
    pub(super) entries: Vec<ParaIndexEntry>,
}

impl ParaBlock {
    pub(super) fn new(entries: Vec<ParaIndexEntry>) -> Self {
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

#[derive(Debug)]
pub(super) struct BlockedParagraphIndex {
    pub(super) blocks: Vec<ParaBlock>,
    pub(super) key: LayoutKey,
    pub(super) total_bytes: usize,
    pub(super) total_units: usize,
    pub(super) total_paras: usize,
    pub(super) unmeasured_total: usize,
    pub(super) next_para_id: u64,
}

impl BlockedParagraphIndex {
    /// Builds the index by linearly scanning snapshot leaf chunks (never
    /// assembling the full text). Lone `\r` terminates a layout paragraph
    /// here, intentionally independent of `ParagraphTree`'s `\n`-only
    /// splitting.
    pub(super) fn new_from_chunks<'a>(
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

    pub(super) fn from_parts(
        parts: Vec<ScannedParaPart>,
        total_bytes: usize,
        key: LayoutKey,
    ) -> Self {
        let mut next_para_id = 1;
        let entries = parts
            .into_iter()
            .map(|part| {
                let para_id = next_para_id;
                next_para_id += 1;
                estimated_entry(
                    para_id,
                    part.byte_len,
                    part.visible_body_bytes,
                    part.nl_len,
                    key,
                )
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

    pub(super) fn reestimate_all(&mut self, key: LayoutKey) {
        self.key = key;
        for block in &mut self.blocks {
            for entry in &mut block.entries {
                entry.visual_units = estimate_units(
                    entry.byte_len as usize,
                    entry.visible_body_bytes as usize,
                    entry.nl_len,
                    key,
                );
                entry.is_exact = false;
            }
            *block = ParaBlock::new(std::mem::take(&mut block.entries));
        }
        self.recompute_totals();
    }

    pub(super) fn recompute_totals(&mut self) {
        self.total_bytes = self.blocks.iter().map(|block| block.total_bytes).sum();
        self.total_units = self.blocks.iter().map(|block| block.total_units).sum();
        self.total_paras = self.blocks.iter().map(|block| block.entries.len()).sum();
        self.unmeasured_total = self
            .blocks
            .iter()
            .map(|block| block.unmeasured_count as usize)
            .sum();
    }

    pub(super) fn debug_assert_consistent(&self, expected_bytes: usize) {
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

    pub(super) fn entry_location(&self, para_idx: usize) -> Option<(usize, usize)> {
        let mut base = 0usize;
        for (block_idx, block) in self.blocks.iter().enumerate() {
            if para_idx < base + block.entries.len() {
                return Some((block_idx, para_idx - base));
            }
            base += block.entries.len();
        }
        None
    }

    pub(super) fn entry(&self, para_idx: usize) -> Option<&ParaIndexEntry> {
        let (block_idx, entry_idx) = self.entry_location(para_idx)?;
        self.blocks[block_idx].entries.get(entry_idx)
    }

    pub(super) fn block_para_base(&self, target_block: usize) -> usize {
        self.blocks
            .iter()
            .take(target_block)
            .map(|block| block.entries.len())
            .sum()
    }

    pub(super) fn paragraph_info(&self, para_idx: LayoutParaIdx) -> Option<ParagraphInfo> {
        let (target_block, target_entry) = self.entry_location(para_idx.get())?;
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

    pub(super) fn byte_to_para(&self, byte_offset: usize) -> (LayoutParaIdx, usize) {
        let byte_offset = byte_offset.min(self.total_bytes);
        if byte_offset == self.total_bytes {
            let last_idx = LayoutParaIdx(self.total_paras - 1);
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
                    return (LayoutParaIdx(para_idx), para_start);
                }
                para_idx += 1;
                para_start = para_end;
            }
        }
        unreachable!("a clamped byte offset belongs to a paragraph")
    }

    pub(super) fn unit_to_para(&self, global_unit: usize) -> UnitParaLocation {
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
                        para_idx: LayoutParaIdx(para_idx),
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

    pub(super) fn locate_para_id(
        &self,
        para_id: u64,
        idx_hint: LayoutParaIdx,
    ) -> Option<LayoutParaIdx> {
        if self
            .entry(idx_hint.get())
            .is_some_and(|entry| entry.para_id == para_id)
        {
            return Some(idx_hint);
        }
        let mut para_idx = 0usize;
        for block in &self.blocks {
            for entry in &block.entries {
                if entry.para_id == para_id {
                    return Some(LayoutParaIdx(para_idx));
                }
                para_idx += 1;
            }
        }
        None
    }

    pub(super) fn set_exact_units(&mut self, para_idx: LayoutParaIdx, exact_units: u32) {
        let Some((block_idx, entry_idx)) = self.entry_location(para_idx.get()) else {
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
}

/// Chunked paragraph segmentation over the concatenated chunks without
/// assembling them: same `\n`/`\r\n`/lone-`\r` splitting as the single-span
/// scan below, while counting exact visible body bytes (stripping explicit
/// `｜base《reading》` markup/reading bytes) in O(N) zero-alloc time.
pub(super) fn scan_paragraph_chunks<'a>(
    chunks: impl Iterator<Item = &'a str>,
    total_bytes: usize,
    document_end: bool,
) -> Vec<ScannedParaPart> {
    let mut parts: Vec<ScannedParaPart> = Vec::new();
    let mut para_start = 0usize;
    let mut global = 0usize;
    let mut pending_cr: Option<usize> = None;
    let mut last_byte: Option<u8> = None;
    let mut ruby = RubySkipTracker::new();
    let push_part = |parts: &mut Vec<ScannedParaPart>,
                     byte_len: usize,
                     nl_len: u8,
                     ruby: &mut RubySkipTracker| {
        let body_len = byte_len - nl_len as usize;
        let visible_body_bytes = ruby.finish_para(body_len);
        parts.push(ScannedParaPart {
            byte_len,
            visible_body_bytes,
            nl_len,
        });
    };
    for chunk in chunks {
        let bytes = chunk.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            let gi = global + i;
            last_byte = Some(b);
            if let Some(cr_idx) = pending_cr.take() {
                if b == b'\n' {
                    push_part(&mut parts, gi + 1 - para_start, 2, &mut ruby);
                    para_start = gi + 1;
                    continue;
                }
                push_part(&mut parts, cr_idx + 1 - para_start, 1, &mut ruby);
                para_start = cr_idx + 1;
            }
            match b {
                b'\n' => {
                    let nl_len = if i > 0 && bytes[i - 1] == b'\r' { 2 } else { 1 };
                    push_part(&mut parts, gi + 1 - para_start, nl_len, &mut ruby);
                    para_start = gi + 1;
                }
                b'\r' => {
                    if i + 1 < bytes.len() {
                        if bytes[i + 1] != b'\n' {
                            push_part(&mut parts, gi + 1 - para_start, 1, &mut ruby);
                            para_start = gi + 1;
                        }
                    } else {
                        pending_cr = Some(gi);
                    }
                }
                _ => ruby.feed_byte(b),
            }
        }
        global += bytes.len();
    }
    if let Some(cr_idx) = pending_cr {
        push_part(&mut parts, cr_idx + 1 - para_start, 1, &mut ruby);
        para_start = cr_idx + 1;
    }
    if para_start < total_bytes
        || parts.is_empty()
        || (document_end && matches!(last_byte, Some(b'\n' | b'\r')))
    {
        push_part(&mut parts, total_bytes - para_start, 0, &mut ruby);
    }
    parts
}

pub(super) fn scan_paragraph_span(text: &str, document_end: bool) -> Vec<ScannedParaPart> {
    scan_paragraph_chunks(std::iter::once(text), text.len(), document_end)
}

pub(super) fn estimate_units(
    byte_len: usize,
    visible_body_bytes: usize,
    nl_len: u8,
    key: LayoutKey,
) -> u32 {
    let body_len = if key.projection_mode() == InlineProjectionMode::ExplicitRuby {
        visible_body_bytes
    } else {
        byte_len - nl_len as usize
    };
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

pub(super) fn estimated_entry(
    para_id: u64,
    byte_len: usize,
    visible_body_bytes: usize,
    nl_len: u8,
    key: LayoutKey,
) -> ParaIndexEntry {
    ParaIndexEntry {
        para_id,
        para_version: 1,
        byte_len: u32::try_from(byte_len).expect("paragraph exceeds 32-bit length"),
        visible_body_bytes: u32::try_from(visible_body_bytes)
            .expect("paragraph visible bytes exceed 32-bit length"),
        nl_len,
        visual_units: estimate_units(byte_len, visible_body_bytes, nl_len, key),
        is_exact: false,
    }
}

pub(super) fn pack_blocks(entries: Vec<ParaIndexEntry>) -> Vec<ParaBlock> {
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
