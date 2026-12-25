use super::{InlineDiffPerfStats, InlineDiffRanges, MAX_INLINE_DIFF_CLUSTERS};
use crate::writer::inline_text::{project_paragraph, ProjectedParagraph};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Collects visible grapheme clusters paired with their `(raw_start, raw_end)`
/// byte offsets in the source paragraph body.
fn collect_projected_clusters<'a>(
    projected: &ProjectedParagraph<'a>,
) -> Vec<(usize, usize, &'a str)> {
    let raw = projected.raw_text();
    if projected.is_plain_identity() {
        return raw
            .grapheme_indices(true)
            .map(|(start, cluster)| (start, start + cluster.len(), cluster))
            .collect();
    }
    let mut clusters = Vec::with_capacity(raw.len() / 3 + 1);
    for run in projected.runs() {
        let base_range = run.base_range();
        for (rel, cluster) in raw[base_range.clone()].grapheme_indices(true) {
            let start = base_range.start + rel;
            clusters.push((start, start + cluster.len(), cluster));
        }
    }
    clusters
}

/// Tier 2 inline diff over projected paragraphs, returning both changed
/// raw-byte ranges (only covering visible base runs) and explicit
/// performance statistics.
pub fn diff_projected_paragraph_inline_with_stats(
    left: &ProjectedParagraph<'_>,
    right: &ProjectedParagraph<'_>,
) -> (InlineDiffRanges, InlineDiffPerfStats) {
    let left_clusters = collect_projected_clusters(left);
    let right_clusters = collect_projected_clusters(right);

    // Strip common cluster prefix/suffix.
    let mut l = 0usize;
    let mut r = 0usize;
    while l < left_clusters.len()
        && r < right_clusters.len()
        && left_clusters[l].2 == right_clusters[r].2
    {
        l += 1;
        r += 1;
    }
    let mut l_end = left_clusters.len();
    let mut r_end = right_clusters.len();
    while l_end > l && r_end > r && left_clusters[l_end - 1].2 == right_clusters[r_end - 1].2 {
        l_end -= 1;
        r_end -= 1;
    }

    let left_rem = l_end - l;
    let right_rem = r_end - r;
    let degraded = left_rem > MAX_INLINE_DIFF_CLUSTERS || right_rem > MAX_INLINE_DIFF_CLUSTERS;
    let stats = InlineDiffPerfStats {
        left_bytes: left.raw_text().len(),
        right_bytes: right.raw_text().len(),
        left_clusters: left_clusters.len(),
        right_clusters: right_clusters.len(),
        left_rem,
        right_rem,
        degraded,
    };

    if left_rem == 0 && right_rem == 0 {
        return ((Vec::new(), Vec::new()), stats);
    }
    if degraded {
        let left_ranges = if left_rem > 0 {
            let range = left_clusters[l].0..left_clusters[l_end - 1].1;
            vec![range]
        } else {
            Vec::new()
        };
        let right_ranges = if right_rem > 0 {
            let range = right_clusters[r].0..right_clusters[r_end - 1].1;
            vec![range]
        } else {
            Vec::new()
        };
        return ((left_ranges, right_ranges), stats);
    }

    // Bounded exact LCS over the remaining clusters. Cell values are LCS
    // lengths bounded by `MAX_INLINE_DIFF_CLUSTERS` (compile-time asserted
    // in `diff/mod.rs`), so `u16` suffices.
    let n = left_rem;
    let m = right_rem;
    let width = m + 1;
    let mut dp: Vec<u16> = vec![0; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * width + j] = if left_clusters[l + i].2 == right_clusters[r + j].2 {
                dp[(i + 1) * width + j + 1] + 1
            } else {
                dp[(i + 1) * width + j].max(dp[i * width + j + 1])
            };
        }
    }

    #[derive(Clone, Copy)]
    enum Step {
        Equal,
        LeftOnly,
        RightOnly,
    }
    let mut steps: Vec<Step> = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if left_clusters[l + i].2 == right_clusters[r + j].2 {
            steps.push(Step::Equal);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * width + j] >= dp[i * width + j + 1] {
            steps.push(Step::LeftOnly);
            i += 1;
        } else {
            steps.push(Step::RightOnly);
            j += 1;
        }
    }
    while i < n {
        steps.push(Step::LeftOnly);
        i += 1;
    }
    while j < m {
        steps.push(Step::RightOnly);
        j += 1;
    }

    // Merge consecutive change steps into byte ranges per side, splitting
    // whenever non-adjacent raw ranges appear (so future Ruby markup bytes
    // between base runs are never highlighted).
    let mut left_ranges: Vec<Range<usize>> = Vec::new();
    let mut right_ranges: Vec<Range<usize>> = Vec::new();
    let (mut li, mut rj) = (l, r);
    let mut change_left: Option<Range<usize>> = None;
    let mut change_right: Option<Range<usize>> = None;
    let push_range =
        |out: &mut Vec<Range<usize>>, cur: &mut Option<Range<usize>>, s: usize, e: usize| match cur
        {
            Some(range) if range.end == s => range.end = e,
            Some(range) => {
                out.push(range.clone());
                *cur = Some(s..e);
            }
            None => *cur = Some(s..e),
        };
    let flush = |left_ranges: &mut Vec<Range<usize>>,
                 right_ranges: &mut Vec<Range<usize>>,
                 change_left: &mut Option<Range<usize>>,
                 change_right: &mut Option<Range<usize>>| {
        if let Some(range) = change_left.take() {
            left_ranges.push(range);
        }
        if let Some(range) = change_right.take() {
            right_ranges.push(range);
        }
    };
    for step in steps {
        match step {
            Step::Equal => {
                flush(
                    &mut left_ranges,
                    &mut right_ranges,
                    &mut change_left,
                    &mut change_right,
                );
                li += 1;
                rj += 1;
            }
            Step::LeftOnly => {
                let (start, end, _) = left_clusters[li];
                push_range(&mut left_ranges, &mut change_left, start, end);
                li += 1;
            }
            Step::RightOnly => {
                let (start, end, _) = right_clusters[rj];
                push_range(&mut right_ranges, &mut change_right, start, end);
                rj += 1;
            }
        }
    }
    flush(
        &mut left_ranges,
        &mut right_ranges,
        &mut change_left,
        &mut change_right,
    );
    ((left_ranges, right_ranges), stats)
}

/// Tier 2 inline diff over projected paragraphs without performance stats.
pub fn diff_projected_paragraph_inline(
    left: &ProjectedParagraph<'_>,
    right: &ProjectedParagraph<'_>,
) -> InlineDiffRanges {
    diff_projected_paragraph_inline_with_stats(left, right).0
}

/// Tier 2: grapheme-granularity inline diff of two paragraph bodies through
/// [`project_paragraph`], returning changed raw-byte ranges and explicit stats.
pub fn diff_paragraph_inline_with_stats(
    left_body: &str,
    right_body: &str,
) -> (InlineDiffRanges, InlineDiffPerfStats) {
    let left = project_paragraph(left_body);
    let right = project_paragraph(right_body);
    diff_projected_paragraph_inline_with_stats(&left, &right)
}

/// Tier 2: grapheme-granularity inline diff of two paragraph bodies.
/// Returns changed byte ranges (merged, in body coordinates) for the left
/// and right body. Ranges always begin and end on grapheme cluster
/// boundaries (`grapheme_indices(true)`), so NFD/IVS/ZWJ/flag clusters are
/// never split. When the remaining clusters on either side exceed
/// [`MAX_INLINE_DIFF_CLUSTERS`], the whole remaining range of each
/// non-empty side is returned instead of running an LCS.
pub fn diff_paragraph_inline(left_body: &str, right_body: &str) -> InlineDiffRanges {
    diff_paragraph_inline_with_stats(left_body, right_body).0
}
