//! Pure read-only E-Ink card widget for Daqian Zhuyin reverse lookup
//! (`ZhuyinLookup`).
//!
//! Accepts borrowed view-model structs only; has zero dependency on
//! `crate::lexicon` or `crate::app` and holds no mutable state.

mod render;

use crate::kernel::RectF;

pub use render::render_zhuyin_overlay;

/// Borrowed view-model for one ranked Japanese word candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZhuyinCandidateView<'a> {
    pub surface: &'a str,
    pub reading: &'a str,
    pub brief_note: &'a str,
    pub has_okurigana: bool,
    pub in_lexicon: bool,
    pub tone_exact: bool,
}

/// Pure borrowed view-model rendered by [`render_zhuyin_overlay`].
#[derive(Debug, Clone, Copy)]
pub struct ZhuyinOverlayView<'a> {
    pub zhuyin_display: &'a str,
    pub invalid_active: bool,
    pub index_available: bool,
    pub read_only: bool,
    pub candidates: &'a [ZhuyinCandidateView<'a>],
    pub selected_index: usize,
}

/// Hit-test rectangle for one visible candidate row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZhuyinCandidateRowLayout {
    pub candidate_index: usize,
    pub rect: RectF,
}

/// Cached geometry returned by [`render_zhuyin_overlay`] for touch hit-testing
/// and page stepping.
#[derive(Debug, Clone, PartialEq)]
pub struct ZhuyinOverlayLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub clear_btn: Option<RectF>,
    pub lexicon_btn: Option<RectF>,
    pub prev_page_btn: Option<RectF>,
    pub next_page_btn: Option<RectF>,
    pub candidate_rows: Vec<ZhuyinCandidateRowLayout>,
    pub visible_rows: usize,
}

/// Logical hit-test result for a tap while `ZhuyinLookup` is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZhuyinTouchAction {
    Close,
    ClearInput,
    OpenLexicon,
    PrevPage,
    NextPage,
    SelectCandidate(usize),
    CardBackground,
    OutsideCard,
}

impl ZhuyinOverlayLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> ZhuyinTouchAction {
        if self.close_btn.contains(x, y) {
            return ZhuyinTouchAction::Close;
        }
        if self.clear_btn.is_some_and(|r| r.contains(x, y)) {
            return ZhuyinTouchAction::ClearInput;
        }
        if self.lexicon_btn.is_some_and(|r| r.contains(x, y)) {
            return ZhuyinTouchAction::OpenLexicon;
        }
        if self.prev_page_btn.is_some_and(|r| r.contains(x, y)) {
            return ZhuyinTouchAction::PrevPage;
        }
        if self.next_page_btn.is_some_and(|r| r.contains(x, y)) {
            return ZhuyinTouchAction::NextPage;
        }
        for row in &self.candidate_rows {
            if row.rect.contains(x, y) {
                return ZhuyinTouchAction::SelectCandidate(row.candidate_index);
            }
        }
        if self.card.contains(x, y) {
            ZhuyinTouchAction::CardBackground
        } else {
            ZhuyinTouchAction::OutsideCard
        }
    }
}
