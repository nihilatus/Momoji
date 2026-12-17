//! Copy-on-write packed-leaf B-tree over `\n`-separated paragraphs.
//!
//! The tree splits paragraphs only at `\n` (`nl_len` 0/1/2 for final/`\n`/`\r\n`),
//! so no grapheme cluster ever spans a leaf boundary (UAX #29 GB3/GB4/GB5) and
//! per-paragraph [`crate::writer::cjk_rules::measure_single_paragraph`] metrics
//! sum exactly to [`crate::writer::cjk_rules::measure_text`] of the full text.
//! Leaves pack many paragraphs into one contiguous `String`; updates path-copy
//! only the spine from the root to affected leaves, making snapshots O(1).

mod snapshot_diff;
pub(crate) mod stream;
mod tree;

#[cfg(test)]
mod tests;

pub(crate) use snapshot_diff::{ByteReplaceOp, SnapshotDiff};
pub(crate) use stream::{hash_normalized_reader, stream_normalized_paragraphs};

use crate::writer::cjk_rules::{detect_heading_level, measure_single_paragraph};
use std::io;
use std::sync::Arc;

pub(crate) const LEAF_MAX_PARAS: usize = 64;
pub(crate) const LEAF_MIN_PARAS: usize = 16;
pub(crate) const LEAF_MAX_BYTES: usize = 8192;
pub(crate) const INTERNAL_MAX_CHILDREN: usize = 32;
pub(crate) const INTERNAL_MIN_CHILDREN: usize = 8;

const TITLE_MAX_CHARS: usize = 15;
/// Outline entry titles keep up to this many characters before the
/// ellipsis truncation; the panel renderer additionally clips by
/// measured pixel width, so wide screens show long chapter titles
/// in full instead of the 15-char draft-preview limit.
pub(crate) const OUTLINE_TITLE_MAX_CHARS: usize = 64;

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
    pub doc_hash_hi: u64,
}

/// 128-bit order-sensitive whole-document hash, maintained through the
/// B-tree summaries in O(log P) per edit and readable in O(1). The
/// value depends only on the paragraph sequence — never on leaf
/// packing or tree height — and matches a streaming computation over
/// the normalized file bytes exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DocHash {
    pub lo: u64,
    pub hi: u64,
}

const HASH_BASE_1: u64 = 0x9e37_79b9_7f4a_7c15;
const HASH_BASE_2: u64 = 0xbf58_476d_1ce4_e5b9;

/// Associative polynomial rolling-hash monoid over the paragraph
/// sequence. `combine` is the standard monoid multiplication for
/// concatenated sequences, so any grouping (leaf splits, internal
/// fan-out, streaming accumulation) yields the identical result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HashMonoid {
    h1: u64,
    p1: u64,
    h2: u64,
    p2: u64,
}

impl HashMonoid {
    const IDENTITY: Self = Self {
        h1: 0,
        p1: 1,
        h2: 0,
        p2: 1,
    };

    fn combine(left: Self, right: Self) -> Self {
        Self {
            h1: left.h1.wrapping_mul(right.p1).wrapping_add(right.h1),
            p1: left.p1.wrapping_mul(right.p1),
            h2: left.h2.wrapping_mul(right.p2).wrapping_add(right.h2),
            p2: left.p2.wrapping_mul(right.p2),
        }
    }

    fn to_doc_hash(self) -> DocHash {
        DocHash {
            lo: self.h1,
            hi: self.h2,
        }
    }
}

impl Default for HashMonoid {
    fn default() -> Self {
        Self::IDENTITY
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Monoid atom for one paragraph. The empty final paragraph is the
/// identity so `doc_hash` of an empty document is `{0, 0}`; every
/// other paragraph mixes both content hashes with its byte length and
/// line-terminator length via splitmix64.
fn para_hash_monoid(content_hash: u64, doc_hash_hi: u64, byte_len: u32, nl_len: u8) -> HashMonoid {
    if byte_len == 0 && nl_len == 0 {
        return HashMonoid::IDENTITY;
    }
    let len_mix = splitmix64(
        u64::from(byte_len).wrapping_add(u64::from(nl_len).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
    );
    HashMonoid {
        h1: splitmix64(content_hash ^ len_mix),
        p1: HASH_BASE_1.wrapping_pow(byte_len),
        h2: splitmix64(doc_hash_hi ^ len_mix.rotate_left(32) ^ 0xa076_1d64_78bd_642f),
        p2: HASH_BASE_2.wrapping_pow(byte_len),
    }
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
    doc_hash_monoid: HashMonoid,
}

impl TreeSummary {
    pub fn doc_hash(&self) -> DocHash {
        self.doc_hash_monoid.to_doc_hash()
    }

    fn add_meta(&mut self, meta: &ParaMeta) {
        // Strict left-to-right monoid accumulation (tree-shape independent).
        let atom = para_hash_monoid(
            meta.content_hash,
            meta.doc_hash_hi,
            meta.byte_len,
            meta.nl_len,
        );
        self.doc_hash_monoid = HashMonoid::combine(self.doc_hash_monoid, atom);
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
        self.doc_hash_monoid = HashMonoid::combine(self.doc_hash_monoid, other.doc_hash_monoid);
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

/// Second independent 64-bit FNV-1a-style hash for the high half of
/// [`DocHash`]: different offset basis and multiplier from
/// [`fnv1a64`] so a collision in one stream does not imply one in the
/// other.
fn fnv1a64_hi(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    hash
}

/// One Markdown heading of the document, as collected by
/// [`ParagraphTree::collect_outline`] (Phase 4B outline mode).
///
/// `para_idx` indexes the `\n`-separated paragraphs of the
/// [`ParagraphTree`] only; callers bridging into layout caches must go
/// through `start_byte` (the paragraph's byte offset), never through
/// `para_idx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    /// Paragraph index (`ParagraphTree` space) of the heading paragraph.
    pub para_idx: usize,
    /// Byte offset of the heading paragraph start.
    pub start_byte: usize,
    /// Heading level (`1..=6`) per [`detect_heading_level`].
    pub level: u8,
    /// Heading text with the leading `#` run and following blanks
    /// removed, truncated; `"（無題）"` for a bare `#` heading.
    pub title: String,
    /// Exclusive paragraph index where this section ends: the next
    /// heading whose level is `<= level`, or the paragraph count.
    /// The whole section (including sub-headings) is
    /// `para_idx..section_end_para`.
    pub section_end_para: usize,
    /// Visible grapheme count of the whole section.
    pub section_chars: usize,
    /// Genkō-yōshi cells of the whole section.
    pub section_genko_cells: usize,
}

/// Accumulates the summary of paragraphs `start..end` (at `base`..)
/// pruning fully-covered subtrees via their stored summaries.
fn summary_range_collect(
    node: &TreeNode,
    base: usize,
    start: usize,
    end: usize,
    out: &mut TreeSummary,
) {
    let count = node.summary().para_count;
    if count == 0 || end <= base || start >= base + count {
        return;
    }
    if start <= base && base + count <= end {
        out.add_summary(node.summary());
        return;
    }
    match node {
        TreeNode::Leaf(leaf) => {
            let lo = start.saturating_sub(base);
            let hi = (end - base).min(leaf.metas.len());
            for meta in &leaf.metas[lo..hi] {
                out.add_meta(meta);
            }
        }
        TreeNode::Internal(internal) => {
            let mut acc = base;
            for child in &internal.children {
                summary_range_collect(child, acc, start, end, out);
                acc += child.summary().para_count;
            }
        }
    }
}

/// Collects `(para_idx, start_byte, level, title)` for every heading,
/// pruning subtrees whose stored summary reports no headings at all.
fn collect_headings(
    node: &TreeNode,
    base_para: usize,
    base_byte: usize,
    out: &mut Vec<(usize, usize, u8, String)>,
) {
    if node.summary().heading_count == 0 {
        return;
    }
    match node {
        TreeNode::Leaf(leaf) => {
            let mut byte = base_byte;
            for (i, meta) in leaf.metas.iter().enumerate() {
                let body_len = meta.byte_len as usize - meta.nl_len as usize;
                if meta.heading_level > 0 {
                    let local = byte - base_byte;
                    let body = &leaf.text[local..local + body_len];
                    out.push((
                        base_para + i,
                        byte,
                        meta.heading_level,
                        outline_title(body, meta.heading_level),
                    ));
                }
                byte += meta.byte_len as usize;
            }
        }
        TreeNode::Internal(internal) => {
            let mut bp = base_para;
            let mut bb = base_byte;
            for child in &internal.children {
                collect_headings(child, bp, bb, out);
                bp += child.summary().para_count;
                bb += child.summary().bytes;
            }
        }
    }
}

fn outline_title(body: &str, level: u8) -> String {
    // The leading '#' run is `level` ASCII bytes.
    let rest = &body[level as usize..];
    let title = rest.trim_start_matches([' ', '\t', '\u{3000}']).trim_end();
    if title.is_empty() {
        "（無題）".to_string()
    } else {
        truncate_title_to(title, OUTLINE_TITLE_MAX_CHARS)
    }
}

fn make_meta(raw_para: &str, nl_len: u8) -> ParaMeta {
    let body_len = raw_para.len() - nl_len as usize;
    let body = &raw_para[..body_len];
    let m = measure_single_paragraph(raw_para, nl_len);
    ParaMeta {
        byte_len: u32::try_from(raw_para.len()).expect("paragraph exceeds 32-bit length"),
        nl_len,
        heading_level: detect_heading_level(body),
        grapheme_count: u32::try_from(m.grapheme_count).unwrap_or(u32::MAX),
        visible_grapheme_count: u32::try_from(m.visible_grapheme_count).unwrap_or(u32::MAX),
        genko_cells: u32::try_from(m.genko_cells).unwrap_or(u32::MAX),
        genko_lines: u32::try_from(m.genko_lines).unwrap_or(u32::MAX),
        content_hash: fnv1a64(body.as_bytes()),
        doc_hash_hi: fnv1a64_hi(body.as_bytes()),
    }
}

/// Splits `text` at `\n` boundaries only. When `document_end` is true a
/// trailing empty final paragraph is synthesized if the text ends with `\n`
/// (or the span is empty), mirroring whole-document paragraph counting.
fn split_span(text: &str, document_end: bool) -> Vec<(&str, ParaMeta)> {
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
            paras.push((raw, make_meta(raw, nl_len)));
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
        paras.push((raw, make_meta(raw, 0)));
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
    fn from_paras(paras: &[(&str, ParaMeta)]) -> Self {
        let total_bytes: usize = paras.iter().map(|(raw, _)| raw.len()).sum();
        let mut text = String::with_capacity(total_bytes);
        let mut metas = Vec::with_capacity(paras.len());
        for &(raw, meta) in paras {
            text.push_str(raw);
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

    fn leaf(text_paras: &[(&str, ParaMeta)]) -> Arc<TreeNode> {
        Arc::new(TreeNode::Leaf(LeafNode::from_paras(text_paras)))
    }

    fn internal(children: Vec<Arc<TreeNode>>) -> Arc<TreeNode> {
        let summary = TreeSummary::from_children(&children);
        Arc::new(TreeNode::Internal(InternalNode { children, summary }))
    }
}

fn pack_paras(paras: &[(&str, ParaMeta)]) -> Vec<Arc<TreeNode>> {
    let mut leaves: Vec<Arc<TreeNode>> = Vec::new();
    let mut cur_start = 0usize;
    let mut cur_bytes = 0usize;
    for (idx, (raw, _)) in paras.iter().enumerate() {
        let para_bytes = raw.len();
        if idx > cur_start
            && (idx - cur_start >= LEAF_MAX_PARAS || cur_bytes + para_bytes > LEAF_MAX_BYTES)
        {
            leaves.push(TreeNode::leaf(&paras[cur_start..idx]));
            cur_start = idx;
            cur_bytes = 0;
        }
        cur_bytes += para_bytes;
    }
    if cur_start < paras.len() {
        leaves.push(TreeNode::leaf(&paras[cur_start..]));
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
        return TreeNode::leaf(&[("", make_meta("", 0))]);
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
    new_paras: &[(&str, ParaMeta)],
) -> Vec<Arc<TreeNode>> {
    match &**node {
        TreeNode::Leaf(leaf) => {
            let local_first = first - base;
            let local_last = last - base;
            // Collect borrowed slices (kept leaf paragraphs + the new
            // paragraphs) with an accumulating offset rather than copying
            // every untouched paragraph into its own `String` first;
            // `pack_paras` then copies each slice exactly once.
            let removed = local_last.saturating_sub(local_first) + 1;
            let mut seq: Vec<(&str, ParaMeta)> =
                Vec::with_capacity(leaf.metas.len().saturating_sub(removed) + new_paras.len());
            if local_first == 0 {
                seq.extend_from_slice(new_paras);
            }
            let mut offset = 0usize;
            for (i, meta) in leaf.metas.iter().enumerate() {
                let start = offset;
                offset += meta.byte_len as usize;
                if i < local_first || i > local_last {
                    seq.push((&leaf.text[start..offset], *meta));
                }
                if i + 1 == local_first {
                    seq.extend_from_slice(new_paras);
                }
            }
            if seq.is_empty() {
                return Vec::new();
            }
            pack_paras(&seq)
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
                let (cfirst, clast, cnew): (usize, usize, &[(&str, ParaMeta)]) =
                    if i == first_child && i == last_child {
                        (first, last, new_paras)
                    } else if i == first_child {
                        (first, child_last_para, new_paras)
                    } else {
                        (cbase, last, &[])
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
        // Merge by concatenating the two packed leaf strings directly
        // (single `with_capacity` allocation) instead of splitting both
        // leaves back into per-paragraph `String`s first.
        let merged_leaf = match (out.last(), &*node) {
            (Some(prev_arc), TreeNode::Leaf(next)) => match &**prev_arc {
                TreeNode::Leaf(prev) => {
                    let prev_count = prev.metas.len();
                    let combined_paras = prev_count + next.metas.len();
                    let combined_bytes = prev.summary.bytes + next.summary.bytes;
                    if (prev_count < LEAF_MIN_PARAS || next.metas.len() < LEAF_MIN_PARAS)
                        && combined_paras <= LEAF_MAX_PARAS
                        && combined_bytes <= LEAF_MAX_BYTES
                    {
                        let mut text = String::with_capacity(prev.text.len() + next.text.len());
                        text.push_str(&prev.text);
                        text.push_str(&next.text);
                        let mut metas = Vec::with_capacity(combined_paras);
                        metas.extend_from_slice(&prev.metas);
                        metas.extend_from_slice(&next.metas);
                        let mut summary = prev.summary;
                        summary.add_summary(&next.summary);
                        Some(LeafNode {
                            text,
                            metas,
                            summary,
                        })
                    } else {
                        None
                    }
                }
                TreeNode::Internal(_) => None,
            },
            _ => None,
        };
        if let Some(leaf) = merged_leaf {
            if let Some(last) = out.last_mut() {
                *last = Arc::new(TreeNode::Leaf(leaf));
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

fn tree_is_char_boundary(root: &TreeNode, byte: usize) -> bool {
    let len = root.summary().bytes;
    if byte > len {
        return false;
    }
    if byte == 0 || byte == len {
        return true;
    }
    let (leaf_start, leaf) = leaf_containing(root, byte);
    leaf.text.is_char_boundary(byte - leaf_start)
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

/// O(1) copy-on-write snapshot sharing the tree's nodes.
#[derive(Debug, Clone)]
pub struct DocumentSnapshot {
    root: Arc<TreeNode>,
}

fn truncate_title(s: &str) -> String {
    truncate_title_to(s, TITLE_MAX_CHARS)
}

fn truncate_title_to(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = chars[..max_chars - 1].iter().collect();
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
