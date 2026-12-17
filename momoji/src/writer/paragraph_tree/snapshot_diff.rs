use super::*;
use crate::writer::cjk_rules::TextMetrics;
use std::collections::HashMap;
use std::io;
use std::sync::Arc;

/// One sequential byte replacement: applying ops in order (each op's
/// `start_byte` is in coordinates of the document after all previous
/// ops have been applied, which equals the span's `new_start`) turns
/// the old snapshot's text into the new snapshot's text exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ByteReplaceOp {
    pub start_byte: u64,
    pub old_len: u64,
    pub inserted: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SnapshotDiff {
    Identical,
    Ops(Vec<ByteReplaceOp>),
    TooLarge,
}

const SNAPSHOT_DIFF_MAX_VISITED_NODES: usize = 4096;
const SNAPSHOT_DIFF_MAX_OPS: usize = 4096;

struct RawSpan {
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
    inserted: Vec<u8>,
}

struct SnapshotDiffer {
    max_inserted_bytes: usize,
    inserted_total: usize,
    visited: usize,
    spans: Vec<RawSpan>,
    aborted: bool,
}

struct LeafPara<'a> {
    start: usize,
    meta: ParaMeta,
    raw: &'a str,
}

fn slice_bytes(nodes: &[Arc<TreeNode>]) -> usize {
    nodes
        .iter()
        .fold(0usize, |acc, node| acc.saturating_add(node.summary().bytes))
}

fn collect_node_bytes(node: &TreeNode, out: &mut Vec<u8>) {
    match node {
        TreeNode::Leaf(leaf) => out.extend_from_slice(leaf.text.as_bytes()),
        TreeNode::Internal(internal) => {
            for child in &internal.children {
                collect_node_bytes(child, out);
            }
        }
    }
}

fn collect_slice_bytes(nodes: &[Arc<TreeNode>], out: &mut Vec<u8>) {
    for node in nodes {
        collect_node_bytes(node, out);
    }
}

fn collect_paras_in_node<'a>(node: &'a TreeNode, node_start: usize, out: &mut Vec<LeafPara<'a>>) {
    match node {
        TreeNode::Leaf(leaf) => {
            let mut local = 0usize;
            for meta in &leaf.metas {
                let end = local + meta.byte_len as usize;
                out.push(LeafPara {
                    start: node_start + local,
                    meta: *meta,
                    raw: &leaf.text[local..end],
                });
                local = end;
            }
        }
        TreeNode::Internal(internal) => {
            let mut acc = node_start;
            for child in &internal.children {
                collect_paras_in_node(child, acc, out);
                acc += child.summary().bytes;
            }
        }
    }
}

fn collect_slice_paras<'a>(nodes: &'a [Arc<TreeNode>], base: usize, out: &mut Vec<LeafPara<'a>>) {
    let mut acc = base;
    for node in nodes {
        collect_paras_in_node(node, acc, out);
        acc += node.summary().bytes;
    }
}

fn para_list_total_len(paras: &[LeafPara<'_>]) -> usize {
    paras
        .iter()
        .fold(0usize, |acc, para| acc.saturating_add(para.raw.len()))
}

fn para_list_is_boundary(paras: &[LeafPara<'_>], offset: usize) -> bool {
    if offset == 0 {
        return true;
    }
    let mut acc = 0usize;
    for para in paras {
        let end = acc + para.raw.len();
        if offset == end {
            return true;
        }
        if offset < end {
            return para.raw.is_char_boundary(offset - acc);
        }
        acc = end;
    }
    offset == acc
}

fn common_prefix_len(old: &[LeafPara<'_>], new: &[LeafPara<'_>]) -> usize {
    let mut old_iter = old
        .iter()
        .flat_map(|para| para.raw.as_bytes().iter().copied());
    let mut new_iter = new
        .iter()
        .flat_map(|para| para.raw.as_bytes().iter().copied());
    let mut count = 0usize;
    loop {
        match (old_iter.next(), new_iter.next()) {
            (Some(a), Some(b)) if a == b => count += 1,
            _ => break,
        }
    }
    count
}

fn common_suffix_len(old: &[LeafPara<'_>], new: &[LeafPara<'_>]) -> usize {
    let mut old_iter = old
        .iter()
        .rev()
        .flat_map(|para| para.raw.as_bytes().iter().rev().copied());
    let mut new_iter = new
        .iter()
        .rev()
        .flat_map(|para| para.raw.as_bytes().iter().rev().copied());
    let mut count = 0usize;
    loop {
        match (old_iter.next(), new_iter.next()) {
            (Some(a), Some(b)) if a == b => count += 1,
            _ => break,
        }
    }
    count
}

fn collect_para_range_bytes(paras: &[LeafPara<'_>], from: usize, to: usize, out: &mut Vec<u8>) {
    let mut acc = 0usize;
    for para in paras {
        let start = acc;
        let end = acc + para.raw.len();
        let seg_start = from.max(start);
        let seg_end = to.min(end);
        if seg_start < seg_end {
            out.extend_from_slice(&para.raw.as_bytes()[seg_start - start..seg_end - start]);
        }
        acc = end;
        if acc >= to {
            break;
        }
    }
}

fn leaf_para_equal(old: &LeafPara<'_>, new: &LeafPara<'_>) -> bool {
    old.meta.content_hash == new.meta.content_hash
        && old.meta.doc_hash_hi == new.meta.doc_hash_hi
        && old.meta.byte_len == new.meta.byte_len
        && old.meta.nl_len == new.meta.nl_len
        && old.raw == new.raw
}

/// Monotonic (LIS by new index) matching of node pointers that occur
/// exactly once in both slices.
fn snapshot_anchor_pairs(old: &[Arc<TreeNode>], new: &[Arc<TreeNode>]) -> Vec<(usize, usize)> {
    fn occurrence_map(nodes: &[Arc<TreeNode>]) -> HashMap<usize, (usize, usize)> {
        let mut map: HashMap<usize, (usize, usize)> = HashMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            let key = Arc::as_ptr(node) as usize;
            match map.get_mut(&key) {
                Some((count, _)) => *count += 1,
                None => {
                    map.insert(key, (1, idx));
                }
            }
        }
        map
    }
    let old_map = occurrence_map(old);
    let new_map = occurrence_map(new);
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    for (old_idx, node) in old.iter().enumerate() {
        let key = Arc::as_ptr(node) as usize;
        if let Some(&(1, _)) = old_map.get(&key) {
            if let Some(&(1, new_idx)) = new_map.get(&key) {
                candidates.push((old_idx, new_idx));
            }
        }
    }
    if candidates.is_empty() {
        return candidates;
    }
    // Longest strictly-increasing subsequence over new indices.
    let len = candidates.len();
    let mut dp = vec![1usize; len];
    let mut parent = vec![usize::MAX; len];
    let mut best = 0usize;
    for i in 0..len {
        for j in 0..i {
            if candidates[j].1 < candidates[i].1 && dp[j] + 1 > dp[i] {
                dp[i] = dp[j] + 1;
                parent[i] = j;
            }
        }
        if dp[i] > dp[best] {
            best = i;
        }
    }
    let mut pairs = Vec::with_capacity(dp[best]);
    let mut cursor = best;
    loop {
        pairs.push(candidates[cursor]);
        if parent[cursor] == usize::MAX {
            break;
        }
        cursor = parent[cursor];
    }
    pairs.reverse();
    pairs
}

impl SnapshotDiffer {
    fn add_span(&mut self, span: RawSpan) {
        if span.old_start == span.old_end && span.new_start == span.new_end {
            return;
        }
        if self.aborted {
            return;
        }
        let new_len = match span.new_end.checked_sub(span.new_start) {
            Some(len) => len,
            None => {
                self.aborted = true;
                return;
            }
        };
        if span.inserted.len() != new_len {
            self.aborted = true;
            return;
        }
        match self.inserted_total.checked_add(new_len) {
            Some(total) => self.inserted_total = total,
            None => {
                self.aborted = true;
                return;
            }
        }
        if self.inserted_total > self.max_inserted_bytes {
            self.aborted = true;
            return;
        }
        self.spans.push(span);
        if self.spans.len() > SNAPSHOT_DIFF_MAX_OPS {
            self.aborted = true;
        }
    }

    fn expand_at(nodes: &[Arc<TreeNode>], idx: usize) -> Vec<Arc<TreeNode>> {
        let TreeNode::Internal(internal) = &*nodes[idx] else {
            unreachable!("expand_at called on a leaf");
        };
        let mut out = Vec::with_capacity(nodes.len() - 1 + internal.children.len());
        out.extend_from_slice(&nodes[..idx]);
        out.extend(internal.children.iter().cloned());
        out.extend_from_slice(&nodes[idx + 1..]);
        out
    }

    fn run(
        &mut self,
        old: &[Arc<TreeNode>],
        new: &[Arc<TreeNode>],
        old_base: usize,
        new_base: usize,
    ) {
        if self.aborted {
            return;
        }
        self.visited = self.visited.saturating_add(old.len() + new.len());
        if self.visited > SNAPSHOT_DIFF_MAX_VISITED_NODES {
            self.aborted = true;
            return;
        }
        // Head/tail Arc::ptr_eq peeling skips untouched subtrees in O(1) each.
        let mut old_start = 0usize;
        let mut new_start = 0usize;
        let mut old_base = old_base;
        let mut new_base = new_base;
        while old_start < old.len()
            && new_start < new.len()
            && Arc::ptr_eq(&old[old_start], &new[new_start])
        {
            let bytes = old[old_start].summary().bytes;
            old_base += bytes;
            new_base += bytes;
            old_start += 1;
            new_start += 1;
        }
        let mut old_end = old.len();
        let mut new_end = new.len();
        while old_end > old_start
            && new_end > new_start
            && Arc::ptr_eq(&old[old_end - 1], &new[new_end - 1])
        {
            old_end -= 1;
            new_end -= 1;
        }
        let old_slice = &old[old_start..old_end];
        let new_slice = &new[new_start..new_end];
        if old_slice.is_empty() && new_slice.is_empty() {
            return;
        }
        if old_slice.is_empty() || new_slice.is_empty() {
            let old_bytes = slice_bytes(old_slice);
            let new_bytes = slice_bytes(new_slice);
            if new_bytes > self.max_inserted_bytes.saturating_sub(self.inserted_total) {
                self.aborted = true;
                return;
            }
            let mut inserted = Vec::with_capacity(new_bytes);
            collect_slice_bytes(new_slice, &mut inserted);
            self.add_span(RawSpan {
                old_start: old_base,
                old_end: old_base + old_bytes,
                new_start: new_base,
                new_end: new_base + new_bytes,
                inserted,
            });
            return;
        }
        let anchors = snapshot_anchor_pairs(old_slice, new_slice);
        if !anchors.is_empty() {
            let mut prev_old = 0usize;
            let mut prev_new = 0usize;
            let mut cur_old_base = old_base;
            let mut cur_new_base = new_base;
            for &(anchor_old, anchor_new) in &anchors {
                self.run(
                    &old_slice[prev_old..anchor_old],
                    &new_slice[prev_new..anchor_new],
                    cur_old_base,
                    cur_new_base,
                );
                if self.aborted {
                    return;
                }
                let seg_old_bytes = slice_bytes(&old_slice[prev_old..anchor_old]);
                let seg_new_bytes = slice_bytes(&new_slice[prev_new..anchor_new]);
                let anchor_bytes = old_slice[anchor_old].summary().bytes;
                cur_old_base += seg_old_bytes + anchor_bytes;
                cur_new_base += seg_new_bytes + anchor_bytes;
                prev_old = anchor_old + 1;
                prev_new = anchor_new + 1;
            }
            self.run(
                &old_slice[prev_old..],
                &new_slice[prev_new..],
                cur_old_base,
                cur_new_base,
            );
            return;
        }
        let old_internal = old_slice
            .iter()
            .position(|node| matches!(&**node, TreeNode::Internal(_)));
        let new_internal = new_slice
            .iter()
            .position(|node| matches!(&**node, TreeNode::Internal(_)));
        match (old_internal, new_internal) {
            (None, None) => self.leaf_diff(old_slice, new_slice, old_base, new_base),
            (Some(old_idx), Some(new_idx)) => {
                let expanded_old = Self::expand_at(old_slice, old_idx);
                let expanded_new = Self::expand_at(new_slice, new_idx);
                self.run(&expanded_old, &expanded_new, old_base, new_base);
            }
            (Some(old_idx), None) => {
                let expanded_old = Self::expand_at(old_slice, old_idx);
                self.run(&expanded_old, new_slice, old_base, new_base);
            }
            (None, Some(new_idx)) => {
                let expanded_new = Self::expand_at(new_slice, new_idx);
                self.run(old_slice, &expanded_new, old_base, new_base);
            }
        }
    }

    fn leaf_diff<'a>(
        &mut self,
        old_nodes: &'a [Arc<TreeNode>],
        new_nodes: &'a [Arc<TreeNode>],
        old_base: usize,
        new_base: usize,
    ) {
        let mut old_paras: Vec<LeafPara<'_>> = Vec::new();
        collect_slice_paras(old_nodes, old_base, &mut old_paras);
        let mut new_paras: Vec<LeafPara<'_>> = Vec::new();
        collect_slice_paras(new_nodes, new_base, &mut new_paras);
        let old_segment_end = old_base + slice_bytes(old_nodes);
        let new_segment_end = new_base + slice_bytes(new_nodes);

        let mut prefix_paras = 0usize;
        while prefix_paras < old_paras.len()
            && prefix_paras < new_paras.len()
            && leaf_para_equal(&old_paras[prefix_paras], &new_paras[prefix_paras])
        {
            prefix_paras += 1;
        }
        let mut suffix_paras = 0usize;
        while suffix_paras < old_paras.len() - prefix_paras
            && suffix_paras < new_paras.len() - prefix_paras
            && leaf_para_equal(
                &old_paras[old_paras.len() - 1 - suffix_paras],
                &new_paras[new_paras.len() - 1 - suffix_paras],
            )
        {
            suffix_paras += 1;
        }
        let old_mid_lo = prefix_paras;
        let old_mid_hi = old_paras.len() - suffix_paras;
        let new_mid_lo = prefix_paras;
        let new_mid_hi = new_paras.len() - suffix_paras;
        let old_mid_start = if old_mid_lo < old_mid_hi {
            old_paras[old_mid_lo].start
        } else if suffix_paras > 0 {
            old_paras[old_mid_hi].start
        } else {
            old_segment_end
        };
        let old_mid_end = if suffix_paras > 0 {
            old_paras[old_mid_hi].start
        } else {
            old_segment_end
        };
        let new_mid_start = if new_mid_lo < new_mid_hi {
            new_paras[new_mid_lo].start
        } else if suffix_paras > 0 {
            new_paras[new_mid_hi].start
        } else {
            new_segment_end
        };
        let new_mid_end = if suffix_paras > 0 {
            new_paras[new_mid_hi].start
        } else {
            new_segment_end
        };
        if old_mid_lo == old_mid_hi && new_mid_lo == new_mid_hi {
            return;
        }
        if old_mid_lo == old_mid_hi || new_mid_lo == new_mid_hi {
            let new_len = new_mid_end - new_mid_start;
            if new_len > self.max_inserted_bytes.saturating_sub(self.inserted_total) {
                self.aborted = true;
                return;
            }
            let mut inserted = Vec::with_capacity(new_len);
            collect_para_range_bytes(
                &new_paras[new_mid_lo..new_mid_hi],
                0,
                para_list_total_len(&new_paras[new_mid_lo..new_mid_hi]),
                &mut inserted,
            );
            self.add_span(RawSpan {
                old_start: old_mid_start,
                old_end: old_mid_end,
                new_start: new_mid_start,
                new_end: new_mid_end,
                inserted,
            });
            return;
        }
        let old_mid = &old_paras[old_mid_lo..old_mid_hi];
        let new_mid = &new_paras[new_mid_lo..new_mid_hi];
        let old_mid_len = old_mid_end - old_mid_start;
        let new_mid_len = new_mid_end - new_mid_start;
        let mut prefix_bytes = common_prefix_len(old_mid, new_mid);
        let mut suffix_bytes = common_suffix_len(old_mid, new_mid);
        let max_suffix = old_mid_len.min(new_mid_len).saturating_sub(prefix_bytes);
        if suffix_bytes > max_suffix {
            suffix_bytes = max_suffix;
        }
        // Hard rule: retreat the prefix / advance the suffix end until
        // both cut points are UTF-8 char boundaries on both sides.
        while prefix_bytes > 0
            && !(para_list_is_boundary(old_mid, prefix_bytes)
                && para_list_is_boundary(new_mid, prefix_bytes))
        {
            prefix_bytes -= 1;
        }
        while suffix_bytes > 0
            && !(para_list_is_boundary(old_mid, old_mid_len - suffix_bytes)
                && para_list_is_boundary(new_mid, new_mid_len - suffix_bytes))
        {
            suffix_bytes -= 1;
        }
        let old_start = old_mid_start + prefix_bytes;
        let old_end = old_mid_end - suffix_bytes;
        let new_start = new_mid_start + prefix_bytes;
        let new_end = new_mid_end - suffix_bytes;
        let inserted_len = new_end - new_start;
        if inserted_len > self.max_inserted_bytes.saturating_sub(self.inserted_total) {
            self.aborted = true;
            return;
        }
        let mut inserted = Vec::with_capacity(inserted_len);
        collect_para_range_bytes(
            new_mid,
            prefix_bytes,
            new_mid_len - suffix_bytes,
            &mut inserted,
        );
        self.add_span(RawSpan {
            old_start,
            old_end,
            new_start,
            new_end,
            inserted,
        });
    }
}

impl DocumentSnapshot {
    pub fn byte_len(&self) -> usize {
        self.root.summary().bytes
    }

    pub fn summary(&self) -> TreeSummary {
        *self.root.summary()
    }

    pub fn doc_hash(&self) -> DocHash {
        self.root.summary().doc_hash()
    }

    /// Computes the minimal sequential byte replacements transforming
    /// this snapshot into `next`, walking only changed CoW subtrees
    /// (`Arc::ptr_eq` pruning). Returns [`SnapshotDiff::TooLarge`]
    /// when the visited-node or inserted-byte budgets are exceeded —
    /// callers must fall back to a full compaction write in that case.
    pub(crate) fn diff_to(
        &self,
        next: &DocumentSnapshot,
        max_inserted_bytes: usize,
    ) -> SnapshotDiff {
        if Arc::ptr_eq(&self.root, &next.root) {
            return SnapshotDiff::Identical;
        }
        let mut differ = SnapshotDiffer {
            max_inserted_bytes,
            inserted_total: 0,
            visited: 0,
            spans: Vec::new(),
            aborted: false,
        };
        let old_slice = [self.root.clone()];
        let new_slice = [next.root.clone()];
        differ.run(&old_slice, &new_slice, 0, 0);
        if differ.aborted {
            return SnapshotDiff::TooLarge;
        }
        if differ.spans.is_empty() {
            return SnapshotDiff::Identical;
        }
        let mut ops = Vec::with_capacity(differ.spans.len());
        let mut prev_old_end = 0usize;
        let mut prev_new_end = 0usize;
        for span in differ.spans {
            if span.old_start < prev_old_end || span.new_start < prev_new_end {
                return SnapshotDiff::TooLarge;
            }
            prev_old_end = span.old_end;
            prev_new_end = span.new_end;
            ops.push(ByteReplaceOp {
                start_byte: u64::try_from(span.new_start).unwrap_or(u64::MAX),
                old_len: u64::try_from(span.old_end - span.old_start).unwrap_or(u64::MAX),
                inserted: span.inserted,
            });
        }
        if ops.is_empty() {
            SnapshotDiff::Identical
        } else {
            SnapshotDiff::Ops(ops)
        }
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
