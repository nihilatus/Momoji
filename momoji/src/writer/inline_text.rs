//! Per-paragraph inline-annotation projection layer (Phase 3A Ruby seam).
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

use crate::writer::cjk_rules::grapheme_boundaries;
use std::borrow::Cow;
use std::ops::Range;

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
    /// Debug builds verify that all ranges stay inside `0..=raw_text.len()`,
    /// advance monotonically without overlap, keep UTF-8 char boundaries, and
    /// contain `base_range` / `ruby_range` inside `raw_range`.
    pub fn from_runs(
        raw_text: &'a str,
        mode: InlineProjectionMode,
        mut runs: Vec<InlineRun>,
    ) -> Self {
        let len = raw_text.len();
        let mut prev_end = 0usize;
        for run in &runs {
            let raw = run.raw_range();
            debug_assert!(raw.start <= raw.end && raw.end <= len);
            debug_assert!(raw.start >= prev_end);
            debug_assert!(
                raw_text.is_char_boundary(raw.start) && raw_text.is_char_boundary(raw.end)
            );
            let base = run.base_range();
            debug_assert!(raw.start <= base.start && base.start <= base.end && base.end <= raw.end);
            debug_assert!(
                raw_text.is_char_boundary(base.start) && raw_text.is_char_boundary(base.end)
            );
            if let Some(ruby) = run.ruby_range() {
                debug_assert!(
                    raw.start <= ruby.start && ruby.start <= ruby.end && ruby.end <= raw.end
                );
                debug_assert!(
                    raw_text.is_char_boundary(ruby.start) && raw_text.is_char_boundary(ruby.end)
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

    /// Snaps a paragraph-relative raw byte offset out of non-editable Ruby
    /// markup/reading ranges into either the base text start or the run end.
    pub fn snap_raw_offset_to_editable(&self, rel_byte: usize) -> usize {
        let offset = rel_byte.min(self.raw_text.len());
        if self.is_plain_identity() {
            return offset;
        }
        for run in self.runs() {
            if let InlineRun::Ruby {
                raw_range,
                base_range,
                ..
            } = run
            {
                if offset >= raw_range.start && offset < base_range.start {
                    return base_range.start;
                }
                if offset > base_range.end && offset < raw_range.end {
                    return raw_range.end;
                }
            }
        }
        offset
    }

    /// Returns Extended Grapheme Cluster boundaries in paragraph-relative raw
    /// byte offsets for the visible base text, always ending with `raw_text.len()`.
    pub fn visible_cluster_boundaries(&self) -> Vec<usize> {
        if self.is_plain_identity() {
            return grapheme_boundaries(self.raw_text);
        }
        let mut boundaries = Vec::with_capacity(self.raw_text.len() / 3 + 1);
        for run in self.runs() {
            let base_range = run.base_range();
            let base_text = &self.raw_text[base_range.clone()];
            let run_bounds = grapheme_boundaries(base_text);
            for &rel in run_bounds.iter().take(run_bounds.len().saturating_sub(1)) {
                boundaries.push(base_range.start + rel);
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
}
