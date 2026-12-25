//! Per-paragraph inline-annotation projection layer (Phase 3A Ruby seam).
//!
//! # Status: Pre-wiring Seam Only (Not Yet Active)
//! **現況僅為前置接縫：生產路徑一律僅產生 [`InlineRun::Plain`]（`ParagraphLayout::annotations`
//! 恆為 `None`、`LayoutKey::ruby_scale_permille` 恆為 `0`），Ruby 語法解析與旁註繪製尚未上線。**
//!
//! All production paths currently emit `Plain` only. Ruby syntax parsing and
//! side-annotation rendering are not yet active/shipped; [`InlineRun::Ruby`]
//! and its snapping/stepping/deletion helpers are exercised only in synthetic
//! unit tests via [`ProjectedParagraph::from_runs`].
//!
//! # Architecture Red Lines
//! - `DocHash`, `byte_len`, and `\n` paragraph splitting MUST always operate on
//!   normalized raw manuscript bytes and MUST NEVER pass through this module.
//! - `.index.tsv` (`# momoji-draft-index-v1`) stays unchanged at `v1` in Phase 3A.
//!   It is bumped to `v2` only when Ruby syntax is actually enabled and alters
//!   visible grapheme or genkō-yōshi cell counts.
//! - Phase 3A is strictly behavior-preserving: [`project_paragraph`] and
//!   [`InlineProjectionMode::Plain`] always emit [`InlineRun::Plain`], so
//!   character counts, genkō grids, line breaking, and golden frames remain
//!   100% bit-identical to pre-Phase-3A behavior.

#[cfg(test)]
use crate::writer::cjk_rules::grapheme_boundaries;
use crate::writer::cjk_rules::{next_cluster_end, prev_cluster_start, snap_to_cluster_boundary};
use std::borrow::Cow;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Controls how inline syntax inside a single paragraph body is projected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InlineProjectionMode {
    /// Treats all raw manuscript bytes as literal plain text (Phase 3A default).
    #[default]
    Plain,
}

/// One projected span inside a paragraph body, expressed in raw-byte offsets
/// relative to the start of that paragraph body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineRun {
    /// Literal visible text occupying `raw_range`.
    Plain { raw_range: Range<usize> },
    /// Reserved Ruby annotation span. `base_range` and `ruby_range` are both
    /// contained inside `raw_range` (raw-byte offsets relative to paragraph start).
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
enum RunStorage {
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

    /// Snaps a paragraph-relative raw byte offset to a valid editable grapheme
    /// cluster boundary, skipping non-editable Ruby markup/reading ranges
    /// (including across adjacent Ruby runs).
    pub fn snap_raw_offset_to_editable(&self, rel_byte: usize) -> usize {
        let mut offset = rel_byte.min(self.raw_text.len());
        if self.is_plain_identity() {
            return snap_to_cluster_boundary(self.raw_text, offset);
        }
        for run in self.runs() {
            match run {
                InlineRun::Plain { raw_range } => {
                    if offset >= raw_range.start && offset < raw_range.end {
                        let local = snap_to_cluster_boundary(
                            &self.raw_text[raw_range.clone()],
                            offset - raw_range.start,
                        );
                        return raw_range.start + local;
                    }
                }
                InlineRun::Ruby {
                    raw_range,
                    base_range,
                    ..
                } => {
                    if offset >= raw_range.start && offset < base_range.start {
                        offset = base_range.start;
                    }
                    if offset >= base_range.start && offset < base_range.end {
                        let local = snap_to_cluster_boundary(
                            &self.raw_text[base_range.clone()],
                            offset - base_range.start,
                        );
                        return base_range.start + local;
                    }
                    if offset >= base_range.end && offset < raw_range.end {
                        offset = raw_range.end;
                    }
                }
            }
        }
        offset
    }

    /// Steps one editable visible grapheme cluster forward or backward inside
    /// this paragraph, skipping non-editable Ruby delimiters and readings.
    /// Returns `None` when no further editable cluster exists in that direction.
    pub fn step_editable_cluster(&self, rel_byte: usize, forward: bool) -> Option<usize> {
        let pos = self.snap_raw_offset_to_editable(rel_byte);
        if self.is_plain_identity() {
            return if forward {
                (pos < self.raw_text.len()).then(|| next_cluster_end(self.raw_text, pos))
            } else {
                (pos > 0).then(|| prev_cluster_start(self.raw_text, pos))
            };
        }
        if forward {
            let next = self.iter_visible_clusters().find(|c| c.raw_start >= pos)?;
            Some(self.snap_raw_offset_to_editable(next.raw_end))
        } else {
            let prev = self
                .visible_clusters()
                .into_iter()
                .rfind(|c| c.raw_start < pos)?;
            Some(prev.raw_start)
        }
    }

    /// Normalizes a paragraph-relative deletion range against Ruby spans:
    /// - Boundary selections that touch only Ruby markup/reading bytes (not its
    ///   base text) are trimmed away so adjacent Ruby runs remain intact.
    /// - Strict proper sub-slices of a Ruby `base_range` stay inside that base
    ///   text (even if the snapped end reached `raw_range.end`).
    /// - Selections covering an entire Ruby base or crossing outside a Ruby
    ///   run while intersecting its base expand to remove the whole `raw_range`.
    pub fn normalize_deletion_range(&self, raw_range: Range<usize>) -> Range<usize> {
        let len = self.raw_text.len();
        let mut start = raw_range.start.min(len);
        let mut end = raw_range.end.min(len).max(start);
        if self.is_plain_identity() || start == end {
            return start..end;
        }
        // Pass 1: trim non-base-intersecting boundary delimiters.
        for run in self.runs() {
            if let InlineRun::Ruby {
                raw_range: r,
                base_range: b,
                ..
            } = run
            {
                if start < r.end && end > r.start {
                    if end <= b.start {
                        end = r.start.max(start);
                    } else if start >= b.end {
                        start = r.end.min(end);
                    }
                }
            }
        }
        if start >= end {
            return start..start;
        }
        // Pass 2: preserve proper base sub-slices; expand full-base / cross-boundary overlaps.
        for run in self.runs() {
            if let InlineRun::Ruby {
                raw_range: r,
                base_range: b,
                ..
            } = run
            {
                if start < r.end && end > r.start {
                    if start >= b.start && end <= r.end {
                        let eff_end = end.min(b.end);
                        if start > b.start || eff_end < b.end {
                            end = eff_end;
                        } else {
                            start = start.min(r.start);
                            end = end.max(r.end);
                        }
                    } else {
                        start = start.min(r.start);
                        end = end.max(r.end);
                    }
                }
            }
        }
        start..end
    }

    /// Returns the raw byte range deleted by a Backspace at `rel_byte`, or
    /// `None` when at the start of editable content in this paragraph.
    pub fn backspace_deletion_range(&self, rel_byte: usize) -> Option<Range<usize>> {
        let pos = self.snap_raw_offset_to_editable(rel_byte);
        if self.is_plain_identity() {
            return (pos > 0).then(|| prev_cluster_start(self.raw_text, pos)..pos);
        }
        let target = self
            .visible_clusters()
            .into_iter()
            .rfind(|c| c.raw_start < pos)?;
        Some(self.normalize_deletion_range(target.raw_start..target.raw_end))
    }

    /// Returns the raw byte range deleted by a Forward Delete at `rel_byte`, or
    /// `None` when at the end of editable content in this paragraph.
    pub fn forward_delete_range(&self, rel_byte: usize) -> Option<Range<usize>> {
        let pos = self.snap_raw_offset_to_editable(rel_byte);
        if self.is_plain_identity() {
            return (pos < self.raw_text.len()).then(|| pos..next_cluster_end(self.raw_text, pos));
        }
        let target = self.iter_visible_clusters().find(|c| c.raw_start >= pos)?;
        Some(self.normalize_deletion_range(target.raw_start..target.raw_end))
    }

    /// Returns editable cursor-stop offsets aligned with
    /// [`Self::snap_raw_offset_to_editable`] and [`Self::step_editable_cluster`],
    /// always ending with `raw_text.len()`.
    ///
    /// NOTE: These are cursor-stop positions, NOT cluster slice end offsets:
    /// for a trailing Ruby span like `｜漢字《かんじ》` (`raw.len() == 24`),
    /// the last cluster in [`Self::visible_clusters`] ends at `9`, whereas the
    /// trailing cursor stop here is `24`. In non-plain projections consecutive
    /// entries may span skipped markup/reading bytes, so callers MUST NOT slice
    /// `&raw_text[b[i]..b[i + 1]]`; use [`Self::visible_segments`] or
    /// [`Self::visible_clusters`] instead.
    #[cfg(test)]
    fn visible_cluster_boundaries(&self) -> Vec<usize> {
        if self.is_plain_identity() {
            return grapheme_boundaries(self.raw_text);
        }
        let mut boundaries = Vec::with_capacity(self.raw_text.len() / 3 + 1);
        for seg in self.visible_segments() {
            let run_bounds = grapheme_boundaries(seg.text);
            for &rel in run_bounds.iter().take(run_bounds.len().saturating_sub(1)) {
                boundaries.push(seg.raw_start + rel);
            }
        }
        boundaries.push(self.raw_text.len());
        boundaries
    }
}

/// Projects a single paragraph body using the default [`InlineProjectionMode::Plain`].
pub fn project_paragraph(para_body: &str) -> ProjectedParagraph<'_> {
    project_paragraph_with_mode(para_body, InlineProjectionMode::Plain)
}

/// Projects a single paragraph body under an explicit [`InlineProjectionMode`].
pub fn project_paragraph_with_mode(
    para_body: &str,
    mode: InlineProjectionMode,
) -> ProjectedParagraph<'_> {
    let storage = if para_body.is_empty() {
        RunStorage::Empty
    } else {
        RunStorage::Single(InlineRun::Plain {
            raw_range: 0..para_body.len(),
        })
    };
    ProjectedParagraph {
        raw_text: para_body,
        mode,
        runs: storage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_plain_projection_are_zero_copy_identity() {
        let empty = project_paragraph("");
        assert_eq!(empty.raw_text(), "");
        assert_eq!(empty.mode(), InlineProjectionMode::Plain);
        assert!(empty.runs().is_empty());
        assert!(!empty.has_ruby());
        assert!(empty.is_plain_identity());
        assert!(matches!(empty.visible_base_text(), Cow::Borrowed("")));
        assert_eq!(empty.visible_cluster_boundaries(), vec![0]);

        let text = "吾輩は猫である。";
        let projected = project_paragraph(text);
        assert_eq!(projected.raw_text(), text);
        assert_eq!(projected.runs().len(), 1);
        assert!(matches!(
            &projected.runs()[0],
            InlineRun::Plain { raw_range } if *raw_range == (0..text.len())
        ));
        assert!(!projected.has_ruby());
        assert!(projected.is_plain_identity());
        let visible = projected.visible_base_text();
        assert!(matches!(visible, Cow::Borrowed(_)));
        assert!(std::ptr::eq(visible.as_ptr(), text.as_ptr()));
        assert_eq!(projected.snap_raw_offset_to_editable(3), 3);
        assert_eq!(projected.snap_raw_offset_to_editable(999), text.len());
    }

    #[test]
    fn plain_visible_cluster_boundaries_match_cjk_rules() {
        let samples = [
            "",
            "abc",
            "か\u{3099}葛\u{E0100}👍\u{1F3FD}👨\u{200D}👩\u{200D}👧\u{200D}👦🇯🇵",
            "「あいう。」\r\n",
        ];
        for sample in samples {
            let projected = project_paragraph(sample);
            assert_eq!(
                projected.visible_cluster_boundaries(),
                grapheme_boundaries(sample),
                "sample={sample:?}"
            );
        }
    }

    #[test]
    fn ruby_runs_expose_base_ruby_snapping_and_boundaries() {
        // Synthetic markup matching future `｜漢字《かんじ》` shape.
        let raw = "前｜漢字《かんじ》後";
        let pre_end = "前".len();
        let raw_start = pre_end;
        let base_start = raw_start + "｜".len();
        let base_end = base_start + "漢字".len();
        let ruby_start = base_end + "《".len();
        let ruby_end = ruby_start + "かんじ".len();
        let raw_end = ruby_end + "》".len();

        let projected = ProjectedParagraph::from_runs(
            raw,
            InlineProjectionMode::Plain,
            vec![
                InlineRun::Plain {
                    raw_range: 0..pre_end,
                },
                InlineRun::Ruby {
                    raw_range: raw_start..raw_end,
                    base_range: base_start..base_end,
                    ruby_range: ruby_start..ruby_end,
                },
                InlineRun::Plain {
                    raw_range: raw_end..raw.len(),
                },
            ],
        );

        assert!(projected.has_ruby());
        assert!(!projected.is_plain_identity());
        assert_eq!(projected.runs()[1].base_text(raw), "漢字");
        assert_eq!(projected.runs()[1].ruby_text(raw), Some("かんじ"));
        assert_eq!(
            projected.visible_base_text(),
            Cow::Owned::<str>("前漢字後".to_string())
        );

        // Leading delimiter snaps to base start; reading/closing delimiter snaps to run end.
        assert_eq!(projected.snap_raw_offset_to_editable(raw_start), base_start);
        assert_eq!(
            projected.snap_raw_offset_to_editable(base_start + "漢".len()),
            base_start + "漢".len()
        );
        assert_eq!(projected.snap_raw_offset_to_editable(ruby_start), raw_end);
        assert_eq!(projected.snap_raw_offset_to_editable(ruby_end), raw_end);

        // Cluster boundaries cover only visible base glyphs plus trailing raw_text.len().
        assert_eq!(
            projected.visible_cluster_boundaries(),
            vec![0, base_start, base_start + "漢".len(), raw_end, raw.len(),]
        );
    }

    #[test]
    fn adjacent_plain_runs_count_as_plain_identity() {
        let raw = "あいうえ";
        let split = "あい".len();
        let projected = ProjectedParagraph::from_runs(
            raw,
            InlineProjectionMode::Plain,
            vec![
                InlineRun::Plain {
                    raw_range: 0..split,
                },
                InlineRun::Plain {
                    raw_range: split..raw.len(),
                },
            ],
        );
        assert!(!projected.has_ruby());
        assert!(projected.is_plain_identity());
        assert!(matches!(projected.visible_base_text(), Cow::Borrowed(_)));
    }

    fn make_single_ruby<'a>(
        raw: &'a str,
        pre: &str,
        base: &str,
        reading: &str,
        post: &str,
    ) -> ProjectedParagraph<'a> {
        let mut runs = Vec::new();
        let pre_end = pre.len();
        if pre_end > 0 {
            runs.push(InlineRun::Plain {
                raw_range: 0..pre_end,
            });
        }
        let base_start = pre_end + "｜".len();
        let base_end = base_start + base.len();
        let ruby_start = base_end + "《".len();
        let ruby_end = ruby_start + reading.len();
        let raw_end = ruby_end + "》".len();
        runs.push(InlineRun::Ruby {
            raw_range: pre_end..raw_end,
            base_range: base_start..base_end,
            ruby_range: ruby_start..ruby_end,
        });
        if !post.is_empty() {
            runs.push(InlineRun::Plain {
                raw_range: raw_end..raw.len(),
            });
        }
        ProjectedParagraph::from_runs(raw, InlineProjectionMode::Plain, runs)
    }

    #[test]
    fn visible_segments_and_clusters_skip_ruby_markup_and_preserve_raw_ranges() {
        let raw = "前｜漢字《かんじ》後";
        let projected = make_single_ruby(raw, "前", "漢字", "かんじ", "後");

        let segs: Vec<_> = projected.visible_segments().collect();
        assert_eq!(segs.len(), 3);
        assert_eq!(
            segs[0],
            VisibleSegment {
                raw_start: 0,
                raw_end: 3,
                text: "前"
            }
        );
        assert_eq!(
            segs[1],
            VisibleSegment {
                raw_start: 6,
                raw_end: 12,
                text: "漢字"
            }
        );
        assert_eq!(
            segs[2],
            VisibleSegment {
                raw_start: 27,
                raw_end: 30,
                text: "後"
            }
        );

        let clusters = projected.visible_clusters();
        assert_eq!(
            clusters,
            vec![
                VisibleCluster {
                    raw_start: 0,
                    raw_end: 3,
                    text: "前"
                },
                VisibleCluster {
                    raw_start: 6,
                    raw_end: 9,
                    text: "漢"
                },
                VisibleCluster {
                    raw_start: 9,
                    raw_end: 12,
                    text: "字"
                },
                VisibleCluster {
                    raw_start: 27,
                    raw_end: 30,
                    text: "後"
                },
            ]
        );
        assert_eq!(
            clusters.iter().map(|c| c.text).collect::<String>(),
            "前漢字後"
        );
    }

    #[test]
    fn snap_step_and_deletion_ranges_handle_ruby_and_adjacent_rubies() {
        let raw = "前｜漢字《かんじ》後";
        let projected = make_single_ruby(raw, "前", "漢字", "かんじ", "後");

        // Snapping at base_end (12) skips `《かんじ》` to 27.
        assert_eq!(projected.snap_raw_offset_to_editable(3), 6);
        assert_eq!(projected.snap_raw_offset_to_editable(12), 27);
        assert_eq!(projected.snap_raw_offset_to_editable(15), 27);
        assert_eq!(projected.snap_raw_offset_to_editable(30), 30);

        // Forward and backward stepping round-trip strictly over editable stops.
        let mut forward = vec![0usize];
        let mut cur = 0usize;
        while let Some(next) = projected.step_editable_cluster(cur, true) {
            forward.push(next);
            cur = next;
        }
        assert_eq!(forward, vec![0, 6, 9, 27, 30]);
        assert_eq!(projected.step_editable_cluster(30, true), None);

        let mut backward = vec![30usize];
        cur = 30;
        while let Some(prev) = projected.step_editable_cluster(cur, false) {
            backward.push(prev);
            cur = prev;
        }
        assert_eq!(backward, vec![30, 27, 9, 6, 0]);
        assert_eq!(projected.step_editable_cluster(0, false), None);

        // Deletion ranges.
        assert_eq!(projected.normalize_deletion_range(0..6), 0..3);
        assert_eq!(projected.normalize_deletion_range(9..12), 9..12);
        assert_eq!(projected.normalize_deletion_range(9..27), 9..12);
        assert_eq!(projected.normalize_deletion_range(6..12), 3..27);
        assert_eq!(projected.normalize_deletion_range(6..27), 3..27);
        assert_eq!(projected.normalize_deletion_range(3..6), 3..3);
        assert_eq!(projected.normalize_deletion_range(12..27), 27..27);
        assert_eq!(projected.backspace_deletion_range(0), None);
        assert_eq!(projected.backspace_deletion_range(27), Some(9..12));
        assert_eq!(projected.forward_delete_range(6), Some(6..9));
        assert_eq!(projected.forward_delete_range(30), None);

        // Adjacent Rubies: `｜漢《かん》｜字《じ》`.
        let adj = "｜漢《かん》｜字《じ》";
        let adj_proj = ProjectedParagraph::from_runs(
            adj,
            InlineProjectionMode::Plain,
            vec![
                InlineRun::Ruby {
                    raw_range: 0..18,
                    base_range: 3..6,
                    ruby_range: 9..15,
                },
                InlineRun::Ruby {
                    raw_range: 18..33,
                    base_range: 21..24,
                    ruby_range: 27..30,
                },
            ],
        );
        // Snapping from end of first base crosses both closing and next opening delimiters.
        assert_eq!(adj_proj.snap_raw_offset_to_editable(0), 3);
        assert_eq!(adj_proj.snap_raw_offset_to_editable(6), 21);
        assert_eq!(adj_proj.snap_raw_offset_to_editable(18), 21);
        assert_eq!(adj_proj.step_editable_cluster(3, true), Some(21));
        assert_eq!(adj_proj.step_editable_cluster(21, false), Some(3));
        assert_eq!(adj_proj.normalize_deletion_range(3..21), 0..18);
        assert_eq!(adj_proj.backspace_deletion_range(21), Some(0..18));
        assert_eq!(adj_proj.forward_delete_range(3), Some(0..18));
        assert_eq!(adj_proj.forward_delete_range(21), Some(18..33));

        // Empty-base Ruby run is skipped during snap and stepping.
        let empty_base = "前｜《るび》後";
        let eb_proj = make_single_ruby(empty_base, "前", "", "るび", "後");
        assert_eq!(eb_proj.snap_raw_offset_to_editable(3), 18);
        assert_eq!(eb_proj.step_editable_cluster(0, true), Some(18));
    }

    #[test]
    fn trailing_and_ruby_only_paragraphs_lock_cluster_spans_snapping_and_deletion() {
        // Ruby-only paragraph: `｜漢字《かんじ》` (len 24, base 3..9, ruby 12..21).
        let only = "｜漢字《かんじ》";
        assert_eq!(only.len(), 24);
        let only_proj = make_single_ruby(only, "", "漢字", "かんじ", "");
        let only_clusters = only_proj.visible_clusters();
        assert_eq!(
            only_clusters,
            vec![
                VisibleCluster {
                    raw_start: 3,
                    raw_end: 6,
                    text: "漢"
                },
                VisibleCluster {
                    raw_start: 6,
                    raw_end: 9,
                    text: "字"
                },
            ]
        );
        // Trailing cursor stop is raw_text.len() (24), distinct from last cluster raw_end (9).
        assert_eq!(only_clusters.last().unwrap().raw_end, 9);
        assert_eq!(only_proj.visible_cluster_boundaries(), vec![3, 6, 24]);

        for (raw_off, expected) in [
            (0, 3),
            (2, 3),
            (3, 3),
            (6, 6),
            (9, 24),
            (12, 24),
            (21, 24),
            (24, 24),
            (999, 24),
        ] {
            assert_eq!(
                only_proj.snap_raw_offset_to_editable(raw_off),
                expected,
                "only snap({raw_off})"
            );
        }

        let mut cur = only_proj.snap_raw_offset_to_editable(0);
        assert_eq!(cur, 3);
        let mut forward = vec![cur];
        while let Some(next) = only_proj.step_editable_cluster(cur, true) {
            forward.push(next);
            cur = next;
        }
        assert_eq!(forward, vec![3, 6, 24]);
        assert_eq!(only_proj.step_editable_cluster(24, true), None);

        let mut backward = vec![24usize];
        cur = 24;
        while let Some(prev) = only_proj.step_editable_cluster(cur, false) {
            backward.push(prev);
            cur = prev;
        }
        assert_eq!(backward, vec![24, 6, 3]);
        assert_eq!(only_proj.step_editable_cluster(3, false), None);

        assert_eq!(only_proj.backspace_deletion_range(24), Some(6..9));
        assert_eq!(only_proj.backspace_deletion_range(9), Some(6..9));
        assert_eq!(only_proj.backspace_deletion_range(6), Some(3..6));
        assert_eq!(only_proj.backspace_deletion_range(3), None);
        assert_eq!(only_proj.backspace_deletion_range(0), None);
        assert_eq!(only_proj.forward_delete_range(0), Some(3..6));
        assert_eq!(only_proj.forward_delete_range(3), Some(3..6));
        assert_eq!(only_proj.forward_delete_range(6), Some(6..9));
        assert_eq!(only_proj.forward_delete_range(9), None);
        assert_eq!(only_proj.forward_delete_range(24), None);
        assert_eq!(only_proj.normalize_deletion_range(6..24), 6..9);
        assert_eq!(only_proj.normalize_deletion_range(3..24), 0..24);
        assert_eq!(only_proj.normalize_deletion_range(9..24), 24..24);
        assert_eq!(only_proj.normalize_deletion_range(0..3), 0..0);

        // Trailing-Ruby paragraph: `前｜漢字《かんじ》` (len 27, plain 0..3, ruby 3..27, base 6..12).
        let trailing = "前｜漢字《かんじ》";
        assert_eq!(trailing.len(), 27);
        let trailing_proj = make_single_ruby(trailing, "前", "漢字", "かんじ", "");
        let trailing_clusters = trailing_proj.visible_clusters();
        assert_eq!(
            trailing_clusters,
            vec![
                VisibleCluster {
                    raw_start: 0,
                    raw_end: 3,
                    text: "前"
                },
                VisibleCluster {
                    raw_start: 6,
                    raw_end: 9,
                    text: "漢"
                },
                VisibleCluster {
                    raw_start: 9,
                    raw_end: 12,
                    text: "字"
                },
            ]
        );
        assert_eq!(trailing_clusters.last().unwrap().raw_end, 12);
        assert_eq!(
            trailing_proj.visible_cluster_boundaries(),
            vec![0, 6, 9, 27]
        );

        for (raw_off, expected) in [(0, 0), (3, 6), (6, 6), (9, 9), (12, 27), (15, 27), (27, 27)] {
            assert_eq!(
                trailing_proj.snap_raw_offset_to_editable(raw_off),
                expected,
                "trailing snap({raw_off})"
            );
        }

        let mut forward = vec![0usize];
        cur = 0;
        while let Some(next) = trailing_proj.step_editable_cluster(cur, true) {
            forward.push(next);
            cur = next;
        }
        assert_eq!(forward, vec![0, 6, 9, 27]);
        assert_eq!(trailing_proj.step_editable_cluster(27, true), None);

        let mut backward = vec![27usize];
        cur = 27;
        while let Some(prev) = trailing_proj.step_editable_cluster(cur, false) {
            backward.push(prev);
            cur = prev;
        }
        assert_eq!(backward, vec![27, 9, 6, 0]);
        assert_eq!(trailing_proj.step_editable_cluster(0, false), None);

        assert_eq!(trailing_proj.backspace_deletion_range(27), Some(9..12));
        assert_eq!(trailing_proj.backspace_deletion_range(12), Some(9..12));
        assert_eq!(trailing_proj.backspace_deletion_range(9), Some(6..9));
        assert_eq!(trailing_proj.backspace_deletion_range(6), Some(0..3));
        assert_eq!(trailing_proj.backspace_deletion_range(0), None);
        assert_eq!(trailing_proj.forward_delete_range(0), Some(0..3));
        assert_eq!(trailing_proj.forward_delete_range(3), Some(6..9));
        assert_eq!(trailing_proj.forward_delete_range(6), Some(6..9));
        assert_eq!(trailing_proj.forward_delete_range(9), Some(9..12));
        assert_eq!(trailing_proj.forward_delete_range(12), None);
        assert_eq!(trailing_proj.forward_delete_range(27), None);
        assert_eq!(trailing_proj.normalize_deletion_range(9..27), 9..12);
        assert_eq!(trailing_proj.normalize_deletion_range(6..27), 3..27);
        assert_eq!(trailing_proj.normalize_deletion_range(0..6), 0..3);
        assert_eq!(trailing_proj.normalize_deletion_range(12..27), 27..27);

        // Single-cluster trailing Ruby: `前｜漢《かん》` (len 21, plain 0..3, ruby 3..21, base 6..9).
        let single_trailing = "前｜漢《かん》";
        assert_eq!(single_trailing.len(), 21);
        let single_proj = make_single_ruby(single_trailing, "前", "漢", "かん", "");
        assert_eq!(single_proj.backspace_deletion_range(21), Some(3..21));
        assert_eq!(single_proj.forward_delete_range(6), Some(3..21));
        assert_eq!(single_proj.forward_delete_range(21), None);
    }

    #[test]
    #[should_panic(expected = "inline run")]
    fn from_runs_rejects_malformed_ranges_in_debug_and_release() {
        let raw = "あいう";
        let _ = ProjectedParagraph::from_runs(
            raw,
            InlineProjectionMode::Plain,
            vec![InlineRun::Plain { raw_range: 0..1 }],
        );
    }
}
