//! Data model, invariant validator, and read-only views for [`ProjectedParagraph`].

use super::InlineProjectionMode;
use crate::writer::cjk_rules::grapheme_boundaries;
use std::borrow::Cow;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// One projected span inside a paragraph body, expressed in raw-byte offsets
/// relative to the start of that paragraph body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineRun {
    /// Literal visible text occupying `raw_range`.
    Plain { raw_range: Range<usize> },
    /// Explicit Ruby annotation span (`｜base《ruby》`). `base_range` and
    /// `ruby_range` are both contained inside `raw_range` (raw-byte offsets
    /// relative to paragraph start).
    Ruby {
        raw_range: Range<usize>,
        base_range: Range<usize>,
        ruby_range: Range<usize>,
    },
}

impl InlineRun {
    pub fn raw_range(&self) -> Range<usize> {
        match self {
            Self::Plain { raw_range } | Self::Ruby { raw_range, .. } => raw_range.clone(),
        }
    }

    pub fn base_range(&self) -> Range<usize> {
        match self {
            Self::Plain { raw_range } => raw_range.clone(),
            Self::Ruby { base_range, .. } => base_range.clone(),
        }
    }

    pub fn ruby_range(&self) -> Option<Range<usize>> {
        match self {
            Self::Plain { .. } => None,
            Self::Ruby { ruby_range, .. } => Some(ruby_range.clone()),
        }
    }

    pub fn is_ruby(&self) -> bool {
        matches!(self, Self::Ruby { .. })
    }

    pub fn base_text<'a>(&self, para_body: &'a str) -> &'a str {
        &para_body[self.base_range()]
    }

    pub fn ruby_text<'a>(&self, para_body: &'a str) -> Option<&'a str> {
        self.ruby_range().map(|range| &para_body[range])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RunStorage {
    Empty,
    Single(InlineRun),
    Multiple(Vec<InlineRun>),
}

/// One contiguous visible text segment inside a projected paragraph, carrying
/// both its slice and its original paragraph-relative raw byte span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleSegment<'a> {
    pub raw_start: usize,
    pub raw_end: usize,
    pub text: &'a str,
}

impl VisibleSegment<'_> {
    pub fn raw_range(&self) -> Range<usize> {
        self.raw_start..self.raw_end
    }
}

/// One visible Extended Grapheme Cluster inside a projected paragraph, paired
/// with its exact paragraph-relative raw byte span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleCluster<'a> {
    pub raw_start: usize,
    pub raw_end: usize,
    pub text: &'a str,
}

impl VisibleCluster<'_> {
    pub fn raw_range(&self) -> Range<usize> {
        self.raw_start..self.raw_end
    }
}

enum VisibleSegmentsState<'r, 'a> {
    Done,
    Single(Option<VisibleSegment<'a>>),
    Runs {
        raw_text: &'a str,
        runs: std::slice::Iter<'r, InlineRun>,
    },
}

/// Zero-allocation iterator over contiguous visible base segments of a
/// [`ProjectedParagraph`].
pub struct VisibleSegmentsIter<'r, 'a> {
    state: VisibleSegmentsState<'r, 'a>,
}

impl<'a> Iterator for VisibleSegmentsIter<'_, 'a> {
    type Item = VisibleSegment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.state {
            VisibleSegmentsState::Done => None,
            VisibleSegmentsState::Single(seg) => seg.take(),
            VisibleSegmentsState::Runs { raw_text, runs } => {
                for run in runs {
                    let base = run.base_range();
                    if base.start < base.end {
                        return Some(VisibleSegment {
                            raw_start: base.start,
                            raw_end: base.end,
                            text: &raw_text[base],
                        });
                    }
                }
                None
            }
        }
    }
}

/// Projected view of one paragraph body aligned strictly to its raw bytes.
///
/// The common single-plain-run case (`Empty` / `Single`) performs zero heap
/// allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedParagraph<'a> {
    raw_text: &'a str,
    mode: InlineProjectionMode,
    runs: RunStorage,
}

impl<'a> ProjectedParagraph<'a> {
    pub(super) fn from_storage(
        raw_text: &'a str,
        mode: InlineProjectionMode,
        runs: RunStorage,
    ) -> Self {
        Self {
            raw_text,
            mode,
            runs,
        }
    }

    /// Builds a projection from pre-parsed runs aligned to `raw_text`.
    ///
    /// Always verifies (in both Debug and Release builds) that all ranges stay
    /// inside `0..=raw_text.len()`, advance monotonically without overlap, keep
    /// UTF-8 char boundaries, and contain `base_range` / `ruby_range` inside
    /// `raw_range`.
    pub fn from_runs(
        raw_text: &'a str,
        mode: InlineProjectionMode,
        mut runs: Vec<InlineRun>,
    ) -> Self {
        let len = raw_text.len();
        let mut prev_end = 0usize;
        for run in &runs {
            let raw = run.raw_range();
            assert!(
                raw.start <= raw.end && raw.end <= len,
                "inline run raw_range {raw:?} out of bounds for len {len}"
            );
            assert!(
                raw.start >= prev_end,
                "inline run raw_range {raw:?} overlaps or precedes {prev_end}"
            );
            assert!(
                raw_text.is_char_boundary(raw.start) && raw_text.is_char_boundary(raw.end),
                "inline run raw_range {raw:?} not on UTF-8 char boundaries"
            );
            let base = run.base_range();
            assert!(
                raw.start <= base.start && base.start <= base.end && base.end <= raw.end,
                "inline run base_range {base:?} not contained in raw_range {raw:?}"
            );
            assert!(
                raw_text.is_char_boundary(base.start) && raw_text.is_char_boundary(base.end),
                "inline run base_range {base:?} not on UTF-8 char boundaries"
            );
            if let Some(ruby) = run.ruby_range() {
                assert!(
                    raw.start <= ruby.start && ruby.start <= ruby.end && ruby.end <= raw.end,
                    "inline run ruby_range {ruby:?} not contained in raw_range {raw:?}"
                );
                assert!(
                    raw_text.is_char_boundary(ruby.start) && raw_text.is_char_boundary(ruby.end),
                    "inline run ruby_range {ruby:?} not on UTF-8 char boundaries"
                );
            }
            prev_end = raw.end;
        }
        let storage = match runs.len() {
            0 => RunStorage::Empty,
            1 => RunStorage::Single(runs.pop().expect("len == 1")),
            _ => RunStorage::Multiple(runs),
        };
        Self {
            raw_text,
            mode,
            runs: storage,
        }
    }

    pub fn raw_text(&self) -> &'a str {
        self.raw_text
    }

    pub fn mode(&self) -> InlineProjectionMode {
        self.mode
    }

    pub fn runs(&self) -> &[InlineRun] {
        match &self.runs {
            RunStorage::Empty => &[],
            RunStorage::Single(run) => std::slice::from_ref(run),
            RunStorage::Multiple(runs) => runs.as_slice(),
        }
    }

    pub fn has_ruby(&self) -> bool {
        self.runs().iter().any(InlineRun::is_ruby)
    }

    /// Returns `true` when the projection carries no Ruby spans and every byte
    /// of `raw_text` is covered contiguously by plain runs.
    pub fn is_plain_identity(&self) -> bool {
        if self.has_ruby() {
            return false;
        }
        let mut covered = 0usize;
        for run in self.runs() {
            let raw = run.raw_range();
            if raw.start != covered {
                return false;
            }
            covered = raw.end;
        }
        covered == self.raw_text.len()
    }

    /// Returns the [`InlineRun::Ruby`] containing or touching `rel_byte`.
    /// Priority: strictly containing > starting at (forward affinity for
    /// adjacent Rubies) > ending at.
    pub fn ruby_run_at(&self, rel_byte: usize) -> Option<&InlineRun> {
        let mut starting = None;
        let mut ending = None;
        for run in self.runs() {
            if let InlineRun::Ruby { raw_range, .. } = run {
                if raw_range.start < rel_byte && rel_byte < raw_range.end {
                    return Some(run);
                }
                if raw_range.start == rel_byte && starting.is_none() {
                    starting = Some(run);
                }
                if raw_range.end == rel_byte && ending.is_none() {
                    ending = Some(run);
                }
            }
        }
        starting.or(ending)
    }

    /// Returns the visible base text (excluding Ruby markup/readings).
    /// Borrows `raw_text` with zero allocation in the plain identity case.
    pub fn visible_base_text(&self) -> Cow<'a, str> {
        if self.is_plain_identity() {
            return Cow::Borrowed(self.raw_text);
        }
        let mut out = String::with_capacity(self.raw_text.len());
        for run in self.runs() {
            out.push_str(run.base_text(self.raw_text));
        }
        Cow::Owned(out)
    }

    /// Iterates contiguous visible base text segments without heap allocation.
    pub fn visible_segments(&self) -> VisibleSegmentsIter<'_, 'a> {
        let state = if self.is_plain_identity() {
            if self.raw_text.is_empty() {
                VisibleSegmentsState::Done
            } else {
                VisibleSegmentsState::Single(Some(VisibleSegment {
                    raw_start: 0,
                    raw_end: self.raw_text.len(),
                    text: self.raw_text,
                }))
            }
        } else {
            VisibleSegmentsState::Runs {
                raw_text: self.raw_text,
                runs: self.runs().iter(),
            }
        };
        VisibleSegmentsIter { state }
    }

    /// Iterates visible Extended Grapheme Clusters paired with their exact
    /// paragraph-relative raw byte ranges.
    pub fn iter_visible_clusters(&self) -> impl Iterator<Item = VisibleCluster<'a>> + '_ {
        self.visible_segments().flat_map(|seg| {
            seg.text.grapheme_indices(true).map(move |(rel, text)| {
                let raw_start = seg.raw_start + rel;
                VisibleCluster {
                    raw_start,
                    raw_end: raw_start + text.len(),
                    text,
                }
            })
        })
    }

    /// Collects all visible Extended Grapheme Clusters with their exact raw
    /// byte spans. Empty paragraphs perform zero heap allocation.
    pub fn visible_clusters(&self) -> Vec<VisibleCluster<'a>> {
        if self.raw_text.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.raw_text.len() / 3 + 1);
        out.extend(self.iter_visible_clusters());
        out
    }

    /// Returns editable caret-stop raw offsets forming a strict 1-to-1
    /// bijection with the `N + 1` visual caret positions of
    /// [`Self::visible_base_text`], enforcing the External Boundary Stop
    /// Invariant:
    /// - Before the first cluster of a Ruby base: `raw_range.start` (outside `｜`).
    /// - After the last cluster of a Ruby base: `raw_range.end` (outside `》`).
    /// - Internal cluster boundaries strictly inside `base_range` remain valid.
    ///
    /// NOTE: These are cursor-stop positions, NOT cluster slice end offsets;
    /// callers MUST NOT slice `&raw_text[stops[i]..stops[i + 1]]`. Use
    /// [`Self::visible_segments`] or [`Self::visible_clusters`] for slicing.
    pub fn editable_caret_stops(&self) -> Vec<usize> {
        if self.is_plain_identity() {
            return grapheme_boundaries(self.raw_text);
        }
        let mut stops = Vec::with_capacity(self.raw_text.len() / 3 + 1);
        for run in self.runs() {
            match run {
                InlineRun::Plain { raw_range } => {
                    for (rel, _) in self.raw_text[raw_range.clone()].grapheme_indices(true) {
                        stops.push(raw_range.start + rel);
                    }
                }
                InlineRun::Ruby {
                    raw_range,
                    base_range,
                    ..
                } => {
                    if !base_range.is_empty() {
                        stops.push(raw_range.start);
                        for (rel, _) in self.raw_text[base_range.clone()]
                            .grapheme_indices(true)
                            .skip(1)
                        {
                            stops.push(base_range.start + rel);
                        }
                    }
                }
            }
        }
        stops.push(self.raw_text.len());
        stops
    }

    /// Maps a visible cluster's `raw_start` to the editable caret stop
    /// immediately before it (`raw_range.start` when starting a Ruby base).
    /// O(1) for plain identity paragraphs and O(log R) when Ruby runs exist.
    pub fn caret_before_cluster(&self, cluster_raw_start: usize) -> usize {
        if self.is_plain_identity() {
            return cluster_raw_start;
        }
        let runs = self.runs();
        let idx = runs.partition_point(|run| run.raw_range().end <= cluster_raw_start);
        if let Some(InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        }) = runs.get(idx)
        {
            if cluster_raw_start == base_range.start {
                return raw_range.start;
            }
        }
        cluster_raw_start
    }

    /// Maps a visible cluster's `raw_end` to the editable caret stop
    /// immediately after it (`raw_range.end` when ending a Ruby base).
    /// O(1) for plain identity paragraphs and O(log R) when Ruby runs exist.
    pub fn caret_after_cluster(&self, cluster_raw_end: usize) -> usize {
        if self.is_plain_identity() {
            return cluster_raw_end;
        }
        let runs = self.runs();
        let idx = runs.partition_point(|run| run.raw_range().end < cluster_raw_end);
        if let Some(InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        }) = runs.get(idx)
        {
            if cluster_raw_end == base_range.end {
                return raw_range.end;
            }
        }
        cluster_raw_end
    }
}
