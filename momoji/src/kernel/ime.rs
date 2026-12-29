use crate::kernel::{PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode};
use std::path::PathBuf;

/// Language-neutral input-method preferences owned solely by `AppConfig.ime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImePrefs {
    /// `true` when the active IME converts into its primary native script
    /// (e.g., Japanese hiragana/kanji); `false` for direct ASCII passthrough.
    pub native_mode: bool,
    pub keyboard_layout: PhysicalKeyboardLayout,
    pub space_width_mode: SpaceWidthMode,
    pub vertical_arrow_mode: VerticalImeArrowMode,
}

impl Default for ImePrefs {
    fn default() -> Self {
        Self {
            native_mode: true,
            keyboard_layout: PhysicalKeyboardLayout::Us,
            space_width_mode: SpaceWidthMode::GenkoFullWidth,
            vertical_arrow_mode: VerticalImeArrowMode::StandardIme,
        }
    }
}

impl ImePrefs {
    pub fn mode_badge(self) -> &'static str {
        if self.native_mode {
            "あ"
        } else {
            "A"
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImePhase {
    Idle,
    PreEdit,
    InlineConvert,
    CandidateBar,
}

/// Byte span of one clause inside `ImeRenderState::inline_text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineClauseSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub is_focused: bool,
}

/// Language-neutral candidate item rendered in the candidate bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImeCandidate {
    pub surface: String,
    /// Phonetic reading associated with this candidate (e.g., hiragana `yomi` for Japanese IMEs).
    pub reading: String,
    pub note: Option<String>,
    pub is_learned: bool,
}

#[derive(Debug, Clone)]
pub struct ImeRenderState {
    pub phase: ImePhase,
    pub inline_text: String,
    pub inline_cursor_byte: usize,
    pub clause_spans: Vec<InlineClauseSpan>,
    pub active_candidates: Vec<ImeCandidate>,
    pub selected_candidate_index: usize,
}

impl ImeRenderState {
    pub fn idle() -> Self {
        Self {
            phase: ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        }
    }

    pub fn is_composing(&self) -> bool {
        self.phase != ImePhase::Idle && !self.inline_text.is_empty()
    }

    pub fn show_candidate_bar(&self) -> bool {
        self.phase == ImePhase::CandidateBar && !self.active_candidates.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeKeyOutcome {
    NotHandled,
    Consumed {
        commit_text: String,
        delete_before_chars: usize,
    },
}

impl ImeKeyOutcome {
    pub fn consumed_empty() -> Self {
        Self::Consumed {
            commit_text: String::new(),
            delete_before_chars: 0,
        }
    }

    pub fn consumed_commit(text: impl Into<String>) -> Self {
        Self::Consumed {
            commit_text: text.into(),
            delete_before_chars: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedMorpheme {
    pub surface: String,
    pub yomi: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedClause {
    pub surface: String,
    pub yomi: String,
    pub morphemes: Vec<CommittedMorpheme>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedConversion {
    pub surface: String,
    pub clauses: Vec<CommittedClause>,
}

/// Point-in-time snapshot of the learned-frequency state, taken on the
/// main thread and written by the background save worker. `Ready`
/// captures the exact bytes `flush_learning_now` would write plus the
/// store revision they belong to.
#[derive(Debug)]
pub enum LearningSaveSnapshot {
    Clean,
    NoBackingFile,
    Ready {
        revision: u64,
        unigram: Option<(PathBuf, Vec<u8>)>,
        bigram: Option<(PathBuf, Vec<u8>)>,
    },
}
