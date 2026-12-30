//! Pure read-only E-Ink dual-tab bottom-sheet widget for dictionary, synonym,
//! and homophone lookup (`LexiconOverlay`).
//!
//! Accepts borrowed view-model structs only; has zero dependency on
//! `crate::lexicon` or `crate::app` and holds no mutable state.

mod render;
mod thesaurus;

use crate::kernel::RectF;
use crate::locale::active as loc;

pub use render::render_lexicon_overlay;

/// Active tab of the dual-tab offline lexicon card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconTab {
    Dictionary,
    Thesaurus,
}

impl LexiconTab {
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Dictionary => Self::Thesaurus,
            Self::Thesaurus => Self::Dictionary,
        }
    }
}

/// Visual tag describing why a replacement candidate was suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconCandidateBadge {
    Synonym,
    Homophone,
}

impl LexiconCandidateBadge {
    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Synonym => loc::LEXICON_BADGE_SYNONYM,
            Self::Homophone => loc::LEXICON_BADGE_HOMOPHONE,
        }
    }
}

/// Borrowed view-model for a single dictionary entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexiconEntryView<'a> {
    pub reading: &'a str,
    pub brief_note: &'a str,
    pub definition: &'a str,
}

/// Borrowed view-model for a selectable synonym/homophone candidate row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexiconCandidateView<'a> {
    pub surface: &'a str,
    pub reading: &'a str,
    pub badge: LexiconCandidateBadge,
    pub note: &'a str,
}

/// Borrowed view-model for the active synonym group shown in the Thesaurus tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexiconSynonymGroupView<'a> {
    pub index: usize,
    pub total: usize,
    pub label: &'a str,
    pub usage_notes: &'a str,
}

/// Pure borrowed view-model rendered by [`render_lexicon_overlay`].
#[derive(Debug, Clone, Copy)]
pub struct LexiconOverlayView<'a> {
    pub query_word: &'a str,
    pub query_reading: Option<&'a str>,
    pub read_only: bool,
    pub active_tab: LexiconTab,
    pub dict_entry_count: usize,
    pub thesaurus_candidate_count: usize,
    pub entries: &'a [LexiconEntryView<'a>],
    pub dict_scroll_line: usize,
    pub active_group: Option<LexiconSynonymGroupView<'a>>,
    pub candidates: &'a [LexiconCandidateView<'a>],
    pub selected_index: usize,
    pub notes_scroll_line: usize,
}

/// Hit-test rectangle for one visible candidate row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LexiconCandidateRowLayout {
    pub candidate_index: usize,
    pub rect: RectF,
}

/// Cached geometry returned by [`render_lexicon_overlay`] for touch hit-testing
/// and scroll clamping.
#[derive(Debug, Clone, PartialEq)]
pub struct LexiconOverlayLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub dict_tab_btn: RectF,
    pub thesaurus_tab_btn: RectF,
    pub prev_group_btn: Option<RectF>,
    pub next_group_btn: Option<RectF>,
    pub prev_page_btn: Option<RectF>,
    pub next_page_btn: Option<RectF>,
    pub candidate_rows: Vec<LexiconCandidateRowLayout>,
    pub scroll_page_lines: usize,
    pub scroll_total_lines: usize,
}

/// Logical hit-test result for a tap while `LexiconOverlay` is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconTouchAction {
    Close,
    SelectTab(LexiconTab),
    PrevGroup,
    NextGroup,
    PrevPage,
    NextPage,
    SelectCandidate(usize),
    CardBackground,
    OutsideCard,
}

impl LexiconOverlayLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> LexiconTouchAction {
        if self.close_btn.contains(x, y) {
            return LexiconTouchAction::Close;
        }
        if self.dict_tab_btn.contains(x, y) {
            return LexiconTouchAction::SelectTab(LexiconTab::Dictionary);
        }
        if self.thesaurus_tab_btn.contains(x, y) {
            return LexiconTouchAction::SelectTab(LexiconTab::Thesaurus);
        }
        if self.prev_group_btn.is_some_and(|r| r.contains(x, y)) {
            return LexiconTouchAction::PrevGroup;
        }
        if self.next_group_btn.is_some_and(|r| r.contains(x, y)) {
            return LexiconTouchAction::NextGroup;
        }
        if self.prev_page_btn.is_some_and(|r| r.contains(x, y)) {
            return LexiconTouchAction::PrevPage;
        }
        if self.next_page_btn.is_some_and(|r| r.contains(x, y)) {
            return LexiconTouchAction::NextPage;
        }
        for row in &self.candidate_rows {
            if row.rect.contains(x, y) {
                return LexiconTouchAction::SelectCandidate(row.candidate_index);
            }
        }
        if self.card.contains(x, y) {
            LexiconTouchAction::CardBackground
        } else {
            LexiconTouchAction::OutsideCard
        }
    }
}
