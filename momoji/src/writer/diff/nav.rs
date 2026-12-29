use super::{DiffHunk, DiffKind};
use crate::writer::paragraph_tree::TreeParaIdx;
use std::ops::Range;

fn source_range(hunk: &DiffHunk, from_left: bool) -> Range<TreeParaIdx> {
    if from_left {
        hunk.left_paras.clone()
    } else {
        hunk.right_paras.clone()
    }
}

fn other_range(hunk: &DiffHunk, from_left: bool) -> Range<TreeParaIdx> {
    if from_left {
        hunk.right_paras.clone()
    } else {
        hunk.left_paras.clone()
    }
}

fn diff_coverage_totals(hunks: &[DiffHunk]) -> (usize, usize) {
    if let Some(last) = hunks.last() {
        (last.left_paras.end.get(), last.right_paras.end.get())
    } else {
        (0, 0)
    }
}

/// Index of the hunk containing paragraph `para_idx` (source side selected
/// by `from_left`), found by binary search. Empty-source hunks (insertions
/// seen from the left, deletions from the right) contain no paragraph and
/// therefore never match a real index; callers needing a containing-or-next
/// answer should use [`map_para_across_diff`] / the navigation helpers.
pub fn diff_hunk_index_at(
    hunks: &[DiffHunk],
    from_left: bool,
    para_idx: TreeParaIdx,
) -> Option<usize> {
    // First hunk whose source start is > para_idx; the candidate is its
    // predecessor.
    let pos = hunks.partition_point(|hunk| source_range(hunk, from_left).start <= para_idx);
    let candidate = pos.checked_sub(1)?;
    let range = source_range(&hunks[candidate], from_left);
    if range.start <= para_idx && para_idx < range.end {
        Some(candidate)
    } else {
        None
    }
}

/// Diff kind of the hunk containing paragraph `para_idx`, if any.
pub fn diff_kind_at(
    hunks: &[DiffHunk],
    from_left: bool,
    para_idx: TreeParaIdx,
) -> Option<DiffKind> {
    diff_hunk_index_at(hunks, from_left, para_idx).map(|idx| hunks[idx].kind)
}

/// Maps a paragraph index from one side of the diff to the corresponding
/// paragraph on the other side:
/// - `Equal` hunks map 1:1 by offset;
/// - `Modified` hunks map proportionally within the hunk;
/// - pure insertion/deletion hunks map to their (clamped) anchor point on
///   the other side.
///
/// The result is always a valid paragraph index on the other side when
/// that side is non-empty, and `TreeParaIdx(0)` when it is empty.
pub fn map_para_across_diff(
    hunks: &[DiffHunk],
    from_left: bool,
    para_idx: TreeParaIdx,
) -> TreeParaIdx {
    if hunks.is_empty() {
        return para_idx;
    }
    let (left_total, right_total) = diff_coverage_totals(hunks);
    let (source_total, other_total) = if from_left {
        (left_total, right_total)
    } else {
        (right_total, left_total)
    };
    let clamp_other = |idx: usize| -> TreeParaIdx {
        if other_total == 0 {
            TreeParaIdx(0)
        } else {
            TreeParaIdx(idx.min(other_total - 1))
        }
    };

    if para_idx.get() >= source_total {
        // At/past the source end (e.g. an insertion point at EOF): anchor
        // at the last valid other-side paragraph.
        return clamp_other(
            para_idx.get().min(other_total.saturating_sub(1)).max(
                hunks
                    .last()
                    .map_or(0, |h| other_range(h, from_left).start.get()),
            ),
        );
    }

    if let Some(idx) = diff_hunk_index_at(hunks, from_left, para_idx) {
        let hunk = &hunks[idx];
        let source = source_range(hunk, from_left);
        let other = other_range(hunk, from_left);
        if other.is_empty() || source.is_empty() {
            return clamp_other(other.start.get());
        }
        let offset = para_idx.get() - source.start.get();
        let mapped = if hunk.kind == DiffKind::Equal {
            other.start.get() + offset
        } else {
            // Proportional mapping inside a changed hunk.
            let source_len = source.end.get() - source.start.get();
            let other_len = other.end.get() - other.start.get();
            other.start.get() + offset.saturating_mul(other_len) / source_len.max(1)
        };
        return clamp_other(mapped);
    }

    // Paragraph sits at an empty-source insertion/deletion anchor (or just
    // before the next hunk): map to the next hunk's other-side start.
    for hunk in hunks {
        let source = source_range(hunk, from_left);
        if source.is_empty() && source.start == para_idx {
            return clamp_other(other_range(hunk, from_left).start.get());
        }
        if source.start > para_idx {
            return clamp_other(other_range(hunk, from_left).start.get());
        }
    }
    clamp_other(other_total.saturating_sub(1))
}

/// Index of the next non-`Equal` hunk at or after paragraph `para_idx` on
/// the selected side: a hunk starting exactly at `para_idx` counts, a hunk
/// the paragraph lies strictly inside does not (the following diff is the
/// "next" one from there).
pub fn next_diff_hunk(hunks: &[DiffHunk], from_left: bool, para_idx: TreeParaIdx) -> Option<usize> {
    hunks.iter().position(|hunk| {
        hunk.kind != DiffKind::Equal && source_range(hunk, from_left).start >= para_idx
    })
}

/// Index of the previous non-`Equal` hunk ending at or before paragraph
/// `para_idx` on the selected side (so a paragraph at a hunk's first
/// paragraph resolves to the diff before it, and an insertion anchored
/// exactly at `para_idx` counts as previous).
pub fn prev_diff_hunk(hunks: &[DiffHunk], from_left: bool, para_idx: TreeParaIdx) -> Option<usize> {
    hunks.iter().rposition(|hunk| {
        hunk.kind != DiffKind::Equal && source_range(hunk, from_left).end <= para_idx
    })
}
