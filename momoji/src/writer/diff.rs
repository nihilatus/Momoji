//! Phase 4C two-tier document diff.
//!
//! Tier 1 compares whole documents paragraph-by-paragraph over the
//! `\n`-separated [`crate::writer::ParagraphTree`] space using a Patience
//! diff over `(content_hash, body_len)` signatures (bodies are verified on
//! every candidate match, so a hash collision can never produce a false
//! anchor). Tier 2 compares a single pair of paragraph bodies at grapheme
//! granularity for the visible `Modified` paragraphs only.
//!
//! Both tiers are explicitly bounded: paragraph ranges without unique
//! anchors fall back to a size-capped LCS, and oversized anchorless ranges
//! degrade to a single `Modified` hunk instead of an unbounded O(N²) DP.
//! The inline tier likewise caps its LCS input and degrades to whole-range
//! marking, so no frame can stall on a mega-paragraph.

use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display, LruCache};
use crate::writer::paragraph_tree::ParagraphTree;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

/// Maximum number of remaining grapheme clusters on either side of an
/// inline diff before it degrades to whole-range marking.
pub const MAX_INLINE_DIFF_CLUSTERS: usize = 1024;

// The inline LCS table stores lengths up to `MAX_INLINE_DIFF_CLUSTERS`,
// so `u16` cells are always sufficient (worst case ~2 MiB transient).
const _: () = assert!(MAX_INLINE_DIFF_CLUSTERS <= u16::MAX as usize);

/// Cell budget for the paragraph-level bounded LCS fallback
/// (`fallback_tasks` only). The inline tier (`diff_paragraph_inline`) is
/// bounded separately by `MAX_INLINE_DIFF_CLUSTERS` and does not use this
/// budget.
const MAX_LCS_CELLS: usize = 262_144;

// `n * m <= MAX_LCS_CELLS` bounds the longest LCS by
// `min(n, m) <= floor(sqrt(MAX_LCS_CELLS)) = 512 <= u16::MAX`, so the
// Tier-1 table fits in `u16` cells.
const _: () = assert!((MAX_LCS_CELLS as u64) <= (u16::MAX as u64) * (u16::MAX as u64));

/// Maximum entries retained by [`InlineDiffCache`].
const MAX_INLINE_DIFF_CACHE_ENTRIES: usize = 64;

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

#[derive(Clone, Copy)]
struct InlineDiffPerf {
    left_bytes: usize,
    right_bytes: usize,
    left_clusters: usize,
    right_clusters: usize,
    left_rem: usize,
    right_rem: usize,
    degraded: bool,
}

thread_local! {
    static LAST_INLINE_PERF: Cell<Option<InlineDiffPerf>> = const { Cell::new(None) };
}

/// Small LRU cache of Tier-2 inline diffs so every frame does not
/// recompute `diff_paragraph_inline` for each visible `Modified`
/// paragraph. Interior mutability (`RefCell`) keeps the render
/// contexts `Copy`; rendering is main-thread only and the compute
/// closure never re-enters the cache.
#[derive(Debug, Default)]
pub struct InlineDiffCache {
    inner: RefCell<LruCache<InlineDiffKey, InlineDiffRanges>>,
    perf_hits_since_miss: Cell<u64>,
}

impl InlineDiffCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.borrow().is_empty()
    }

    pub fn clear(&self) {
        self.inner.borrow_mut().clear();
    }

    /// Returns the cached ranges for `key`, or computes, stores and
    /// returns them. `compute` runs only on a miss and never while the
    /// cache is borrowed.
    pub fn get_or_compute(
        &self,
        key: InlineDiffKey,
        compute: impl FnOnce() -> InlineDiffRanges,
    ) -> InlineDiffRanges {
        let perf = perf_debug_enabled();
        if let Some(hit) = self.inner.borrow_mut().get(&key) {
            if perf {
                self.perf_hits_since_miss
                    .set(self.perf_hits_since_miss.get().saturating_add(1));
            }
            return hit.clone();
        }
        if perf {
            LAST_INLINE_PERF.with(|c| c.set(None));
        }
        let t0 = perf.then(Instant::now);
        let computed = compute();
        let dur_us = t0.map(|s| duration_us(s.elapsed())).unwrap_or(0);
        let inline_stats = if perf {
            LAST_INLINE_PERF.with(|c| c.replace(None))
        } else {
            None
        };
        let cache_len = {
            let mut cache = self.inner.borrow_mut();
            while cache.len() >= MAX_INLINE_DIFF_CACHE_ENTRIES {
                if cache.remove_lru().is_none() {
                    break;
                }
            }
            cache.insert(key, computed.clone());
            cache.len()
        };
        if perf {
            let prev_hits = self.perf_hits_since_miss.replace(0);
            let (lb, rb, lc, rc, lr, rr, degraded) = match inline_stats {
                Some(s) => (
                    s.left_bytes,
                    s.right_bytes,
                    s.left_clusters,
                    s.right_clusters,
                    s.left_rem,
                    s.right_rem,
                    s.degraded,
                ),
                None => (key.2 as usize, key.5 as usize, 0, 0, 0, 0, false),
            };
            eprintln!(
                "[perf][diff][inline_miss] dur={} bytes={}/{} clusters={}/{} rem={}/{} degraded={} ranges={}/{} cache_len={} hits_since_last={}",
                perf_us_display(dur_us),
                lb,
                rb,
                lc,
                rc,
                lr,
                rr,
                degraded,
                computed.0.len(),
                computed.1.len(),
                cache_len,
                prev_hits,
            );
        }
        computed
    }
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
    pub left_paras: Range<usize>,
    pub right_paras: Range<usize>,
    pub kind: DiffKind,
}

impl DiffHunk {
    fn equal(left: Range<usize>, right: Range<usize>) -> Self {
        Self {
            left_paras: left,
            right_paras: right,
            kind: DiffKind::Equal,
        }
    }

    fn changed(left: Range<usize>, right: Range<usize>) -> Self {
        let kind = match (left.is_empty(), right.is_empty()) {
            (true, true) => DiffKind::Equal,
            (true, false) => DiffKind::Inserted,
            (false, true) => DiffKind::Deleted,
            (false, false) => DiffKind::Modified,
        };
        Self {
            left_paras: left,
            right_paras: right,
            kind,
        }
    }
}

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

fn source_range(hunk: &DiffHunk, from_left: bool) -> Range<usize> {
    if from_left {
        hunk.left_paras.clone()
    } else {
        hunk.right_paras.clone()
    }
}

fn other_range(hunk: &DiffHunk, from_left: bool) -> Range<usize> {
    if from_left {
        hunk.right_paras.clone()
    } else {
        hunk.left_paras.clone()
    }
}

fn diff_coverage_totals(hunks: &[DiffHunk]) -> (usize, usize) {
    if let Some(last) = hunks.last() {
        (last.left_paras.end, last.right_paras.end)
    } else {
        (0, 0)
    }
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
    // dp[i][j] over suffixes is avoided; use the classic prefix table.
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

    // Backtrack into forward ops: true = equal step, false = change step.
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
    let mut left_cursor = 0usize;
    let mut right_cursor = 0usize;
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
                left_cursor..hunk.left_paras.start.max(left_cursor),
                right_cursor..hunk.right_paras.start.max(right_cursor),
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
    if left_cursor < left_total || right_cursor < right_total {
        push(
            &mut out,
            DiffHunk::changed(left_cursor..left_total, right_cursor..right_total),
        );
    }
    out
}

/// Tier 2: grapheme-granularity inline diff of two paragraph bodies.
/// Returns changed byte ranges (merged, in body coordinates) for the left
/// and right body. Ranges always begin and end on grapheme cluster
/// boundaries (`grapheme_indices(true)`), so NFD/IVS/ZWJ/flag clusters are
/// never split. When the remaining clusters on either side exceed
/// [`MAX_INLINE_DIFF_CLUSTERS`], the whole remaining range of each
/// non-empty side is returned instead of running an LCS.
pub fn diff_paragraph_inline(
    left_body: &str,
    right_body: &str,
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let left_clusters: Vec<(usize, &str)> = left_body.grapheme_indices(true).collect();
    let right_clusters: Vec<(usize, &str)> = right_body.grapheme_indices(true).collect();
    let left_end = |idx: usize, clusters: &[(usize, &str)], body_len: usize| -> usize {
        clusters
            .get(idx + 1)
            .map(|&(start, _)| start)
            .unwrap_or(body_len)
    };

    // Strip common cluster prefix/suffix.
    let mut l = 0usize;
    let mut r = 0usize;
    while l < left_clusters.len()
        && r < right_clusters.len()
        && left_clusters[l].1 == right_clusters[r].1
    {
        l += 1;
        r += 1;
    }
    let mut l_end = left_clusters.len();
    let mut r_end = right_clusters.len();
    while l_end > l && r_end > r && left_clusters[l_end - 1].1 == right_clusters[r_end - 1].1 {
        l_end -= 1;
        r_end -= 1;
    }

    let left_rem = l_end - l;
    let right_rem = r_end - r;
    let degraded = left_rem > MAX_INLINE_DIFF_CLUSTERS || right_rem > MAX_INLINE_DIFF_CLUSTERS;
    if perf_debug_enabled() {
        LAST_INLINE_PERF.with(|c| {
            c.set(Some(InlineDiffPerf {
                left_bytes: left_body.len(),
                right_bytes: right_body.len(),
                left_clusters: left_clusters.len(),
                right_clusters: right_clusters.len(),
                left_rem,
                right_rem,
                degraded,
            }));
        });
    }
    if left_rem == 0 && right_rem == 0 {
        return (Vec::new(), Vec::new());
    }
    let left_range = || left_clusters[l].0..left_end(l_end - 1, &left_clusters, left_body.len());
    let right_range =
        || right_clusters[r].0..left_end(r_end - 1, &right_clusters, right_body.len());
    if degraded {
        return (
            if left_rem > 0 {
                vec![left_range()]
            } else {
                Vec::new()
            },
            if right_rem > 0 {
                vec![right_range()]
            } else {
                Vec::new()
            },
        );
    }

    // Bounded exact LCS over the remaining clusters. Cell values are LCS
    // lengths bounded by `MAX_INLINE_DIFF_CLUSTERS` (compile-time asserted
    // above), so `u16` suffices.
    let n = left_rem;
    let m = right_rem;
    let width = m + 1;
    let mut dp: Vec<u16> = vec![0; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * width + j] = if left_clusters[l + i].1 == right_clusters[r + j].1 {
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
        if left_clusters[l + i].1 == right_clusters[r + j].1 {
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

    // Merge consecutive change steps into byte ranges per side.
    let mut left_ranges: Vec<Range<usize>> = Vec::new();
    let mut right_ranges: Vec<Range<usize>> = Vec::new();
    let (mut li, mut rj) = (l, r);
    let mut change_left: Option<Range<usize>> = None;
    let mut change_right: Option<Range<usize>> = None;
    let mut flush = |change_left: &mut Option<Range<usize>>,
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
                flush(&mut change_left, &mut change_right);
                li += 1;
                rj += 1;
            }
            Step::LeftOnly => {
                let start = left_clusters[li].0;
                let end = left_end(li, &left_clusters, left_body.len());
                match &mut change_left {
                    Some(range) => range.end = end,
                    None => change_left = Some(start..end),
                }
                li += 1;
            }
            Step::RightOnly => {
                let start = right_clusters[rj].0;
                let end = left_end(rj, &right_clusters, right_body.len());
                match &mut change_right {
                    Some(range) => range.end = end,
                    None => change_right = Some(start..end),
                }
                rj += 1;
            }
        }
    }
    flush(&mut change_left, &mut change_right);
    (left_ranges, right_ranges)
}

/// Index of the hunk containing paragraph `para_idx` (source side selected
/// by `from_left`), found by binary search. Empty-source hunks (insertions
/// seen from the left, deletions from the right) contain no paragraph and
/// therefore never match a real index; callers needing a containing-or-next
/// answer should use [`map_para_across_diff`] / the navigation helpers.
pub fn diff_hunk_index_at(hunks: &[DiffHunk], from_left: bool, para_idx: usize) -> Option<usize> {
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
pub fn diff_kind_at(hunks: &[DiffHunk], from_left: bool, para_idx: usize) -> Option<DiffKind> {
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
/// that side is non-empty, and `0` when it is empty.
pub fn map_para_across_diff(hunks: &[DiffHunk], from_left: bool, para_idx: usize) -> usize {
    if hunks.is_empty() {
        return para_idx;
    }
    let (left_total, right_total) = diff_coverage_totals(hunks);
    let (source_total, other_total) = if from_left {
        (left_total, right_total)
    } else {
        (right_total, left_total)
    };
    let clamp_other = |idx: usize| -> usize {
        if other_total == 0 {
            0
        } else {
            idx.min(other_total - 1)
        }
    };

    if para_idx >= source_total {
        // At/past the source end (e.g. an insertion point at EOF): anchor
        // at the last valid other-side paragraph.
        return clamp_other(
            para_idx
                .min(other_total.saturating_sub(1))
                .max(hunks.last().map_or(0, |h| other_range(h, from_left).start)),
        );
    }

    if let Some(idx) = diff_hunk_index_at(hunks, from_left, para_idx) {
        let hunk = &hunks[idx];
        let source = source_range(hunk, from_left);
        let other = other_range(hunk, from_left);
        if other.is_empty() {
            return clamp_other(other.start);
        }
        if source.is_empty() {
            return clamp_other(other.start);
        }
        let offset = para_idx - source.start;
        let mapped = if hunk.kind == DiffKind::Equal {
            other.start + offset
        } else {
            // Proportional mapping inside a changed hunk.
            let source_len = source.end - source.start;
            let other_len = other.end - other.start;
            other.start + offset.saturating_mul(other_len) / source_len.max(1)
        };
        return clamp_other(mapped);
    }

    // Paragraph sits at an empty-source insertion/deletion anchor (or just
    // before the next hunk): map to the next hunk's other-side start.
    for hunk in hunks {
        let source = source_range(hunk, from_left);
        if source.is_empty() && source.start == para_idx {
            return clamp_other(other_range(hunk, from_left).start);
        }
        if source.start > para_idx {
            return clamp_other(other_range(hunk, from_left).start);
        }
    }
    clamp_other(other_total.saturating_sub(1))
}

/// Index of the next non-`Equal` hunk at or after paragraph `para_idx` on
/// the selected side: a hunk starting exactly at `para_idx` counts, a hunk
/// the paragraph lies strictly inside does not (the following diff is the
/// "next" one from there).
pub fn next_diff_hunk(hunks: &[DiffHunk], from_left: bool, para_idx: usize) -> Option<usize> {
    hunks.iter().position(|hunk| {
        hunk.kind != DiffKind::Equal && source_range(hunk, from_left).start >= para_idx
    })
}

/// Index of the previous non-`Equal` hunk ending at or before paragraph
/// `para_idx` on the selected side (so a paragraph at a hunk's first
/// paragraph resolves to the diff before it, and an insertion anchored
/// exactly at `para_idx` counts as previous).
pub fn prev_diff_hunk(hunks: &[DiffHunk], from_left: bool, para_idx: usize) -> Option<usize> {
    hunks.iter().rposition(|hunk| {
        hunk.kind != DiffKind::Equal && source_range(hunk, from_left).end <= para_idx
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn tree(text: &str) -> ParagraphTree {
        ParagraphTree::from_str(text)
    }

    fn assert_tiles(hunks: &[DiffHunk], left_total: usize, right_total: usize) {
        let mut left_cursor = 0usize;
        let mut right_cursor = 0usize;
        for hunk in hunks {
            assert_eq!(hunk.left_paras.start, left_cursor, "left gap at {hunk:?}");
            assert_eq!(
                hunk.right_paras.start, right_cursor,
                "right gap at {hunk:?}"
            );
            assert!(hunk.left_paras.end >= hunk.left_paras.start);
            assert!(hunk.right_paras.end >= hunk.right_paras.start);
            assert!(
                !(hunk.left_paras.is_empty() && hunk.right_paras.is_empty()),
                "empty hunk {hunk:?}"
            );
            match hunk.kind {
                DiffKind::Equal => assert_eq!(
                    hunk.left_paras.len(),
                    hunk.right_paras.len(),
                    "equal hunk must be 1:1 {hunk:?}"
                ),
                DiffKind::Inserted => assert!(hunk.left_paras.is_empty(), "{hunk:?}"),
                DiffKind::Deleted => assert!(hunk.right_paras.is_empty(), "{hunk:?}"),
                DiffKind::Modified => {
                    assert!(
                        !hunk.left_paras.is_empty() && !hunk.right_paras.is_empty(),
                        "{hunk:?}"
                    )
                }
            }
            left_cursor = hunk.left_paras.end;
            right_cursor = hunk.right_paras.end;
        }
        assert_eq!(left_cursor, left_total, "left units not fully covered");
        assert_eq!(right_cursor, right_total, "right units not fully covered");
    }

    fn kinds(hunks: &[DiffHunk]) -> Vec<DiffKind> {
        hunks.iter().map(|h| h.kind).collect()
    }

    #[test]
    fn patience_diff_handles_insert_delete_modify_and_empty_docs() {
        // Identical documents.
        let hunks = diff_paragraph_trees(&tree("一\n二\n三"), &tree("一\n二\n三"));
        assert_tiles(&hunks, 3, 3);
        assert_eq!(kinds(&hunks), vec![DiffKind::Equal]);

        // Empty vs empty (each tree has one empty paragraph).
        let hunks = diff_paragraph_trees(&tree(""), &tree(""));
        assert_tiles(&hunks, 1, 1);
        assert_eq!(kinds(&hunks), vec![DiffKind::Equal]);

        // Empty vs non-empty.
        let hunks = diff_paragraph_trees(&tree(""), &tree("本文"));
        assert_tiles(&hunks, 1, 1);
        assert_eq!(kinds(&hunks), vec![DiffKind::Modified]);

        // Completely different, same paragraph count: prefix/suffix strip
        // leaves the whole range; it must still tile both sides.
        let hunks = diff_paragraph_trees(&tree("甲\n乙\n丙"), &tree("子\n丑\n寅"));
        assert_tiles(&hunks, 3, 3);
        assert!(kinds(&hunks).iter().all(|k| *k != DiffKind::Equal));

        // Middle insert / delete / modify in one document pair. The
        // 丁 -> 挿入 substitution sits between the 丙 and 結 anchors with
        // no equal paragraph between the deletion and the insertion, so
        // the bounded LCS reports it as one Modified run (adjacent
        // delete+insert is indistinguishable from a substitution).
        let left = tree("序\n甲\n乙\n丙\n丁\n結");
        let right = tree("序\n甲\n乙改\n丙\n挿入\n結");
        let hunks = diff_paragraph_trees(&left, &right);
        assert_tiles(&hunks, 6, 6);
        assert_eq!(
            kinds(&hunks),
            vec![
                DiffKind::Equal,    // 序, 甲
                DiffKind::Modified, // 乙 -> 乙改
                DiffKind::Equal,    // 丙
                DiffKind::Modified, // 丁 -> 挿入
                DiffKind::Equal,    // 結
            ]
        );
        assert_eq!(diff_kind_at(&hunks, true, 2), Some(DiffKind::Modified));
        assert_eq!(diff_kind_at(&hunks, false, 4), Some(DiffKind::Modified));
        assert_eq!(diff_kind_at(&hunks, true, 4), Some(DiffKind::Modified));
        assert_eq!(diff_kind_at(&hunks, false, 0), Some(DiffKind::Equal));

        // Mapping: equal offsets and changed anchors.
        assert_eq!(map_para_across_diff(&hunks, true, 0), 0);
        assert_eq!(map_para_across_diff(&hunks, true, 3), 3); // 丙
        assert_eq!(map_para_across_diff(&hunks, false, 4), 4); // 挿入 -> 丁 slot
        assert_eq!(map_para_across_diff(&hunks, true, 4), 4); // 丁 -> 挿入 slot
        assert_eq!(map_para_across_diff(&hunks, true, 5), 5); // 結
        assert_eq!(map_para_across_diff(&hunks, false, 5), 5);

        // Navigation helpers.
        assert_eq!(next_diff_hunk(&hunks, true, 0), Some(1)); // Modified 乙
        assert_eq!(next_diff_hunk(&hunks, true, 2), Some(1)); // at its start
        assert_eq!(next_diff_hunk(&hunks, true, 3), Some(3)); // Modified 丁/挿入
        assert_eq!(next_diff_hunk(&hunks, true, 5), None);
        assert_eq!(prev_diff_hunk(&hunks, true, 5), Some(3));
        assert_eq!(prev_diff_hunk(&hunks, true, 2), None);

        // Pure insertion and pure deletion, isolated by equal anchors.
        let hunks = diff_paragraph_trees(&tree("一\n二\n三"), &tree("一\n二\n挿入\n三"));
        assert_tiles(&hunks, 3, 4);
        assert_eq!(
            kinds(&hunks),
            vec![DiffKind::Equal, DiffKind::Inserted, DiffKind::Equal]
        );
        assert_eq!(diff_kind_at(&hunks, false, 2), Some(DiffKind::Inserted));
        assert_eq!(map_para_across_diff(&hunks, false, 2), 2); // insertion anchor
        assert_eq!(map_para_across_diff(&hunks, true, 2), 3); // 三 after insert

        let hunks = diff_paragraph_trees(&tree("一\n二\n三\n四"), &tree("一\n二\n四"));
        assert_tiles(&hunks, 4, 3);
        assert_eq!(
            kinds(&hunks),
            vec![DiffKind::Equal, DiffKind::Deleted, DiffKind::Equal]
        );
        assert_eq!(diff_kind_at(&hunks, true, 2), Some(DiffKind::Deleted));
        assert_eq!(map_para_across_diff(&hunks, true, 2), 2); // deletion anchor
        assert_eq!(map_para_across_diff(&hunks, true, 3), 2); // 四

        // Repeated empty lines (non-unique bodies exercise the LCS fallback).
        let hunks = diff_paragraph_trees(&tree("甲\n\n\n乙"), &tree("甲\n\n乙"));
        assert_tiles(&hunks, 4, 3);
        assert!(kinds(&hunks).contains(&DiffKind::Deleted));
        assert_eq!(map_para_across_diff(&hunks, true, 3), 2); // 乙

        // Trailing-newline difference: the terminal empty paragraph.
        let hunks = diff_paragraph_trees(&tree("甲\n"), &tree("甲"));
        assert_tiles(&hunks, 2, 1);
        assert_eq!(kinds(&hunks), vec![DiffKind::Equal, DiffKind::Deleted]);
        let hunks = diff_paragraph_trees(&tree("甲"), &tree("甲\n"));
        assert_tiles(&hunks, 1, 2);
        assert_eq!(kinds(&hunks), vec![DiffKind::Equal, DiffKind::Inserted]);

        // Reordered unique paragraphs: patience anchors keep the longest
        // increasing run; the moved paragraph shows as delete+insert.
        let hunks = diff_paragraph_trees(&tree("一\n二\n三\n四"), &tree("一\n三\n二\n四"));
        assert_tiles(&hunks, 4, 4);
        assert!(kinds(&hunks).contains(&DiffKind::Deleted));
        assert!(kinds(&hunks).contains(&DiffKind::Inserted));
    }

    #[test]
    fn inline_diff_handles_cjk_graphemes_and_caps_mega_paragraph() {
        // NFD kana, IVS, ZWJ emoji and flag clusters must never be split:
        // every returned boundary must be a grapheme boundary of its body.
        let left_nfd = "か\u{3099}";
        let left = format!("前{left_nfd}葛\u{E0100}👨\u{200D}👩🇯🇵後");
        let right = format!("前{left_nfd}葛\u{E0100}👨\u{200D}👩🇯🇵X後");
        let (left_ranges, right_ranges) = diff_paragraph_inline(&left, &right);
        assert!(left_ranges.is_empty(), "left ranges {left_ranges:?}");
        assert_eq!(right_ranges.len(), 1);
        let range = &right_ranges[0];
        assert_eq!(&right[range.clone()], "X");
        for (body, ranges) in [(&left, &left_ranges), (&right, &right_ranges)] {
            let boundaries: Vec<usize> = body
                .grapheme_indices(true)
                .map(|(idx, _)| idx)
                .chain([body.len()])
                .collect();
            for range in ranges.iter() {
                assert!(boundaries.contains(&range.start), "start splits cluster");
                assert!(boundaries.contains(&range.end), "end splits cluster");
            }
        }

        // Pure insertion inside a cluster sequence keeps neighbours intact.
        let (l, r) = diff_paragraph_inline("あか\u{3099}う", "あか\u{3099}挿う");
        assert!(l.is_empty());
        assert_eq!(r.len(), 1);
        assert_eq!(&"あか\u{3099}挿う"[r[0].clone()], "挿");

        // Identical bodies: no ranges.
        let (l, r) = diff_paragraph_inline("同じ本文です", "同じ本文です");
        assert!(l.is_empty() && r.is_empty());

        // > MAX_INLINE_DIFF_CLUSTERS remaining clusters: whole remainder,
        // no LCS, and the call returns immediately (no hang).
        let big_left = "あ".repeat(2_000);
        let big_right = format!("{}XXXXX", "い".repeat(2_000));
        let started = Instant::now();
        let (l, r) = diff_paragraph_inline(&big_left, &big_right);
        assert!(started.elapsed() < std::time::Duration::from_millis(200));
        assert_eq!(l, vec![0..big_left.len()]);
        assert_eq!(r, vec![0..big_right.len()]);

        // A mega paragraph whose change is small (common prefix strips the
        // bulk first) still diffs precisely.
        let mut left_mega = "あ".repeat(2_000);
        left_mega.push('終');
        let mut right_mega = "あ".repeat(2_000);
        right_mega.push_str("変終");
        let (l, r) = diff_paragraph_inline(&left_mega, &right_mega);
        assert!(l.is_empty());
        assert_eq!(r.len(), 1);
        assert_eq!(&right_mega[r[0].clone()], "変");
    }

    #[test]
    fn inline_diff_cache_hits_evicts_lru_and_diffs_beyond_old_cluster_cap() {
        use std::cell::Cell;

        let cache = InlineDiffCache::new();
        let key = |n: u64| (n, n + 100, 3, n + 200, n + 300, 3);
        let compute_calls = Cell::new(0usize);

        let first = cache.get_or_compute(key(1), || {
            compute_calls.set(compute_calls.get() + 1);
            diff_paragraph_inline("あいう", "あいXう")
        });
        assert_eq!(first, diff_paragraph_inline("あいう", "あいXう"));
        assert_eq!(compute_calls.get(), 1);

        // A hit returns the same ranges without running the closure.
        let hit = cache.get_or_compute(key(1), || {
            compute_calls.set(99);
            (Vec::new(), Vec::new())
        });
        assert_eq!(hit, first);
        assert_eq!(compute_calls.get(), 1);

        // Fill to capacity (key(1) was just touched, so key(2) is LRU),
        // then one more insert must evict key(2) only.
        for n in 2..=super::MAX_INLINE_DIFF_CACHE_ENTRIES as u64 {
            cache.get_or_compute(key(n), || (Vec::new(), Vec::new()));
        }
        assert_eq!(cache.len(), super::MAX_INLINE_DIFF_CACHE_ENTRIES);
        // Touching key(1) makes it most-recently-used again, so the next
        // insert evicts key(2) instead.
        let k1_retouched = Cell::new(false);
        cache.get_or_compute(key(1), || {
            k1_retouched.set(true);
            (Vec::new(), Vec::new())
        });
        assert!(!k1_retouched.get());
        cache.get_or_compute(key(65), || (Vec::new(), Vec::new()));
        assert_eq!(cache.len(), super::MAX_INLINE_DIFF_CACHE_ENTRIES);

        let k1_recomputed = Cell::new(false);
        let k1_hit = cache.get_or_compute(key(1), || {
            k1_recomputed.set(true);
            (Vec::new(), Vec::new())
        });
        assert_eq!(k1_hit, first);
        assert!(!k1_recomputed.get(), "recently touched key(1) must survive");

        let k2_recomputed = Cell::new(false);
        cache.get_or_compute(key(2), || {
            k2_recomputed.set(true);
            (Vec::new(), Vec::new())
        });
        assert!(k2_recomputed.get(), "LRU key(2) must have been evicted");

        cache.clear();
        assert!(cache.is_empty());

        // Two edits separated by 700 unchanged clusters: after
        // prefix/suffix stripping 702 clusters remain, which fell back
        // to whole-paragraph marking under the old 512 cap but stays
        // fine-grained under the 1,024 cap.
        let middle = "あ".repeat(700);
        let left = format!("x{middle}x");
        let right = format!("y{middle}y");
        let (l, r) = diff_paragraph_inline(&left, &right);
        let tail = 1 + middle.len();
        assert_eq!(l, vec![0..1, tail..tail + 1]);
        assert_eq!(r, vec![0..1, tail..tail + 1]);
    }

    #[test]
    fn diff_million_char_scale_performance_sanity() {
        let mut left_paras: Vec<String> = Vec::with_capacity(20_000);
        for i in 0..20_000 {
            left_paras.push(format!(
                "本文{i} {}",
                "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ".repeat(2)
            ));
        }
        let mut right_paras = left_paras.clone();
        right_paras[100] = "本文100 改稿済みの段落です".to_string();
        right_paras.insert(5_000, "挿入された段落".to_string());
        right_paras.remove(10_000); // original 9999 (shifted by the insert)
        right_paras[15_000] = "本文15000 改稿済みの段落です".to_string();
        // Insert+delete above cancel out for later originals. The modify
        // target stays clear of the appended tail so each of the six edits
        // remains its own hunk.
        right_paras[18_000] = "本文18000 改稿済みの段落です".to_string();
        right_paras.push("末尾に追加された段落".to_string());

        let left_text = left_paras.join("\n");
        let right_text = right_paras.join("\n");
        assert!(
            left_text.chars().count() >= 1_000_000,
            "chars={}",
            left_text.chars().count()
        );
        let left = tree(&left_text);
        let right = tree(&right_text);
        assert_eq!(left.para_count(), 20_000);
        assert_eq!(right.para_count(), 20_001);

        let started = Instant::now();
        let hunks = diff_paragraph_trees(&left, &right);
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "20k-paragraph diff took {elapsed:?}"
        );
        eprintln!("20,000-paragraph diff elapsed: {elapsed:?}");
        assert_tiles(&hunks, 20_000, 20_001);
        let diff_count = hunks.iter().filter(|h| h.kind != DiffKind::Equal).count();
        assert_eq!(diff_count, 6, "hunks: {:?}", kinds(&hunks));

        // Spot mappings across every edit kind.
        assert_eq!(map_para_across_diff(&hunks, true, 100), 100);
        assert_eq!(map_para_across_diff(&hunks, true, 5_000), 5_001);
        assert_eq!(map_para_across_diff(&hunks, false, 5_000), 5_000);
        assert_eq!(map_para_across_diff(&hunks, true, 9_999), 10_000);
        assert_eq!(map_para_across_diff(&hunks, true, 15_000), 15_000);
        assert_eq!(map_para_across_diff(&hunks, true, 18_000), 18_000);
        assert_eq!(map_para_across_diff(&hunks, true, 19_999), 19_999);
        assert_eq!(map_para_across_diff(&hunks, false, 20_000), 19_999);
        assert_eq!(diff_kind_at(&hunks, true, 100), Some(DiffKind::Modified));
        assert_eq!(diff_kind_at(&hunks, false, 5_000), Some(DiffKind::Inserted));
        assert_eq!(diff_kind_at(&hunks, true, 9_999), Some(DiffKind::Deleted));
    }
}
