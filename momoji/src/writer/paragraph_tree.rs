//! Copy-on-write packed-leaf B-tree over `\n`-separated paragraphs.
//!
//! The tree splits paragraphs only at `\n` (`nl_len` 0/1/2 for final/`\n`/`\r\n`),
//! so no grapheme cluster ever spans a leaf boundary (UAX #29 GB3/GB4/GB5) and
//! per-paragraph [`crate::writer::cjk_rules::measure_single_paragraph`] metrics
//! sum exactly to [`crate::writer::cjk_rules::measure_text`] of the full text.
//! Leaves pack many paragraphs into one contiguous `String`; updates path-copy
//! only the spine from the root to affected leaves, making snapshots O(1).

use crate::writer::cjk_rules::{measure_single_paragraph, TextMetrics};
use std::borrow::Cow;
use std::io;
use std::ops::Range;
use std::sync::Arc;

pub(crate) const LEAF_MAX_PARAS: usize = 64;
pub(crate) const LEAF_MIN_PARAS: usize = 16;
pub(crate) const LEAF_MAX_BYTES: usize = 8192;
pub(crate) const INTERNAL_MAX_CHILDREN: usize = 32;
pub(crate) const INTERNAL_MIN_CHILDREN: usize = 8;

const TITLE_MAX_CHARS: usize = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParaMeta {
    pub byte_len: u32,
    pub nl_len: u8,
    pub heading_level: u8,
    pub grapheme_count: u32,
    pub visible_grapheme_count: u32,
    pub genko_cells: u32,
    pub genko_lines: u32,
    pub content_hash: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TreeSummary {
    pub bytes: usize,
    pub para_count: usize,
    pub grapheme_count: usize,
    pub visible_grapheme_count: usize,
    pub genko_cells: usize,
    pub genko_lines: usize,
    pub heading_count: usize,
}

impl TreeSummary {
    fn add_meta(&mut self, meta: &ParaMeta) {
        self.bytes += meta.byte_len as usize;
        self.para_count += 1;
        self.grapheme_count += meta.grapheme_count as usize;
        self.visible_grapheme_count += meta.visible_grapheme_count as usize;
        self.genko_cells += meta.genko_cells as usize;
        self.genko_lines += meta.genko_lines as usize;
        if meta.heading_level > 0 {
            self.heading_count += 1;
        }
    }

    fn add_summary(&mut self, other: &TreeSummary) {
        self.bytes += other.bytes;
        self.para_count += other.para_count;
        self.grapheme_count += other.grapheme_count;
        self.visible_grapheme_count += other.visible_grapheme_count;
        self.genko_cells += other.genko_cells;
        self.genko_lines += other.genko_lines;
        self.heading_count += other.heading_count;
    }

    fn from_metas(metas: &[ParaMeta]) -> Self {
        let mut summary = TreeSummary::default();
        for meta in metas {
            summary.add_meta(meta);
        }
        summary
    }

    fn from_children(children: &[Arc<TreeNode>]) -> Self {
        let mut summary = TreeSummary::default();
        for child in children {
            summary.add_summary(child.summary());
        }
        summary
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn heading_level_of(body: &str) -> u8 {
    let bytes = body.as_bytes();
    let mut level = 0usize;
    while level < bytes.len() && bytes[level] == b'#' {
        level += 1;
    }
    if level == 0 || level > 6 {
        return 0;
    }
    match bytes.get(level) {
        None => level as u8,
        Some(b' ' | b'\t') => level as u8,
        Some(_) => 0,
    }
}

fn make_meta(raw_para: &str, nl_len: u8) -> ParaMeta {
    let body_len = raw_para.len() - nl_len as usize;
    let body = &raw_para[..body_len];
    let m = measure_single_paragraph(raw_para, nl_len);
    ParaMeta {
        byte_len: u32::try_from(raw_para.len()).expect("paragraph exceeds 32-bit length"),
        nl_len,
        heading_level: heading_level_of(body),
        grapheme_count: u32::try_from(m.grapheme_count).unwrap_or(u32::MAX),
        visible_grapheme_count: u32::try_from(m.visible_grapheme_count).unwrap_or(u32::MAX),
        genko_cells: u32::try_from(m.genko_cells).unwrap_or(u32::MAX),
        genko_lines: u32::try_from(m.genko_lines).unwrap_or(u32::MAX),
        content_hash: fnv1a64(body.as_bytes()),
    }
}

/// Splits `text` at `\n` boundaries only. When `document_end` is true a
/// trailing empty final paragraph is synthesized if the text ends with `\n`
/// (or the span is empty), mirroring whole-document paragraph counting.
fn split_span(text: &str, document_end: bool) -> Vec<(String, ParaMeta)> {
    let bytes = text.as_bytes();
    let mut paras = Vec::new();
    let mut start = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'\n' {
            let nl_len: u8 = if idx > start && bytes[idx - 1] == b'\r' {
                2
            } else {
                1
            };
            let end = idx + 1;
            let raw = &text[start..end];
            paras.push((raw.to_string(), make_meta(raw, nl_len)));
            idx = end;
            start = end;
        } else {
            idx += 1;
        }
    }
    if start < text.len()
        || paras.is_empty()
        || (document_end && matches!(bytes.last(), Some(b'\n')))
    {
        let raw = &text[start..];
        paras.push((raw.to_string(), make_meta(raw, 0)));
    }
    paras
}

#[derive(Debug, Clone)]
struct LeafNode {
    text: String,
    metas: Vec<ParaMeta>,
    summary: TreeSummary,
}

impl LeafNode {
    fn from_paras(paras: Vec<(String, ParaMeta)>) -> Self {
        let mut text = String::new();
        let mut metas = Vec::with_capacity(paras.len());
        for (raw, meta) in paras {
            text.push_str(&raw);
            metas.push(meta);
        }
        let summary = TreeSummary::from_metas(&metas);
        Self {
            text,
            metas,
            summary,
        }
    }

    fn para_start(&self, para_idx_in_leaf: usize) -> usize {
        self.metas[..para_idx_in_leaf]
            .iter()
            .map(|m| m.byte_len as usize)
            .sum()
    }
}

#[derive(Debug, Clone)]
struct InternalNode {
    children: Vec<Arc<TreeNode>>,
    summary: TreeSummary,
}

#[derive(Debug, Clone)]
enum TreeNode {
    Leaf(LeafNode),
    Internal(InternalNode),
}

impl TreeNode {
    fn summary(&self) -> &TreeSummary {
        match self {
            TreeNode::Leaf(leaf) => &leaf.summary,
            TreeNode::Internal(node) => &node.summary,
        }
    }

    fn leaf(text_paras: Vec<(String, ParaMeta)>) -> Arc<TreeNode> {
        Arc::new(TreeNode::Leaf(LeafNode::from_paras(text_paras)))
    }

    fn internal(children: Vec<Arc<TreeNode>>) -> Arc<TreeNode> {
        let summary = TreeSummary::from_children(&children);
        Arc::new(TreeNode::Internal(InternalNode { children, summary }))
    }
}

fn pack_paras(paras: Vec<(String, ParaMeta)>) -> Vec<Arc<TreeNode>> {
    let mut leaves: Vec<Arc<TreeNode>> = Vec::new();
    let mut cur: Vec<(String, ParaMeta)> = Vec::new();
    let mut cur_bytes = 0usize;
    for para in paras {
        let para_bytes = para.0.len();
        if !cur.is_empty()
            && (cur.len() >= LEAF_MAX_PARAS || cur_bytes + para_bytes > LEAF_MAX_BYTES)
        {
            leaves.push(TreeNode::leaf(std::mem::take(&mut cur)));
            cur_bytes = 0;
        }
        cur_bytes += para_bytes;
        cur.push(para);
    }
    if !cur.is_empty() {
        leaves.push(TreeNode::leaf(cur));
    }
    leaves
}

/// Groups `nodes` into internal nodes of at most [`INTERNAL_MAX_CHILDREN`]
/// children, balanced in size. Returns one level of replacement nodes.
fn wrap_children(nodes: Vec<Arc<TreeNode>>) -> Vec<Arc<TreeNode>> {
    if nodes.len() <= INTERNAL_MAX_CHILDREN {
        return vec![TreeNode::internal(nodes)];
    }
    let groups = nodes.len().div_ceil(INTERNAL_MAX_CHILDREN);
    let base = nodes.len() / groups;
    let extra = nodes.len() % groups;
    let mut out = Vec::with_capacity(groups);
    let mut iter = nodes.into_iter();
    for g in 0..groups {
        let size = base + usize::from(g < extra);
        let chunk: Vec<Arc<TreeNode>> = iter.by_ref().take(size).collect();
        out.push(TreeNode::internal(chunk));
    }
    out
}

fn build_root(mut nodes: Vec<Arc<TreeNode>>) -> Arc<TreeNode> {
    if nodes.is_empty() {
        return TreeNode::leaf(vec![(String::new(), make_meta("", 0))]);
    }
    while nodes.len() > 1 {
        nodes = wrap_children(nodes);
    }
    let mut root = nodes.into_iter().next().unwrap();
    while let TreeNode::Internal(node) = &*root {
        if node.children.len() == 1 {
            root = node.children[0].clone();
        } else {
            break;
        }
    }
    root
}

/// Replaces paragraphs `[first, last]` inside `node` (whose first paragraph
/// index is `base`) with `new_paras`, path-copying only the affected spine.
/// Returns replacement nodes at the same level as `node` (possibly empty).
fn replace_in_node(
    node: &Arc<TreeNode>,
    base: usize,
    first: usize,
    last: usize,
    new_paras: Vec<(String, ParaMeta)>,
) -> Vec<Arc<TreeNode>> {
    match &**node {
        TreeNode::Leaf(leaf) => {
            let local_first = first - base;
            let local_last = last - base;
            let mut seq: Vec<(String, ParaMeta)> = Vec::new();
            for (i, meta) in leaf.metas.iter().enumerate() {
                let start = leaf.para_start(i);
                let raw = &leaf.text[start..start + meta.byte_len as usize];
                if i < local_first || i > local_last {
                    seq.push((raw.to_string(), *meta));
                }
                if i + 1 == local_first {
                    seq.extend(new_paras.iter().cloned());
                }
            }
            if local_first == 0 {
                let mut with_new: Vec<(String, ParaMeta)> = new_paras.clone();
                with_new.extend(seq);
                seq = with_new;
            }
            if seq.is_empty() {
                return Vec::new();
            }
            pack_paras(seq)
        }
        TreeNode::Internal(internal) => {
            // Child paragraph bases.
            let mut child_bases: Vec<usize> = Vec::with_capacity(internal.children.len());
            let mut acc = base;
            for child in &internal.children {
                child_bases.push(acc);
                acc += child.summary().para_count;
            }
            let child_containing = |para_idx: usize| -> usize {
                for (i, child) in internal.children.iter().enumerate() {
                    let cbase = child_bases[i];
                    if para_idx < cbase + child.summary().para_count {
                        return i;
                    }
                }
                internal.children.len() - 1
            };
            let first_child = child_containing(first);
            let last_child = child_containing(last);

            let mut assembled: Vec<Arc<TreeNode>> = Vec::new();
            for (i, child) in internal.children.iter().enumerate() {
                let cbase = child_bases[i];
                if i < first_child || i > last_child {
                    assembled.push(child.clone());
                    continue;
                }
                if i > first_child && i < last_child {
                    // Whole child deleted; drop it without descending.
                    continue;
                }
                let child_last_para = cbase + child.summary().para_count - 1;
                let (cfirst, clast, cnew) = if i == first_child && i == last_child {
                    (first, last, new_paras.clone())
                } else if i == first_child {
                    (first, child_last_para, new_paras.clone())
                } else {
                    (cbase, last, Vec::new())
                };
                assembled.extend(replace_in_node(child, cbase, cfirst, clast, cnew));
            }
            if assembled.is_empty() {
                return Vec::new();
            }
            // Merge adjacent tiny leaves / flatten underfull internals.
            let assembled = normalize_children(assembled);
            wrap_children(assembled)
        }
    }
}

/// Coalesces adjacent small leaves and flattens underfull internal nodes
/// into their parent list (irregular height is fine for summary-guided
/// traversal and keeps the tree from accumulating near-empty nodes).
fn normalize_children(children: Vec<Arc<TreeNode>>) -> Vec<Arc<TreeNode>> {
    let mut flat: Vec<Arc<TreeNode>> = Vec::with_capacity(children.len());
    for child in children {
        match &*child {
            TreeNode::Internal(inner)
                if inner.children.len() < INTERNAL_MIN_CHILDREN
                    && matches!(&*inner.children[0], TreeNode::Leaf(_)) =>
            {
                flat.extend(inner.children.iter().cloned());
            }
            _ => flat.push(child),
        }
    }
    let mut out: Vec<Arc<TreeNode>> = Vec::with_capacity(flat.len());
    for node in flat {
        let merged_paras = match (out.last(), &*node) {
            (Some(prev_arc), TreeNode::Leaf(next)) => match &**prev_arc {
                TreeNode::Leaf(prev) => {
                    let prev_count = prev.metas.len();
                    let combined_paras = prev_count + next.metas.len();
                    let combined_bytes = prev.summary.bytes + next.summary.bytes;
                    if (prev_count < LEAF_MIN_PARAS || next.metas.len() < LEAF_MIN_PARAS)
                        && combined_paras <= LEAF_MAX_PARAS
                        && combined_bytes <= LEAF_MAX_BYTES
                    {
                        let mut paras: Vec<(String, ParaMeta)> = Vec::with_capacity(combined_paras);
                        for (i, meta) in prev.metas.iter().enumerate() {
                            let s = prev.para_start(i);
                            paras.push((
                                prev.text[s..s + meta.byte_len as usize].to_string(),
                                *meta,
                            ));
                        }
                        for (i, meta) in next.metas.iter().enumerate() {
                            let s = next.para_start(i);
                            paras.push((
                                next.text[s..s + meta.byte_len as usize].to_string(),
                                *meta,
                            ));
                        }
                        Some(paras)
                    } else {
                        None
                    }
                }
                TreeNode::Internal(_) => None,
            },
            _ => None,
        };
        if let Some(paras) = merged_paras {
            if let Some(last) = out.last_mut() {
                *last = TreeNode::leaf(paras);
            }
            continue;
        }
        out.push(node);
    }
    out
}

fn find_para_idx_at(node: &TreeNode, byte: usize) -> usize {
    match node {
        TreeNode::Leaf(leaf) => {
            let mut acc = 0usize;
            for (i, meta) in leaf.metas.iter().enumerate() {
                let end = acc + meta.byte_len as usize;
                if byte < end {
                    return i;
                }
                acc = end;
            }
            leaf.metas.len().saturating_sub(1)
        }
        TreeNode::Internal(internal) => {
            let mut acc_bytes = 0usize;
            let mut acc_paras = 0usize;
            for child in &internal.children {
                let child_bytes = child.summary().bytes;
                if byte < acc_bytes + child_bytes {
                    return acc_paras + find_para_idx_at(child, byte - acc_bytes);
                }
                acc_bytes += child_bytes;
                acc_paras += child.summary().para_count;
            }
            acc_paras.saturating_sub(1)
        }
    }
}

fn find_para_meta(
    node: &TreeNode,
    para_idx: usize,
    base_para: usize,
    base_byte: usize,
) -> (usize, ParaMeta) {
    match node {
        TreeNode::Leaf(leaf) => {
            let local = para_idx - base_para;
            let start = base_byte + leaf.para_start(local);
            (start, leaf.metas[local])
        }
        TreeNode::Internal(internal) => {
            let mut bp = base_para;
            let mut bb = base_byte;
            for child in &internal.children {
                let count = child.summary().para_count;
                if para_idx < bp + count {
                    return find_para_meta(child, para_idx, bp, bb);
                }
                bp += count;
                bb += child.summary().bytes;
            }
            unreachable!("paragraph index out of range")
        }
    }
}

/// Locates the leaf containing `byte` (or the last leaf when `byte == len`).
fn leaf_containing(node: &TreeNode, byte: usize) -> (usize, &LeafNode) {
    match node {
        leaf @ TreeNode::Leaf(_) => {
            let TreeNode::Leaf(leaf) = leaf else {
                unreachable!()
            };
            (0, leaf)
        }
        TreeNode::Internal(internal) => {
            let mut acc = 0usize;
            for child in &internal.children {
                let child_bytes = child.summary().bytes;
                if byte < acc + child_bytes {
                    let (start, leaf) = leaf_containing(child, byte - acc);
                    return (acc + start, leaf);
                }
                acc += child_bytes;
            }
            let last = internal.children.last().unwrap();
            let last_start = acc - last.summary().bytes;
            let (inner_start, leaf) = leaf_containing(last, last.summary().bytes);
            (last_start + inner_start, leaf)
        }
    }
}

fn write_snapshot_node<W: io::Write>(node: &TreeNode, writer: &mut W) -> io::Result<()> {
    match node {
        TreeNode::Leaf(leaf) => writer.write_all(leaf.text.as_bytes()),
        TreeNode::Internal(internal) => {
            for child in &internal.children {
                write_snapshot_node(child, writer)?;
            }
            Ok(())
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParagraphTree {
    root: Arc<TreeNode>,
}

impl ParagraphTree {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        let paras = split_span(s, true);
        let leaves = pack_paras(paras);
        Self {
            root: build_root(leaves),
        }
    }

    pub fn summary(&self) -> TreeSummary {
        *self.root.summary()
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

    pub fn paragraph_body(&self, para_idx: usize) -> &str {
        let (start, meta) = self.paragraph_meta(para_idx);
        let body_len = meta.byte_len as usize - meta.nl_len as usize;
        match self.slice_cow(start..start + body_len) {
            Cow::Borrowed(s) => s,
            Cow::Owned(_) => unreachable!("a paragraph body never crosses a leaf boundary"),
        }
    }

    pub fn paragraph_meta(&self, para_idx: usize) -> (usize, ParaMeta) {
        assert!(
            para_idx < self.para_count(),
            "paragraph index {para_idx} out of range"
        );
        find_para_meta(&self.root, para_idx, 0, 0)
    }

    /// Index of the paragraph containing `byte` (`byte == len` maps to the last).
    pub(crate) fn para_idx_at_byte(&self, byte: usize) -> usize {
        find_para_idx_at(&self.root, byte.min(self.byte_len()))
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
        let document_end = last_para + 1 == self.para_count();

        let mut new_span = String::with_capacity(
            (start - old_span_start) + replacement.len() + (old_span_end - end),
        );
        new_span.push_str(&self.slice_cow(old_span_start..start));
        new_span.push_str(replacement);
        new_span.push_str(&self.slice_cow(end..old_span_end));

        let new_paras = split_span(&new_span, document_end);
        let nodes = replace_in_node(&self.root, 0, first_para, last_para, new_paras);
        self.root = build_root(nodes);
    }

    pub fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            root: Arc::clone(&self.root),
        }
    }
}

/// O(1) copy-on-write snapshot sharing the tree's nodes.
#[derive(Debug, Clone)]
pub struct DocumentSnapshot {
    root: Arc<TreeNode>,
}

impl DocumentSnapshot {
    pub fn byte_len(&self) -> usize {
        self.root.summary().bytes
    }

    pub fn summary(&self) -> TreeSummary {
        *self.root.summary()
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

    pub fn write_to<W: io::Write>(&self, writer: &mut W) -> io::Result<()> {
        write_snapshot_node(&self.root, writer)
    }

    pub fn chunks(&self) -> SnapshotChunks<'_> {
        SnapshotChunks {
            stack: vec![&self.root],
        }
    }

    pub fn first_title_preview(&self, file_name: &str) -> String {
        // Scan only leading paragraphs until the first non-blank title line.
        for chunk in self.chunks() {
            for line in chunk.lines() {
                let candidate = line.trim_start_matches(['#', ' ', '\t', '\u{3000}']).trim();
                if !candidate.is_empty() {
                    return truncate_title(candidate);
                }
            }
        }
        let base = file_name
            .strip_suffix(".md")
            .or_else(|| file_name.strip_suffix(".txt"))
            .unwrap_or(file_name);
        truncate_title(base)
    }
}

fn truncate_title(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= TITLE_MAX_CHARS {
        s.to_string()
    } else {
        let mut out: String = chars[..TITLE_MAX_CHARS - 1].iter().collect();
        out.push('…');
        out
    }
}

pub struct SnapshotChunks<'a> {
    stack: Vec<&'a TreeNode>,
}

impl<'a> Iterator for SnapshotChunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(node) = self.stack.pop() {
            match node {
                TreeNode::Leaf(leaf) => return Some(&leaf.text),
                TreeNode::Internal(internal) => {
                    for child in internal.children.iter().rev() {
                        self.stack.push(child);
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::cjk_rules::measure_text;

    fn heading_of(body: &str) -> u8 {
        heading_level_of(body)
    }

    fn assert_tree_matches(tree: &ParagraphTree, reference: &str) {
        assert_eq!(tree.to_string_full(), reference);
        assert_eq!(tree.text_metrics(), measure_text(reference));
        assert_eq!(tree.byte_len(), reference.len());
        assert_eq!(
            tree.para_count(),
            reference.bytes().filter(|&b| b == b'\n').count() + 1,
            "para_count must be LF count + 1: ref={reference:?}"
        );
        // Independently recount headings by splitting on '\n' only.
        let mut headings = 0usize;
        for raw in reference.split_inclusive('\n') {
            let body = raw
                .strip_suffix("\r\n")
                .unwrap_or(raw.strip_suffix('\n').unwrap_or(raw));
            if heading_of(body) > 0 {
                headings += 1;
            }
        }
        if reference.is_empty() || reference.ends_with('\n') {
            // terminal empty paragraph has no heading
        }
        assert_eq!(tree.summary().heading_count, headings, "ref={reference:?}");
        // Per-paragraph hash + body consistency.
        let mut offset = 0usize;
        for idx in 0..tree.para_count() {
            let (start, meta) = tree.paragraph_meta(idx);
            if idx + 1 < tree.para_count() {
                assert!(meta.nl_len >= 1, "non-final para {idx} must end with LF");
            }
            assert_eq!(start, offset, "para {idx}");
            let body = tree.paragraph_body(idx);
            assert_eq!(body.len() + meta.nl_len as usize, meta.byte_len as usize);
            assert_eq!(meta.content_hash, fnv1a64(body.as_bytes()), "para {idx}");
            offset += meta.byte_len as usize;
        }
        assert_eq!(offset, reference.len());
    }

    #[test]
    fn empty_single_trailing_lone_cr_and_crlf_cases() {
        for text in [
            "",
            "a",
            "a\n",
            "a\n\n",
            "\n",
            "\n\n",
            "\r\n",
            "a\r\nb\r\n",
            "a\rb",
            "a\rb\nc\r",
            "\r",
            "# Title\nbody\n## Sub\n####### not heading\n#no-space\n",
            "###### six\n#\n",
        ] {
            let tree = ParagraphTree::from_str(text);
            assert_tree_matches(&tree, text);
        }
        let tree = ParagraphTree::from_str("");
        assert_eq!(tree.para_count(), 1);
        let tree = ParagraphTree::from_str("a\n");
        assert_eq!(tree.para_count(), 2);
        let tree = ParagraphTree::from_str("# T\nx");
        assert_eq!(tree.summary().heading_count, 1);
    }

    #[test]
    fn many_paragraphs_and_oversized_single_paragraph() {
        let mut text = String::new();
        for i in 0..600 {
            text.push_str(&format!("para {i} あいうえお\n"));
        }
        let tree = ParagraphTree::from_str(&text);
        assert_tree_matches(&tree, &text);
        assert!(tree.as_contiguous_str().is_none());

        let big = "あ".repeat(20_000);
        let tree = ParagraphTree::from_str(&big);
        assert_tree_matches(&tree, &big);
        assert_eq!(tree.para_count(), 1);
    }

    #[test]
    fn slice_cow_borrows_within_single_leaf() {
        let tree = ParagraphTree::from_str("あいうえお\nかきくけこ");
        match tree.slice_cow(0.."あい".len()) {
            Cow::Borrowed(s) => assert_eq!(s, "あい"),
            Cow::Owned(_) => panic!("single-leaf slice must borrow"),
        }
        let big = (0..600).map(|i| format!("行{i}\n")).collect::<String>();
        let tree = ParagraphTree::from_str(&big);
        let mut start = big.len() / 2;
        while !big.is_char_boundary(start) {
            start += 1;
        }
        let mut end = start + 3;
        while !big.is_char_boundary(end) {
            end += 1;
        }
        let range = start..end;
        assert_eq!(tree.slice_cow(range.clone()).as_ref(), &big[range]);
    }

    #[test]
    fn scripted_edits_match_reference_string() {
        let mut reference = String::new();
        let dakuten = "\u{3099}";
        let ivs = "\u{E0100}";
        let zwj = "\u{200D}";
        for i in 0..120 {
            match i % 4 {
                0 => reference.push_str(&format!("# 見出し{i}\n")),
                1 => reference.push_str(&format!("本文{i} か{dakuten} 葛{ivs}\r\n")),
                2 => reference.push_str(&format!("孤立CR{i}\r本文\n")),
                _ => reference.push_str(&format!("🇯🇵絵文字{i}👨{zwj}👩\n")),
            }
        }
        let mut tree = ParagraphTree::from_str(&reference);
        assert_tree_matches(&tree, &reference);

        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        let replacements = ["挿入", "\n", "\r\n", "", "X", "🇯🇵", "\r", "段落\n追加\n"];
        for step in 0..220 {
            let boundaries: Vec<usize> = reference
                .char_indices()
                .map(|(i, _)| i)
                .chain([reference.len()])
                .collect();
            let a = boundaries[next() % boundaries.len()];
            let b = boundaries[next() % boundaries.len()];
            let (start, end) = if a <= b { (a, b) } else { (b, a) };
            let replacement = replacements[step % replacements.len()];
            reference.replace_range(start..end, replacement);
            tree.replace_byte_range(start, end, replacement);
            assert_tree_matches(&tree, &reference);
            // Slice from a leaf-local range must equal the reference slice.
            if !reference.is_empty() {
                let boundaries: Vec<usize> = reference
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([reference.len()])
                    .collect();
                let s = boundaries[next() % boundaries.len()];
                let e = boundaries[next() % boundaries.len()];
                let (s, e) = if s <= e { (s, e) } else { (e, s) };
                assert_eq!(
                    tree.slice_cow(s..e).as_ref(),
                    &reference[s..e],
                    "step {step}"
                );
            }
        }
    }

    #[test]
    fn targeted_boundary_edits() {
        let cases: &[(&str, usize, usize, &str)] = &[
            ("a\r\nb", 2, 2, "X"),  // between \r and \n
            ("a\r\nb", 2, 3, ""),   // delete \n after \r
            ("a\r\nb", 1, 2, ""),   // delete \r
            ("a\rb", 2, 2, "\n"),   // lone \r + inserted \n
            ("ab", 1, 1, "\r\n"),   // insert crlf mid-paragraph
            ("a\nb", 0, 2, ""),     // delete first paragraph incl \n
            ("a\nb", 2, 2, "c\n"),  // insert at second paragraph start
            ("a\n", 2, 2, "b"),     // append after trailing newline
            ("a\nb\n", 0, 4, ""),   // delete everything
            ("", 0, 0, "x\r\ny"),   // insert into empty doc
            ("x\r\ny", 0, 4, "\n"), // replace all with single newline
        ];
        for &(initial, start, end, replacement) in cases {
            let mut reference = initial.to_string();
            let mut tree = ParagraphTree::from_str(initial);
            reference.replace_range(start..end, replacement);
            tree.replace_byte_range(start, end, replacement);
            assert_tree_matches(&tree, &reference);
        }
    }

    #[test]
    fn editing_second_last_line_of_lf_terminated_doc_keeps_two_paragraphs() {
        // Regression: the terminal empty paragraph shares its byte-end with
        // the previous paragraph; document-end detection must key off the
        // paragraph index, or every keystroke synthesizes another empty para.
        let mut tree = ParagraphTree::from_str("a\n");
        let mut reference = String::from("a\n");
        for _ in 0..5 {
            tree.replace_byte_range(0, 0, "x");
            reference.insert_str(0, "x");
            assert_eq!(tree.para_count(), 2);
            assert_tree_matches(&tree, &reference);
        }
        tree.replace_byte_range(5, 6, "b"); // rewrite the 'a' itself
        reference.replace_range(5..6, "b");
        assert_eq!(tree.para_count(), 2);
        assert_tree_matches(&tree, &reference);
    }

    #[test]
    fn leaf_containing_at_eof_in_tall_tree_reports_last_leaf_start() {
        let text = (0..3_000).map(|i| format!("行{i}\n")).collect::<String>();
        let tree = ParagraphTree::from_str(&text);
        // Height >= 3: root -> internal -> leaf (more than 32 leaves).
        let TreeNode::Internal(root) = &*tree.root else {
            panic!("expected internal root");
        };
        assert!(matches!(&*root.children[0], TreeNode::Internal(_)));
        let (leaf_start, leaf_text) = tree.leaf_containing(tree.byte_len());
        assert_eq!(leaf_start + leaf_text.len(), tree.byte_len());
        assert_tree_matches(&tree, &text);
    }

    #[test]
    fn replace_byte_range_snaps_mid_char_offsets_without_duplicating() {
        let mut tree = ParagraphTree::from_str("あいう");
        // Both offsets land inside 'あ' (bytes 0..3) and floor to 0.
        tree.replace_byte_range(1, 2, "X");
        assert_tree_matches(&tree, "Xあいう");
    }

    #[test]
    fn snapshot_is_cow_isolated_and_streams() {
        let mut tree = ParagraphTree::from_str("第一段\n第二段\r\n第三段");
        let snap = tree.snapshot();
        tree.replace_byte_range(0, 3, "置換");
        assert_eq!(tree.to_string_full(), "置換一段\n第二段\r\n第三段");
        let mut bytes = Vec::new();
        snap.write_to(&mut bytes).unwrap();
        assert_eq!(bytes, "第一段\n第二段\r\n第三段".as_bytes());
        assert_eq!(snap.byte_len(), "第一段\n第二段\r\n第三段".len());
        let joined: String = snap.chunks().collect();
        assert_eq!(joined, "第一段\n第二段\r\n第三段");

        let big = (0..500).map(|i| format!("行{i}\n")).collect::<String>();
        let mut tree = ParagraphTree::from_str(&big);
        let snap = tree.snapshot();
        tree.replace_byte_range(0, 0, "先頭\n");
        tree.replace_byte_range(tree.byte_len(), tree.byte_len(), "末尾");
        let mut bytes = Vec::new();
        snap.write_to(&mut bytes).unwrap();
        assert_eq!(bytes, big.as_bytes());
    }

    #[test]
    fn first_title_preview_skips_blank_leading_paragraphs() {
        let tree = ParagraphTree::from_str("\n\n  # 初めの題\n本文");
        assert_eq!(tree.snapshot().first_title_preview("doc.txt"), "初めの題");
        let tree = ParagraphTree::from_str("");
        assert_eq!(tree.snapshot().first_title_preview("doc.txt"), "doc");
        let tree = ParagraphTree::from_str("   \n\t\n二行目タイトルです");
        assert_eq!(
            tree.snapshot().first_title_preview("doc.md"),
            "二行目タイトルです"
        );
    }

    #[test]
    fn snapshot_is_send_and_sync_for_background_worker() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DocumentSnapshot>();
        assert_send_sync::<ParagraphTree>();
    }

    #[test]
    fn delete_all_shrinks_back_to_single_leaf() {
        let mut text = String::new();
        for i in 0..500 {
            text.push_str(&format!("行{i}\n"));
        }
        let mut tree = ParagraphTree::from_str(&text);
        assert!(tree.as_contiguous_str().is_none());
        let len = tree.byte_len();
        tree.replace_byte_range(0, len, "");
        assert_eq!(tree.byte_len(), 0);
        assert_eq!(tree.para_count(), 1);
        assert_eq!(tree.as_contiguous_str(), Some(""));
    }
}
