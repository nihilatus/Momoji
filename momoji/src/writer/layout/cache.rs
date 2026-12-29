use super::horizontal::{
    measure_horizontal_projected_units_with_measurer, place_horizontal_projected_with_ruby,
    DynMeasurer,
};
use super::index::BlockedParagraphIndex;
use super::model::{
    LayoutKey, LayoutParaIdx, ParagraphInfo, ParagraphLayout, UnitParaLocation, ViewportAnchor,
};
use super::vertical::{
    measure_vertical_projected_units_with_policy, place_vertical_projected_with_ruby,
};
use crate::kernel::{TextMeasurer, WriterFontFamily, WritingDirection};
use crate::sys_util::LruCache;
use crate::writer::buffer::WriterDocumentBuffer;
use crate::writer::cjk_rules::DEFAULT_TYPESET_POLICY;
use crate::writer::inline_text::project_paragraph_with_mode;
use std::time::{Duration, Instant};

pub(super) const MAX_CACHED_PARAS: usize = 512;
pub(super) const MAX_CACHED_ITEMS: usize = 65_536;
pub(super) const SHORT_DOCUMENT_PARAS: usize = 64;
/// Byte cap for synchronous short-document layout preparation so a file with
/// few but huge paragraphs (e.g. hundreds of KiB in horizontal mode) cannot
/// stall the single-core main thread inside `sync_and_prepare`.
pub(super) const SHORT_DOCUMENT_MAX_BYTES: usize = 32 * 1024;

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

#[derive(Debug)]
struct CachedParagraph {
    para_version: u64,
    layout: ParagraphLayout,
}

/// Paragraph-layout LRU: counting wrapper over the shared
/// [`LruCache`](crate::sys_util::LruCache) (keyed by paragraph id),
/// enforcing the paragraph/item caps and the per-version check.
#[derive(Debug, Default)]
pub(super) struct ParagraphLru {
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

    fn peek(&self, para_id: u64, para_version: u64) -> Option<&ParagraphLayout> {
        self.inner
            .peek(&para_id)
            .filter(|cached| cached.para_version == para_version)
            .map(|cached| &cached.layout)
    }

    fn get(&mut self, para_id: u64, para_version: u64) -> Option<&ParagraphLayout> {
        if self.peek(para_id, para_version).is_none() {
            self.remove(para_id);
            return None;
        }
        self.inner.get(&para_id).map(|cached| &cached.layout)
    }

    fn remove(&mut self, para_id: u64) -> Option<ParagraphLayout> {
        let (_, cached) = self.inner.remove(&para_id)?;
        self.cached_items -= cached.layout.item_count();
        Some(cached.layout)
    }

    fn insert(&mut self, para_id: u64, para_version: u64, layout: ParagraphLayout) {
        self.remove(para_id);
        let item_count = layout.item_count();
        while !self.inner.is_empty()
            && (self.inner.len() >= MAX_CACHED_PARAS
                || self.cached_items.saturating_add(item_count) > MAX_CACHED_ITEMS)
        {
            let (_, tail) = self
                .inner
                .remove_lru()
                .expect("non-empty LRU must have a tail");
            self.cached_items -= tail.layout.item_count();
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

#[derive(Debug)]
pub struct PaneLayoutCache {
    pub(super) index: Option<BlockedParagraphIndex>,
    pub(super) layout_key: Option<LayoutKey>,
    doc_generation: u64,
    synced_edit_version: u64,
    pub(super) lru: ParagraphLru,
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

    pub fn paragraph_info(&self, para_idx: LayoutParaIdx) -> Option<ParagraphInfo> {
        self.index.as_ref()?.paragraph_info(para_idx)
    }

    pub fn cached_paragraph_layout(&self, para_idx: LayoutParaIdx) -> Option<&ParagraphLayout> {
        let info = self.paragraph_info(para_idx)?;
        self.lru.peek(info.para_id, info.para_version)
    }

    pub fn byte_to_para(&self, byte_offset: usize) -> (LayoutParaIdx, usize) {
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

    pub fn locate_para_id(&self, para_id: u64, idx_hint: LayoutParaIdx) -> Option<LayoutParaIdx> {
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
        para_idx: LayoutParaIdx,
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
    pub(super) fn ensure_vertical_paragraph_layout_buf(
        &mut self,
        buf: &WriterDocumentBuffer,
        para_idx: LayoutParaIdx,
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
        para_idx: LayoutParaIdx,
        measurer: Option<&mut M>,
    ) -> &ParagraphLayout {
        let info = self
            .paragraph_info(para_idx)
            .expect("visible paragraph index must exist");
        let cache_hit = self.lru.peek(info.para_id, info.para_version).is_some();
        if cache_hit {
            return self.lru.get(info.para_id, info.para_version).unwrap();
        }
        let key = self.layout_key.expect("layout key must be initialized");
        #[cfg(test)]
        {
            self.layout_computations += 1;
        }
        let projected = project_paragraph_with_mode(body, key.projection_mode());
        let layout = match key.direction {
            WritingDirection::VerticalRl => place_vertical_projected_with_ruby(
                &projected,
                key.rows_per_col(),
                &DEFAULT_TYPESET_POLICY,
                key.ruby_font_scale(),
            ),
            WritingDirection::Horizontal => {
                let measurer = measurer.expect("horizontal layout requires a text measurer");
                let mut dyn_measurer = DynMeasurer(measurer);
                place_horizontal_projected_with_ruby(
                    &projected,
                    key.horizontal_spec(),
                    &DEFAULT_TYPESET_POLICY,
                    &mut dyn_measurer,
                    key.ruby_font_scale(),
                )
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
                let projected = project_paragraph_with_mode(&body_cow, key.projection_mode());
                let exact_units = match key.direction {
                    WritingDirection::VerticalRl => measure_vertical_projected_units_with_policy(
                        &projected,
                        key.rows_per_col(),
                        &DEFAULT_TYPESET_POLICY,
                    ),
                    WritingDirection::Horizontal => {
                        let mut dyn_measurer = DynMeasurer(measurer);
                        measure_horizontal_projected_units_with_measurer(
                            &projected,
                            key.horizontal_spec(),
                            &DEFAULT_TYPESET_POLICY,
                            &mut dyn_measurer,
                        )
                    }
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

    #[cfg(test)]
    pub fn layout_computations(&self) -> usize {
        self.layout_computations
    }

    #[cfg(test)]
    pub(super) fn cached_paragraph_count(&self) -> usize {
        self.lru.len()
    }
}
