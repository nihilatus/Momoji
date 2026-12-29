use super::{DiffHunk, DiffKind, DiffTreePerfStats};
use crate::sys_util::duration_us;
use crate::writer::paragraph_tree::{ParagraphTree, TreeParaIdx};
use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

/// Cell budget for the paragraph-level bounded LCS fallback
/// (`fallback_tasks` only). The inline tier (`diff_paragraph_inline`) is
/// bounded separately by `MAX_INLINE_DIFF_CLUSTERS` and does not use this
/// budget.
const MAX_LCS_CELLS: usize = 262_144;

// `n * m <= MAX_LCS_CELLS` bounds the longest LCS by
// `min(n, m) <= floor(sqrt(MAX_LCS_CELLS)) = 512 <= u16::MAX`, so the
// Tier-1 table fits in `u16` cells.
const _: () = assert!((MAX_LCS_CELLS as u64) <= (u16::MAX as u64) * (u16::MAX as u64));

type ParaSig<'a> = (u64, &'a str);

fn sig_eq(left: ParaSig<'_>, right: ParaSig<'_>) -> bool {
    left.0 == right.0 && left.1.len() == right.1.len() && left.1 == right.1
}

/// Tier 1: Expands/chunk processes left/right para signature slices using Patience.
#[derive(Debug)]
enum DiffTask {
    Range {
        left_start: usize,
        left_end: usize,
        right_start: usize,
        right_end: usize,
    },
    Emit(DiffHunk),
}

/// Computes the paragraph-level diff of two paragraph trees. The result
/// tiles both trees (`0..para_count()` on each side) with maximal hunks.
pub fn diff_paragraph_trees(left: &ParagraphTree, right: &ParagraphTree) -> Vec<DiffHunk> {
    let left_sigs = left.collect_para_signatures();
    let right_sigs = right.collect_para_signatures();
    diff_signature_slices_with_mid(&left_sigs, &right_sigs).0
}

pub fn diff_paragraph_trees_timed(
    left: &ParagraphTree,
    right: &ParagraphTree,
) -> (Vec<DiffHunk>, DiffTreePerfStats) {
    let t_sigs = Instant::now();
    let left_sigs = left.collect_para_signatures();
    let right_sigs = right.collect_para_signatures();
    let collect_sigs_us = duration_us(t_sigs.elapsed());
    let left_paras = left_sigs.len();
    let right_paras = right_sigs.len();

    let t_slices = Instant::now();
    let (hunks, mid_left, mid_right) = diff_signature_slices_with_mid(&left_sigs, &right_sigs);
    let diff_slices_us = duration_us(t_slices.elapsed());
    let changed_hunks = hunks.iter().filter(|h| h.kind != DiffKind::Equal).count();
    let stats = DiffTreePerfStats {
        collect_sigs_us,
        diff_slices_us,
        left_paras,
        right_paras,
        mid_left,
        mid_right,
        hunks: hunks.len(),
        changed_hunks,
    };
    (hunks, stats)
}

fn diff_signature_slices_with_mid(
    left: &[ParaSig<'_>],
    right: &[ParaSig<'_>],
) -> (Vec<DiffHunk>, usize, usize) {
    let mut out: Vec<DiffHunk> = Vec::new();
    let mut stack: Vec<DiffTask> = vec![DiffTask::Range {
        left_start: 0,
        left_end: left.len(),
        right_start: 0,
        right_end: right.len(),
    }];
    let mut first_range_mid: Option<(usize, usize)> = None;

    while let Some(task) = stack.pop() {
        match task {
            DiffTask::Emit(hunk) => out.push(hunk),
            DiffTask::Range {
                left_start,
                left_end,
                right_start,
                right_end,
            } => {
                // Strip the common prefix, then the common suffix (bodies
                // are compared, never hashes alone).
                let mut l = left_start;
                let mut r = right_start;
                while l < left_end && r < right_end && sig_eq(left[l], right[r]) {
                    l += 1;
                    r += 1;
                }
                let mut l_end = left_end;
                let mut r_end = right_end;
                while l_end > l && r_end > r && sig_eq(left[l_end - 1], right[r_end - 1]) {
                    l_end -= 1;
                    r_end -= 1;
                }
                if first_range_mid.is_none() {
                    first_range_mid = Some((l_end.saturating_sub(l), r_end.saturating_sub(r)));
                }

                // Push order (stack pops in reverse): suffix first, then
                // the middle tasks reversed, then the prefix on top.
                if l_end < left_end {
                    stack.push(DiffTask::Emit(DiffHunk::equal(
                        l_end..left_end,
                        r_end..right_end,
                    )));
                }
                let middle = middle_tasks(left, right, l, l_end, r, r_end);
                for task in middle.into_iter().rev() {
                    stack.push(task);
                }
                if l > left_start {
                    stack.push(DiffTask::Emit(DiffHunk::equal(
                        left_start..l,
                        right_start..r,
                    )));
                }
            }
        }
    }
    let (mid_left, mid_right) = first_range_mid.unwrap_or((0, 0));
    (
        merge_hunks(out, left.len(), right.len()),
        mid_left,
        mid_right,
    )
}

/// Tasks covering the non-equal middle of a stripped range.
fn middle_tasks(
    left: &[ParaSig<'_>],
    right: &[ParaSig<'_>],
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> Vec<DiffTask> {
    if left_start >= left_end && right_start >= right_end {
        return Vec::new();
    }
    if left_start >= left_end {
        return vec![DiffTask::Emit(DiffHunk::changed(
            left_start..left_end,
            right_start..right_end,
        ))];
    }
    if right_start >= right_end {
        return vec![DiffTask::Emit(DiffHunk::changed(
            left_start..left_end,
            right_start..right_end,
        ))];
    }

    let anchors = patience_anchors(left, right, left_start, left_end, right_start, right_end);
    if anchors.is_empty() {
        return fallback_tasks(left, right, left_start, left_end, right_start, right_end);
    }

    let mut tasks: Vec<DiffTask> = Vec::new();
    let mut prev_left = left_start;
    let mut prev_right = right_start;
    for (anchor_left, anchor_right) in anchors {
        if prev_left < anchor_left || prev_right < anchor_right {
            tasks.push(DiffTask::Range {
                left_start: prev_left,
                left_end: anchor_left,
                right_start: prev_right,
                right_end: anchor_right,
            });
        }
        tasks.push(DiffTask::Emit(DiffHunk::equal(
            anchor_left..anchor_left + 1,
            anchor_right..anchor_right + 1,
        )));
        prev_left = anchor_left + 1;
        prev_right = anchor_right + 1;
    }
    if prev_left < left_end || prev_right < right_end {
        tasks.push(DiffTask::Range {
            left_start: prev_left,
            left_end,
            right_start: prev_right,
            right_end,
        });
    }
    tasks
}

/// Unique `(hash, body_len)` pairs present exactly once on each side,
/// body-verified, reduced to a longest increasing subsequence on the right
/// indices (all other pairs would cross and cannot all be anchors).
fn patience_anchors(
    left: &[ParaSig<'_>],
    right: &[ParaSig<'_>],
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> Vec<(usize, usize)> {
    fn count_first(
        sigs: &[ParaSig<'_>],
        start: usize,
        end: usize,
    ) -> HashMap<(u64, usize), (usize, usize)> {
        let mut map: HashMap<(u64, usize), (usize, usize)> = HashMap::new();
        for (offset, &sig) in sigs[start..end].iter().enumerate() {
            let entry = map
                .entry((sig.0, sig.1.len()))
                .or_insert((0, start + offset));
            entry.0 += 1;
        }
        map
    }

    let left_counts = count_first(left, left_start, left_end);
    let right_counts = count_first(right, right_start, right_end);

    // Candidate pairs in ascending left order.
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (offset, &sig) in left[left_start..left_end].iter().enumerate() {
        let idx = left_start + offset;
        let key = (sig.0, sig.1.len());
        let Some(&(left_count, left_first)) = left_counts.get(&key) else {
            continue;
        };
        if left_count != 1 || left_first != idx {
            continue;
        }
        let Some(&(right_count, right_first)) = right_counts.get(&key) else {
            continue;
        };
        if right_count != 1 {
            continue;
        }
        if sig_eq(sig, right[right_first]) {
            pairs.push((idx, right_first));
        }
    }
    if pairs.is_empty() {
        return pairs;
    }

    // LIS over right indices with predecessor reconstruction: O(M log M).
    let mut tails: Vec<usize> = Vec::new(); // right index of each tail pair
    let mut tails_pair: Vec<usize> = Vec::new(); // pair index realizing it
    let mut prev: Vec<Option<usize>> = vec![None; pairs.len()];
    for (pair_idx, &(_, right_idx)) in pairs.iter().enumerate() {
        let pos = tails.partition_point(|&tail| tail < right_idx);
        if pos > 0 {
            prev[pair_idx] = Some(tails_pair[pos - 1]);
        }
        if pos == tails.len() {
            tails.push(right_idx);
            tails_pair.push(pair_idx);
        } else {
            tails[pos] = right_idx;
            tails_pair[pos] = pair_idx;
        }
    }
    let mut anchors: Vec<(usize, usize)> = Vec::new();
    let mut cursor = tails_pair.last().copied();
    while let Some(pair_idx) = cursor {
        anchors.push(pairs[pair_idx]);
        cursor = prev[pair_idx];
    }
    anchors.reverse();
    anchors
}

/// Anchorless range handling: strip edges again, run the bounded LCS when
/// the cell budget allows, otherwise mark the whole remainder as one
/// changed hunk. Never runs an unbounded DP.
fn fallback_tasks(
    left: &[ParaSig<'_>],
    right: &[ParaSig<'_>],
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> Vec<DiffTask> {
    let mut l = left_start;
    let mut r = right_start;
    while l < left_end && r < right_end && sig_eq(left[l], right[r]) {
        l += 1;
        r += 1;
    }
    let mut l_end = left_end;
    let mut r_end = right_end;
    while l_end > l && r_end > r && sig_eq(left[l_end - 1], right[r_end - 1]) {
        l_end -= 1;
        r_end -= 1;
    }

    let mut tasks: Vec<DiffTask> = Vec::new();
    if l > left_start {
        tasks.push(DiffTask::Emit(DiffHunk::equal(
            left_start..l,
            right_start..r,
        )));
    }
    let left_len = l_end.saturating_sub(l);
    let right_len = r_end.saturating_sub(r);
    if left_len == 0 && right_len == 0 {
        // Nothing in the middle.
    } else if left_len == 0 || right_len == 0 {
        tasks.push(DiffTask::Emit(DiffHunk::changed(l..l_end, r..r_end)));
    } else if left_len
        .checked_mul(right_len)
        .is_some_and(|cells| cells <= MAX_LCS_CELLS)
    {
        tasks.extend(lcs_hunk_tasks(left, right, l, l_end, r, r_end));
    } else {
        tasks.push(DiffTask::Emit(DiffHunk::changed(l..l_end, r..r_end)));
    }
    if l_end < left_end {
        tasks.push(DiffTask::Emit(DiffHunk::equal(
            l_end..left_end,
            r_end..right_end,
        )));
    }
    tasks
}

/// Bounded LCS over a small anchorless range, emitted as merged hunks.
fn lcs_hunk_tasks(
    left: &[ParaSig<'_>],
    right: &[ParaSig<'_>],
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> Vec<DiffTask> {
    let n = left_end - left_start;
    let m = right_end - right_start;
    let width = m + 1;
    let mut dp: Vec<u16> = vec![0; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * width + j] = if sig_eq(left[left_start + i], right[right_start + j]) {
                dp[(i + 1) * width + j + 1] + 1
            } else {
                dp[(i + 1) * width + j].max(dp[i * width + j + 1])
            };
        }
    }

    #[derive(Clone, Copy)]
    enum Step {
        Equal(usize, usize),
        Delete(usize),
        Insert(usize),
    }
    let mut steps: Vec<Step> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if sig_eq(left[left_start + i], right[right_start + j]) {
            steps.push(Step::Equal(left_start + i, right_start + j));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * width + j] >= dp[i * width + j + 1] {
            steps.push(Step::Delete(left_start + i));
            i += 1;
        } else {
            steps.push(Step::Insert(right_start + j));
            j += 1;
        }
    }
    while i < n {
        steps.push(Step::Delete(left_start + i));
        i += 1;
    }
    while j < m {
        steps.push(Step::Insert(right_start + j));
        j += 1;
    }

    // Fold the step stream into maximal runs with absolute cursors:
    // consecutive change steps (deletes and inserts interleaved) form one
    // changed hunk whose empty side stays anchored at the run's cursor.
    let mut tasks: Vec<DiffTask> = Vec::new();
    let mut left_cursor = left_start;
    let mut right_cursor = right_start;
    enum Run {
        Equal(Range<usize>, Range<usize>),
        Changed(Range<usize>, Range<usize>),
    }
    let mut run: Option<Run> = None;
    fn flush(run: &mut Option<Run>, tasks: &mut Vec<DiffTask>) {
        match run.take() {
            Some(Run::Equal(left_range, right_range)) => {
                tasks.push(DiffTask::Emit(DiffHunk::equal(left_range, right_range)));
            }
            Some(Run::Changed(left_range, right_range)) => {
                tasks.push(DiffTask::Emit(DiffHunk::changed(left_range, right_range)));
            }
            None => {}
        }
    }
    for step in steps {
        match step {
            Step::Equal(l, r) => {
                flush(&mut run, &mut tasks);
                run = Some(Run::Equal(l..l + 1, r..r + 1));
                left_cursor = l + 1;
                right_cursor = r + 1;
            }
            Step::Delete(l) => {
                if !matches!(run, Some(Run::Changed(_, _))) {
                    flush(&mut run, &mut tasks);
                    run = Some(Run::Changed(
                        left_cursor..left_cursor,
                        right_cursor..right_cursor,
                    ));
                }
                if let Some(Run::Changed(left_range, _)) = run.as_mut() {
                    left_range.end = l + 1;
                }
                left_cursor = l + 1;
            }
            Step::Insert(r) => {
                if !matches!(run, Some(Run::Changed(_, _))) {
                    flush(&mut run, &mut tasks);
                    run = Some(Run::Changed(
                        left_cursor..left_cursor,
                        right_cursor..right_cursor,
                    ));
                }
                if let Some(Run::Changed(_, right_range)) = run.as_mut() {
                    right_range.end = r + 1;
                }
                right_cursor = r + 1;
            }
        }
    }
    flush(&mut run, &mut tasks);
    tasks
}

/// Merges adjacent same-kind hunks and guarantees contiguous coverage of
/// `0..left_total` / `0..right_total` (any residual gap, which the
/// generators above never produce, is filled as one changed span).
fn merge_hunks(raw: Vec<DiffHunk>, left_total: usize, right_total: usize) -> Vec<DiffHunk> {
    let mut out: Vec<DiffHunk> = Vec::new();
    let mut left_cursor = TreeParaIdx(0);
    let mut right_cursor = TreeParaIdx(0);
    let push = |out: &mut Vec<DiffHunk>, hunk: DiffHunk| {
        if hunk.left_paras.is_empty() && hunk.right_paras.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            let last: &mut DiffHunk = last;
            if last.kind == hunk.kind
                && last.left_paras.end == hunk.left_paras.start
                && last.right_paras.end == hunk.right_paras.start
            {
                last.left_paras.end = hunk.left_paras.end;
                last.right_paras.end = hunk.right_paras.end;
                return;
            }
        }
        out.push(hunk);
    };

    for hunk in raw {
        if hunk.left_paras.start > left_cursor || hunk.right_paras.start > right_cursor {
            let gap = DiffHunk::changed(
                left_cursor.get()..hunk.left_paras.start.max(left_cursor).get(),
                right_cursor.get()..hunk.right_paras.start.max(right_cursor).get(),
            );
            push(&mut out, gap);
            left_cursor = left_cursor.max(hunk.left_paras.start);
            right_cursor = right_cursor.max(hunk.right_paras.start);
        }
        let mut hunk = hunk;
        if hunk.left_paras.start < left_cursor {
            hunk.left_paras.start = left_cursor;
        }
        if hunk.right_paras.start < right_cursor {
            hunk.right_paras.start = right_cursor;
        }
        if hunk.left_paras.end < hunk.left_paras.start {
            hunk.left_paras.end = hunk.left_paras.start;
        }
        if hunk.right_paras.end < hunk.right_paras.start {
            hunk.right_paras.end = hunk.right_paras.start;
        }
        // Re-derive the kind from the (possibly clamped) extents.
        hunk.kind = if hunk.left_paras.is_empty() && hunk.right_paras.is_empty() {
            continue;
        } else if hunk.kind == DiffKind::Equal {
            DiffKind::Equal
        } else if hunk.left_paras.is_empty() {
            DiffKind::Inserted
        } else if hunk.right_paras.is_empty() {
            DiffKind::Deleted
        } else {
            DiffKind::Modified
        };
        left_cursor = hunk.left_paras.end;
        right_cursor = hunk.right_paras.end;
        push(&mut out, hunk);
    }
    if left_cursor.get() < left_total || right_cursor.get() < right_total {
        push(
            &mut out,
            DiffHunk::changed(
                left_cursor.get()..left_total,
                right_cursor.get()..right_total,
            ),
        );
    }
    out
}
