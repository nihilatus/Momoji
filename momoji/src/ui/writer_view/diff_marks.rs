use crate::writer::{
    diff_hunk_index_at, diff_paragraph_inline_with_stats, map_para_across_diff, DiffHunk, DiffKind,
    InlineDiffCache, InlineDiffKey, ParaMeta, ParagraphTree, WriterDocumentBuffer,
};
use std::ops::Range;

/// Phase 4C optional diff rendering context for one split pane. `None`
/// (single-pane and ordinary split rendering) draws exactly as before;
/// `Some` additionally paints the pure black/white diff marks:
/// `Inserted` = 4px solid side bar, `Deleted` = double-line side bar,
/// `Modified` = 2px side bar plus 2px inline underlines (horizontal) /
/// left guide lines (vertical, Japanese 左傍線 style, opposite right-side ruby).
/// `from_left` selects this pane's side (`true` = Secondary/left,
/// baseline; `false` = Primary/right, current manuscript).
#[derive(Clone, Copy)]
pub struct DiffRenderContext<'a> {
    pub hunks: &'a [DiffHunk],
    pub from_left: bool,
    pub other_tree: &'a ParagraphTree,
    /// Tier-2 inline-diff memo shared by both panes; `None` recomputes
    /// `diff_paragraph_inline` directly.
    pub inline_cache: Option<&'a InlineDiffCache>,
}

fn inline_diff_key(left: &ParaMeta, right: &ParaMeta) -> InlineDiffKey {
    (
        left.content_hash,
        left.doc_hash_hi,
        left.byte_len.saturating_sub(left.nl_len as u32),
        right.content_hash,
        right.doc_hash_hi,
        right.byte_len.saturating_sub(right.nl_len as u32),
    )
}

/// Per-layout-paragraph diff mark: the hunk kind plus, for `Modified`
/// paragraphs, the changed byte ranges clipped to this layout paragraph's
/// body (a `\n` paragraph may be split into several layout paragraphs by
/// lone `\r`, so ranges are intersected, never assumed to align).
pub(crate) struct ParaDiffMark {
    pub(super) kind: DiffKind,
    pub(super) inline_ranges: Vec<Range<usize>>,
}

pub(super) fn para_diff_mark(
    buf: &WriterDocumentBuffer,
    diff: Option<DiffRenderContext<'_>>,
    layout_para_start_byte: usize,
    layout_body_len: usize,
    include_inline: bool,
) -> Option<ParaDiffMark> {
    let diff = diff?;
    let tree = buf.paragraph_tree();
    if tree.para_count() == 0 {
        return None;
    }
    // Byte-offset bridge: layout paragraphs (\r-aware) must never be
    // equated with ParagraphTree paragraphs (\n-only).
    let tree_para = tree.para_idx_at_byte(layout_para_start_byte.min(tree.byte_len()));
    let hunk_idx = diff_hunk_index_at(diff.hunks, diff.from_left, tree_para)?;
    let hunk = &diff.hunks[hunk_idx];
    if hunk.kind == DiffKind::Equal {
        return None;
    }
    let mut inline_ranges: Vec<Range<usize>> = Vec::new();
    if include_inline && hunk.kind == DiffKind::Modified {
        let (tree_start, this_meta) = tree.paragraph_meta(tree_para);
        let rel_start = layout_para_start_byte.saturating_sub(tree_start);
        let rel_end = rel_start.saturating_add(layout_body_len);
        let other_para = map_para_across_diff(diff.hunks, diff.from_left, tree_para);
        if other_para < diff.other_tree.para_count() {
            let (_, other_meta) = diff.other_tree.paragraph_meta(other_para);
            // Canonical (baseline, current) order regardless of which
            // pane is rendering, so both panes share cache entries.
            let (left_tree, left_para, left_meta, right_tree, right_para, right_meta) =
                if diff.from_left {
                    (
                        tree,
                        tree_para,
                        &this_meta,
                        diff.other_tree,
                        other_para,
                        &other_meta,
                    )
                } else {
                    (
                        diff.other_tree,
                        other_para,
                        &other_meta,
                        tree,
                        tree_para,
                        &this_meta,
                    )
                };
            // The compute closure fetches paragraph bodies lazily, so a
            // cache hit skips both B-tree body lookups as well as the LCS.
            let compute = || {
                diff_paragraph_inline_with_stats(
                    left_tree.paragraph_body(left_para),
                    right_tree.paragraph_body(right_para),
                )
            };
            let (left_ranges, right_ranges) = match diff.inline_cache {
                Some(cache) => {
                    cache.get_or_compute_with_stats(inline_diff_key(left_meta, right_meta), || {
                        let (ranges, stats) = compute();
                        (ranges, Some(stats))
                    })
                }
                None => compute().0,
            };
            let ranges = if diff.from_left {
                &left_ranges
            } else {
                &right_ranges
            };
            for range in ranges {
                let start = range.start.max(rel_start);
                let end = range.end.min(rel_end);
                if start < end {
                    inline_ranges.push((start - rel_start)..(end - rel_start));
                }
            }
        }
    }
    Some(ParaDiffMark {
        kind: hunk.kind,
        inline_ranges,
    })
}
