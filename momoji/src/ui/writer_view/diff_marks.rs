use crate::writer::{DiffKind, LayoutParaIdx};
use std::ops::Range;

/// Per-layout-paragraph diff mark painted in pure black/white:
/// `Inserted` = 4px solid side bar, `Deleted` = double-line side bar,
/// `Modified` = 2px side bar plus 2px inline underlines (horizontal) /
/// left guide lines (vertical, Japanese 左傍線 style, opposite right-side ruby).
/// For `Modified` paragraphs, `inline_ranges` are changed byte ranges clipped
/// to this layout paragraph's body (a `\n` paragraph may be split into several
/// layout paragraphs by lone `\r`, so ranges are intersected beforehand in
/// `app/display/frame_prep.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParaDiffMark {
    pub kind: DiffKind,
    pub inline_ranges: Vec<Range<usize>>,
}

/// Precomputed, read-only diff marks for every visible layout paragraph of one
/// [`crate::writer::PreparedWindow`], indexed relative to `first_para_idx`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedDiffMarks {
    first_para_idx: LayoutParaIdx,
    marks: Vec<Option<ParaDiffMark>>,
}

impl PreparedDiffMarks {
    pub fn new(first_para_idx: LayoutParaIdx, marks: Vec<Option<ParaDiffMark>>) -> Self {
        Self {
            first_para_idx,
            marks,
        }
    }

    pub fn mark_for_para(&self, para_idx: LayoutParaIdx) -> Option<&ParaDiffMark> {
        let offset = para_idx.offset_from(self.first_para_idx)?;
        self.marks.get(offset)?.as_ref()
    }
}
