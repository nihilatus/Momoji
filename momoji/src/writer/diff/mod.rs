//! Phase 4C two-tier document diff.
//!
//! Tier 1 compares whole documents paragraph-by-paragraph over the
//! `\n`-separated [`crate::writer::ParagraphTree`] space using a Patience
//! diff over `(content_hash, body_len)` signatures (bodies are verified on
//! every candidate match, so a hash collision can never produce a false
//! anchor). Tier 2 compares a single pair of projected paragraph bodies at
//! grapheme granularity for the visible `Modified` paragraphs only.
//!
//! Both tiers are explicitly bounded: paragraph ranges without unique
//! anchors fall back to a size-capped LCS, and oversized anchorless ranges
//! degrade to a single `Modified` hunk instead of an unbounded O(N²) DP.
//! The inline tier likewise caps its LCS input and degrades to whole-range
//! marking, so no frame can stall on a mega-paragraph.

mod cache;
mod inline;
mod nav;
mod tree;

pub use cache::InlineDiffCache;
#[cfg(test)]
use cache::MAX_INLINE_DIFF_CACHE_ENTRIES;
pub use inline::{
    diff_paragraph_inline, diff_paragraph_inline_with_stats, diff_projected_paragraph_inline,
    diff_projected_paragraph_inline_with_stats,
};
pub use nav::{
    diff_hunk_index_at, diff_kind_at, map_para_across_diff, next_diff_hunk, prev_diff_hunk,
};
pub use tree::{diff_paragraph_trees, diff_paragraph_trees_timed};

use crate::writer::paragraph_tree::TreeParaIdx;
use std::ops::Range;

/// Maximum number of remaining grapheme clusters on either side of an
/// inline diff before it degrades to whole-range marking.
pub const MAX_INLINE_DIFF_CLUSTERS: usize = 1024;

// The inline LCS table stores lengths up to `MAX_INLINE_DIFF_CLUSTERS`,
// so `u16` cells are always sufficient (worst case ~2 MiB transient).
const _: () = assert!(MAX_INLINE_DIFF_CLUSTERS <= u16::MAX as usize);

/// Changed byte ranges of one inline diff: `(left_ranges, right_ranges)`.
pub(crate) type InlineDiffRanges = (Vec<Range<usize>>, Vec<Range<usize>>);

/// Cache key for one inline paragraph diff, in canonical
/// (baseline, current) order: each side contributes its 128-bit
/// paragraph hash (`content_hash`, `doc_hash_hi`) plus its body length.
/// Editing other paragraphs never invalidates an untouched pair.
pub type InlineDiffKey = (u64, u64, u32, u64, u64, u32);

#[derive(Debug, Clone, Copy, Default)]
pub struct DiffTreePerfStats {
    pub collect_sigs_us: u64,
    pub diff_slices_us: u64,
    pub left_paras: usize,
    pub right_paras: usize,
    pub mid_left: usize,
    pub mid_right: usize,
    pub hunks: usize,
    pub changed_hunks: usize,
}

/// Explicit performance stats returned by Tier-2 inline diffing (replaces
/// the former `LAST_INLINE_PERF` `thread_local!`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InlineDiffPerfStats {
    pub left_bytes: usize,
    pub right_bytes: usize,
    pub left_clusters: usize,
    pub right_clusters: usize,
    pub left_rem: usize,
    pub right_rem: usize,
    pub degraded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Equal,
    Modified,
    Deleted,
    Inserted,
}

/// One maximal run of same-kind paragraph correspondence. `left_paras` and
/// `right_paras` are paragraph indices in `ParagraphTree` space (`\n`-only
/// splitting); the hunks of one diff tile `0..left_count` and
/// `0..right_count` completely and in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub left_paras: Range<TreeParaIdx>,
    pub right_paras: Range<TreeParaIdx>,
    pub kind: DiffKind,
}

impl DiffHunk {
    pub(super) fn equal(left: Range<usize>, right: Range<usize>) -> Self {
        Self {
            left_paras: TreeParaIdx(left.start)..TreeParaIdx(left.end),
            right_paras: TreeParaIdx(right.start)..TreeParaIdx(right.end),
            kind: DiffKind::Equal,
        }
    }

    pub(super) fn changed(left: Range<usize>, right: Range<usize>) -> Self {
        let kind = match (left.is_empty(), right.is_empty()) {
            (true, true) => DiffKind::Equal,
            (true, false) => DiffKind::Inserted,
            (false, true) => DiffKind::Deleted,
            (false, false) => DiffKind::Modified,
        };
        Self {
            left_paras: TreeParaIdx(left.start)..TreeParaIdx(left.end),
            right_paras: TreeParaIdx(right.start)..TreeParaIdx(right.end),
            kind,
        }
    }
}

#[cfg(test)]
mod tests;
