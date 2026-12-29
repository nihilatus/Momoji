use super::stream::draft_size_limit_error;
use super::*;
use crate::writer::cjk_rules::TextMetrics;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

impl ParagraphTree {
    #[allow(clippy::should_implement_trait)] // inherent constructor matches established ParagraphTree::from_str call sites
    pub fn from_str(s: &str) -> Self {
        Self::from_str_with_metrics(s, TextMetricsConfig::DEFAULT)
    }

    pub fn from_str_with_metrics(s: &str, metrics_config: TextMetricsConfig) -> Self {
        let paras = split_span(s, true, metrics_config);
        let leaves = pack_paras(&paras);
        Self {
            root: build_root(leaves),
            metrics_config,
        }
    }

    /// Streaming counterpart of `from_str` over already-read bytes using
    /// [`TextMetricsConfig::DEFAULT`].
    pub fn from_reader_normalized<R: io::Read>(reader: R) -> io::Result<Self> {
        Self::from_reader_normalized_with_metrics(reader, TextMetricsConfig::DEFAULT)
    }

    /// Streaming counterpart of `from_str_with_metrics` over already-read bytes:
    /// validates UTF-8, normalizes `\r\n`/`\r` to `\n`, and packs leaves
    /// with the same `LEAF_MAX_PARAS` / `LEAF_MAX_BYTES` conditions as
    /// [`pack_paras`] without ever holding the whole document (or a
    /// second normalized copy) in memory.
    pub fn from_reader_normalized_with_metrics<R: io::Read>(
        reader: R,
        metrics_config: TextMetricsConfig,
    ) -> io::Result<Self> {
        fn flush_leaf(
            leaves: &mut Vec<Arc<TreeNode>>,
            text: &mut String,
            metas: &mut Vec<ParaMeta>,
        ) {
            let taken_text = std::mem::take(text);
            let taken_metas = std::mem::take(metas);
            let summary = TreeSummary::from_metas(&taken_metas);
            leaves.push(Arc::new(TreeNode::Leaf(LeafNode {
                text: taken_text,
                metas: taken_metas,
                summary,
            })));
        }

        let mut leaves: Vec<Arc<TreeNode>> = Vec::new();
        let mut cur_text = String::new();
        let mut cur_metas: Vec<ParaMeta> = Vec::new();
        let mut cur_bytes: usize = 0;
        let mut total_bytes: usize = 0;
        stream_normalized_paragraphs(reader, |raw, nl_len| {
            if u32::try_from(raw.len()).is_err() {
                return Err(draft_size_limit_error());
            }
            total_bytes = total_bytes
                .checked_add(raw.len())
                .filter(|&total| total <= isize::MAX as usize)
                .ok_or_else(draft_size_limit_error)?;
            if !cur_metas.is_empty()
                && (cur_metas.len() >= LEAF_MAX_PARAS
                    || cur_bytes
                        .checked_add(raw.len())
                        .is_none_or(|next| next > LEAF_MAX_BYTES))
            {
                flush_leaf(&mut leaves, &mut cur_text, &mut cur_metas);
                cur_bytes = 0;
            }
            let meta = make_meta(raw, nl_len, metrics_config);
            cur_text.push_str(raw);
            cur_metas.push(meta);
            cur_bytes += raw.len();
            Ok(())
        })?;
        if !cur_metas.is_empty() {
            flush_leaf(&mut leaves, &mut cur_text, &mut cur_metas);
        }
        Ok(Self {
            root: build_root(leaves),
            metrics_config,
        })
    }

    pub fn metrics_config(&self) -> TextMetricsConfig {
        self.metrics_config
    }

    /// Updates the metrics configuration and recomputes leaf/subtree counts
    /// without reallocating a whole-document string. Returns `true` if the
    /// configuration changed.
    pub fn set_metrics_config(&mut self, metrics_config: TextMetricsConfig) -> bool {
        if self.metrics_config == metrics_config {
            return false;
        }
        self.metrics_config = metrics_config;
        self.root = rebuild_node_metrics(&self.root, metrics_config);
        true
    }

    pub fn summary(&self) -> TreeSummary {
        *self.root.summary()
    }

    /// 128-bit whole-document hash in O(1) from the root summary.
    pub fn doc_hash(&self) -> DocHash {
        self.root.summary().doc_hash()
    }

    /// Strict UTF-8 char-boundary test (never silently floors):
    /// `byte == 0` and `byte == byte_len()` are boundaries, offsets
    /// past the end are not.
    pub(crate) fn is_char_boundary(&self, byte: usize) -> bool {
        tree_is_char_boundary(&self.root, byte)
    }

    /// Summary of the paragraph range `para_range` computed from the
    /// B-tree's stored node summaries (only the boundary paths are
    /// descended; fully-covered subtrees are accounted in O(1) each).
    /// The range is clamped to the paragraph count, and empty ranges
    /// yield a zero summary. The result matches `measure_text` of the
    /// corresponding paragraph slice field-for-field.
    pub fn summary_range_paras(&self, para_range: Range<TreeParaIdx>) -> TreeSummary {
        let total = self.para_count();
        let start = para_range.start.get().min(total);
        let end = para_range.end.get().min(total).max(start);
        if start >= end {
            return TreeSummary::default();
        }
        let mut out = TreeSummary::default();
        summary_range_collect(&self.root, 0, start, end, &mut out);
        out
    }

    /// Collects every Markdown heading in document order, pruning
    /// subtrees whose summary reports `heading_count == 0` without
    /// descending into them. Per-entry section statistics come from
    /// [`Self::summary_range_paras`].
    pub fn collect_outline(&self) -> Vec<OutlineEntry> {
        let mut headings: Vec<(usize, usize, u8, String)> = Vec::new();
        if self.root.summary().heading_count > 0 {
            collect_headings(
                &self.root,
                0,
                0,
                self.metrics_config.projection_mode,
                &mut headings,
            );
        }
        let total_paras = self.para_count();
        // `section_ends[i]` = para index of the next heading whose
        // level is <= heading i's level (or the document end).
        // Reverse scan with a monotone stack of (level, para_idx):
        // popping every stricter (deeper) candidate leaves the nearest
        // level-<= entry on top.
        let mut section_ends = vec![total_paras; headings.len()];
        let mut stack: Vec<(u8, usize)> = Vec::with_capacity(headings.len());
        for i in (0..headings.len()).rev() {
            let level = headings[i].2;
            while stack.last().is_some_and(|&(l, _)| l > level) {
                stack.pop();
            }
            if let Some(&(_, para_idx)) = stack.last() {
                section_ends[i] = para_idx;
            }
            stack.push((level, headings[i].0));
        }
        let mut entries = Vec::with_capacity(headings.len());
        for (i, (para_idx, start_byte, level, title)) in headings.into_iter().enumerate() {
            let para_idx = TreeParaIdx(para_idx);
            let section_end_para = TreeParaIdx(section_ends[i]);
            let section = self.summary_range_paras(para_idx..section_end_para);
            entries.push(OutlineEntry {
                para_idx,
                start_byte,
                level,
                title,
                section_end_para,
                section_chars: section.visible_grapheme_count,
                section_genko_cells: section.genko_cells,
            });
        }
        entries
    }

    pub fn text_metrics(&self) -> TextMetrics {
        let s = self.root.summary();
        TextMetrics {
            utf8_bytes: s.bytes,
            grapheme_count: s.grapheme_count,
            visible_grapheme_count: s.visible_grapheme_count,
            genko_cells: s.genko_cells,
            genko_lines: s.genko_lines,
        }
    }

    pub fn byte_len(&self) -> usize {
        self.root.summary().bytes
    }

    pub fn is_empty(&self) -> bool {
        self.byte_len() == 0
    }

    pub fn para_count(&self) -> usize {
        self.root.summary().para_count
    }

    pub fn as_contiguous_str(&self) -> Option<&str> {
        match &*self.root {
            TreeNode::Leaf(leaf) => Some(&leaf.text),
            TreeNode::Internal(_) => None,
        }
    }

    pub fn to_string_full(&self) -> String {
        if let Some(s) = self.as_contiguous_str() {
            return s.to_string();
        }
        let mut out = String::with_capacity(self.byte_len());
        for chunk in self.snapshot().chunks() {
            out.push_str(chunk);
        }
        out
    }

    pub fn slice_cow(&self, range: Range<usize>) -> Cow<'_, str> {
        let len = self.byte_len();
        let mut start = range.start.min(len);
        let mut end = range.end.min(len).max(start);
        if start == end {
            return Cow::Borrowed("");
        }
        // UTF-8 code-point boundary protection only (no grapheme scan).
        let (leaf_start, leaf) = leaf_containing(&self.root, start);
        while start > leaf_start && !leaf.text.is_char_boundary(start - leaf_start) {
            start -= 1;
        }
        let local_end_in_leaf = |byte: usize| -> usize {
            let (ls, lf) = leaf_containing(&self.root, byte.min(len));
            let mut e = byte.min(len);
            if e == len {
                return len;
            }
            while e < ls + lf.text.len() && !lf.text.is_char_boundary(e - ls) {
                e += 1;
            }
            e
        };
        end = local_end_in_leaf(end).max(start);
        if start == end {
            return Cow::Borrowed("");
        }
        let (s_leaf_start, s_leaf) = leaf_containing(&self.root, start);
        let s_leaf_end = s_leaf_start + s_leaf.text.len();
        if end <= s_leaf_end {
            return Cow::Borrowed(&s_leaf.text[start - s_leaf_start..end - s_leaf_start]);
        }
        let mut out = String::with_capacity(end - start);
        let mut pos = start;
        while pos < end {
            let (ls, leaf) = leaf_containing(&self.root, pos);
            let seg_end = (ls + leaf.text.len()).min(end);
            out.push_str(&leaf.text[pos - ls..seg_end - ls]);
            pos = seg_end;
        }
        Cow::Owned(out)
    }

    /// Linear leaf walk collecting `(content_hash, body)` for every
    /// paragraph in document order (Phase 4C diff signatures). Bodies
    /// borrow the leaf text, so no paragraph text is copied; the walk is
    /// O(paragraphs + tree height), never per-index tree searches.
    pub(crate) fn collect_para_signatures(&self) -> Vec<(u64, &str)> {
        fn collect<'a>(node: &'a TreeNode, out: &mut Vec<(u64, &'a str)>) {
            match node {
                TreeNode::Leaf(leaf) => {
                    let mut local = 0usize;
                    for meta in &leaf.metas {
                        let body_len = meta.byte_len as usize - meta.nl_len as usize;
                        out.push((meta.content_hash, &leaf.text[local..local + body_len]));
                        local += meta.byte_len as usize;
                    }
                }
                TreeNode::Internal(internal) => {
                    for child in &internal.children {
                        collect(child, out);
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(self.para_count());
        collect(&self.root, &mut out);
        debug_assert_eq!(out.len(), self.para_count());
        out
    }

    pub fn paragraph_body(&self, para_idx: TreeParaIdx) -> &str {
        let (start, meta) = self.paragraph_meta(para_idx);
        let body_len = meta.byte_len as usize - meta.nl_len as usize;
        match self.slice_cow(start..start + body_len) {
            Cow::Borrowed(s) => s,
            Cow::Owned(_) => unreachable!("a paragraph body never crosses a leaf boundary"),
        }
    }

    pub fn paragraph_meta(&self, para_idx: TreeParaIdx) -> (usize, ParaMeta) {
        assert!(
            para_idx.get() < self.para_count(),
            "paragraph index {para_idx} out of range"
        );
        find_para_meta(&self.root, para_idx.get(), 0, 0)
    }

    /// Index of the paragraph containing `byte` (`byte == len` maps to the last).
    pub(crate) fn para_idx_at_byte(&self, byte: usize) -> TreeParaIdx {
        TreeParaIdx(find_para_idx_at(&self.root, byte.min(self.byte_len())))
    }

    /// `(leaf_start_byte, leaf_text)` for the leaf holding `byte`
    /// (the last leaf when `byte >= len`).
    pub(crate) fn leaf_containing(&self, byte: usize) -> (usize, &str) {
        let byte = byte.min(self.byte_len());
        let (start, leaf) = leaf_containing(&self.root, byte);
        (start, &leaf.text)
    }

    /// `(leaf_start_byte, leaf_text)` for the leaf holding `byte - 1`.
    pub(crate) fn leaf_before_byte(&self, byte: usize) -> (usize, &str) {
        debug_assert!(byte > 0);
        self.leaf_containing(byte - 1)
    }

    pub(crate) fn byte_at(&self, byte: usize) -> Option<u8> {
        if byte >= self.byte_len() {
            return None;
        }
        let (leaf_start, leaf_text) = self.leaf_containing(byte);
        leaf_text.as_bytes().get(byte - leaf_start).copied()
    }

    fn floor_char_boundary(&self, byte: usize) -> usize {
        let byte = byte.min(self.byte_len());
        if byte == 0 || byte == self.byte_len() {
            return byte;
        }
        let (leaf_start, leaf_text) = self.leaf_containing(byte);
        let mut local = byte - leaf_start;
        while local > 0 && !leaf_text.is_char_boundary(local) {
            local -= 1;
        }
        leaf_start + local
    }

    pub fn replace_byte_range(&mut self, start: usize, end: usize, replacement: &str) {
        let total = self.byte_len();
        // Snap both ends down to UTF-8 char boundaries up front so the
        // internal slice assembly never sees mid-character offsets (which
        // `slice_cow` would otherwise adjust in opposite directions).
        let start = self.floor_char_boundary(start.min(total));
        let end = self.floor_char_boundary(end.clamp(start, total));
        if start == end && replacement.is_empty() {
            return;
        }
        let first_para = self.para_idx_at_byte(start);
        let last_para = self.para_idx_at_byte(end);
        let (old_span_start, first_meta) = self.paragraph_meta(first_para);
        let (last_para_start, last_meta) = self.paragraph_meta(last_para);
        let old_span_end = last_para_start + last_meta.byte_len as usize;
        let _ = first_meta;
        // `last_para` being the final paragraph (not byte-end equality) is
        // the correct document-end test: a `\n`-terminated document's final
        // empty paragraph shares its byte-end with the previous paragraph.
        let document_end = last_para.get() + 1 == self.para_count();

        let mut new_span = String::with_capacity(
            (start - old_span_start) + replacement.len() + (old_span_end - end),
        );
        new_span.push_str(&self.slice_cow(old_span_start..start));
        new_span.push_str(replacement);
        new_span.push_str(&self.slice_cow(end..old_span_end));

        let new_paras = split_span(&new_span, document_end, self.metrics_config);
        let nodes = replace_in_node(&self.root, 0, first_para.get(), last_para.get(), &new_paras);
        self.root = build_root(nodes);
    }

    pub fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            root: Arc::clone(&self.root),
            metrics_config: self.metrics_config,
        }
    }
}
