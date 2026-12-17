use crate::writer::{
    diff_hunk_index_at, diff_paragraph_inline, map_para_across_diff, DiffHunk, DiffKind,
    ParagraphTree, WriterDocumentBuffer,
};
use std::ops::Range;

/// Phase 4C optional diff rendering context for one split pane. `None`
/// (single-pane and ordinary split rendering) draws exactly as before;
/// `Some` additionally paints the pure black/white diff marks:
/// `Inserted` = 4px solid side bar, `Deleted` = double-line side bar,
/// `Modified` = 2px side bar plus 2px inline underlines (horizontal) /
/// left guide lines (vertical, opposite the IME right guide).
/// `from_left` selects this pane's side (`true` = Secondary/left,
/// baseline; `false` = Primary/right, current manuscript).
#[derive(Clone, Copy)]
pub struct DiffRenderContext<'a> {
    pub hunks: &'a [DiffHunk],
    pub from_left: bool,
    pub other_tree: &'a ParagraphTree,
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
        let (tree_start, _) = tree.paragraph_meta(tree_para);
        let rel_start = layout_para_start_byte.saturating_sub(tree_start);
        let rel_end = rel_start.saturating_add(layout_body_len);
        let other_para = map_para_across_diff(diff.hunks, diff.from_left, tree_para);
        if other_para < diff.other_tree.para_count() {
            let this_body = tree.paragraph_body(tree_para);
            let other_body = diff.other_tree.paragraph_body(other_para);
            let (left_ranges, right_ranges) = if diff.from_left {
                diff_paragraph_inline(this_body, other_body)
            } else {
                diff_paragraph_inline(other_body, this_body)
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
