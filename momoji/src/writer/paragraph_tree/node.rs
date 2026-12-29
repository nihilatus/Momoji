use super::hash::{make_meta, remeasure_meta, ParaMeta, TreeSummary};
use super::outline_title;
use crate::writer::cjk_rules::TextMetricsConfig;
use crate::writer::inline_text::InlineProjectionMode;
use std::io;
use std::sync::Arc;

pub(crate) const LEAF_MAX_PARAS: usize = 64;
pub(crate) const LEAF_MIN_PARAS: usize = 16;
pub(crate) const LEAF_MAX_BYTES: usize = 8192;
pub(crate) const INTERNAL_MAX_CHILDREN: usize = 32;
pub(crate) const INTERNAL_MIN_CHILDREN: usize = 8;

/// Accumulates the summary of paragraphs `start..end` (at `base`..)
/// pruning fully-covered subtrees via their stored summaries.
pub(super) fn summary_range_collect(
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
pub(super) fn collect_headings(
    node: &TreeNode,
    base_para: usize,
    base_byte: usize,
    projection_mode: InlineProjectionMode,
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
                        outline_title(body, meta.heading_level, projection_mode),
                    ));
                }
                byte += meta.byte_len as usize;
            }
        }
        TreeNode::Internal(internal) => {
            let mut bp = base_para;
            let mut bb = base_byte;
            for child in &internal.children {
                collect_headings(child, bp, bb, projection_mode, out);
                bp += child.summary().para_count;
                bb += child.summary().bytes;
            }
        }
    }
}

/// Splits `text` at `\n` boundaries only (strictly raw bytes, never via
/// `inline_text`). When `document_end` is true a trailing empty final
/// paragraph is synthesized if the text ends with `\n` (or the span is
/// empty), mirroring whole-document paragraph counting.
pub(super) fn split_span(
    text: &str,
    document_end: bool,
    config: TextMetricsConfig,
) -> Vec<(&str, ParaMeta)> {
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
            paras.push((raw, make_meta(raw, nl_len, config)));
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
        paras.push((raw, make_meta(raw, 0, config)));
    }
    paras
}

/// Rebuilds leaf metadata and subtree summaries for a new [`TextMetricsConfig`]
/// without reallocating a whole-document string.
pub(super) fn rebuild_node_metrics(node: &TreeNode, config: TextMetricsConfig) -> Arc<TreeNode> {
    match node {
        TreeNode::Leaf(leaf) => {
            let mut offset = 0usize;
            let mut metas = Vec::with_capacity(leaf.metas.len());
            for &meta in &leaf.metas {
                let end = offset + meta.byte_len as usize;
                let raw = &leaf.text[offset..end];
                metas.push(remeasure_meta(meta, raw, config));
                offset = end;
            }
            let summary = TreeSummary::from_metas(&metas);
            Arc::new(TreeNode::Leaf(LeafNode {
                text: leaf.text.clone(),
                metas,
                summary,
            }))
        }
        TreeNode::Internal(internal) => {
            let children: Vec<Arc<TreeNode>> = internal
                .children
                .iter()
                .map(|child| rebuild_node_metrics(child, config))
                .collect();
            TreeNode::internal(children)
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct LeafNode {
    pub(super) text: String,
    pub(super) metas: Vec<ParaMeta>,
    pub(super) summary: TreeSummary,
}

impl LeafNode {
    pub(super) fn from_paras(paras: &[(&str, ParaMeta)]) -> Self {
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

    pub(super) fn para_start(&self, para_idx_in_leaf: usize) -> usize {
        self.metas[..para_idx_in_leaf]
            .iter()
            .map(|m| m.byte_len as usize)
            .sum()
    }
}

#[derive(Debug, Clone)]
pub(super) struct InternalNode {
    pub(super) children: Vec<Arc<TreeNode>>,
    pub(super) summary: TreeSummary,
}

#[derive(Debug, Clone)]
pub(super) enum TreeNode {
    Leaf(LeafNode),
    Internal(InternalNode),
}

impl TreeNode {
    pub(super) fn summary(&self) -> &TreeSummary {
        match self {
            TreeNode::Leaf(leaf) => &leaf.summary,
            TreeNode::Internal(node) => &node.summary,
        }
    }

    pub(super) fn leaf(text_paras: &[(&str, ParaMeta)]) -> Arc<TreeNode> {
        Arc::new(TreeNode::Leaf(LeafNode::from_paras(text_paras)))
    }

    pub(super) fn internal(children: Vec<Arc<TreeNode>>) -> Arc<TreeNode> {
        let summary = TreeSummary::from_children(&children);
        Arc::new(TreeNode::Internal(InternalNode { children, summary }))
    }
}

pub(super) fn pack_paras(paras: &[(&str, ParaMeta)]) -> Vec<Arc<TreeNode>> {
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

pub(super) fn build_root(mut nodes: Vec<Arc<TreeNode>>) -> Arc<TreeNode> {
    if nodes.is_empty() {
        return TreeNode::leaf(&[("", make_meta("", 0, TextMetricsConfig::DEFAULT))]);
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
pub(super) fn replace_in_node(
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

pub(super) fn find_para_idx_at(node: &TreeNode, byte: usize) -> usize {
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

pub(super) fn find_para_meta(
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
pub(super) fn leaf_containing(node: &TreeNode, byte: usize) -> (usize, &LeafNode) {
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

pub(super) fn tree_is_char_boundary(root: &TreeNode, byte: usize) -> bool {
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

pub(super) fn write_snapshot_node<W: io::Write>(node: &TreeNode, writer: &mut W) -> io::Result<()> {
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
