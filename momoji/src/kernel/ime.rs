use crate::kernel::{
    HardwareKeyStroke, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
    WritingDirection,
};
use std::fmt;
use std::ops::RangeInclusive;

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
    pub reading: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedClause {
    pub surface: String,
    pub reading: String,
    pub morphemes: Vec<CommittedMorpheme>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedConversion {
    pub surface: String,
    pub clauses: Vec<CommittedClause>,
}

/// Opaque point-in-time persistence task produced by an [`ImeLearningStore`]
/// on the main thread and executed on the background save worker.
///
/// The concrete file paths, serialization format, and atomic write mechanics
/// remain encapsulated inside the IME implementation so Layer 0 carries no
/// `std::io` or `PathBuf` details.
pub struct LearningSaveTask {
    revision: u64,
    write: Box<dyn FnOnce() -> Result<(), String> + Send>,
}

impl LearningSaveTask {
    pub fn new<F>(revision: u64, write: F) -> Self
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        Self {
            revision,
            write: Box::new(write),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn execute(self) -> Result<(), String> {
        (self.write)()
    }
}

impl fmt::Debug for LearningSaveTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LearningSaveTask")
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// Optional user-dictionary and learning persistence interface owned by an
/// [`ImeEngine`]. Implementations without persistent learning simply keep
/// [`ImeEngine::learning_store`] returning `None`.
pub trait ImeLearningStore {
    fn user_word_count(&self) -> usize;
    fn learned_count(&self) -> usize;
    fn is_learning_dirty(&self) -> bool;
    fn learning_revision(&self) -> u64;
    fn reload_user_dict(&mut self) -> usize;
    fn flush_learning_now(&mut self) -> Result<(), String>;
    fn prepare_learning_save(&mut self) -> Option<LearningSaveTask>;
    fn complete_learning_save(&mut self, saved_revision: u64);

    /// Optional test/replay seeding hook for unigram selection learning
    /// (retained for `momoji/tests/app_replay.rs`; production commits learn
    /// inside [`ImeEngine::handle_key`] / [`ImeEngine::pick_candidate_by_index`]).
    fn record_selection(&mut self, _reading: &str, _surface: &str) {}
    /// Optional test/replay seeding hook for bigram selection learning
    /// (retained for `momoji/tests/app_replay.rs`).
    fn record_bigram_selection(&mut self, _prev_context: &str, _reading: &str, _surface: &str) {}
}

/// Language-neutral input-method engine contract owned by `WriterApp`.
pub trait ImeEngine {
    fn phase(&self) -> ImePhase;
    fn render_state(&self) -> ImeRenderState;
    fn learning_enabled(&self) -> bool {
        false
    }

    /// Whether `stroke` unconditionally toggles/switches the IME input mode
    /// regardless of composition phase. Must share classification logic with
    /// [`Self::handle_key`].
    fn is_mode_toggle_key(&self, stroke: HardwareKeyStroke) -> bool;

    /// Whether `stroke` belongs to the IME control surface (mode toggle,
    /// transliteration, or dual-use conversion key). Must share classification
    /// logic with [`Self::handle_key`].
    fn is_ime_control_key(&self, stroke: HardwareKeyStroke, prefs: ImePrefs) -> bool;

    fn handle_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: &mut ImePrefs,
        writing_direction: WritingDirection,
        preceding_doc_text: &str,
        visible_page_range: Option<RangeInclusive<usize>>,
    ) -> ImeKeyOutcome;
    fn flush_and_commit_all(&mut self) -> String;
    fn discard_composition(&mut self) -> bool;
    fn pick_candidate_by_index(&mut self, idx: usize) -> Option<String>;
    fn focus_candidate_by_index(&mut self, idx: usize) -> bool;
    fn set_learning_enabled(&mut self, _enabled: bool) {}
    fn take_last_committed_conversion(&mut self) -> Option<CommittedConversion> {
        None
    }

    fn learning_store(&self) -> Option<&dyn ImeLearningStore> {
        None
    }
    fn learning_store_mut(&mut self) -> Option<&mut dyn ImeLearningStore> {
        None
    }
}
