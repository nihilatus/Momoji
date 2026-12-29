mod convert;
mod pre_edit;

use crate::ime::romaji;
use crate::ime::viterbi::{BunsetsuClause, ViterbiKkcEngine};
pub use crate::kernel::{
    CommittedClause, CommittedConversion, CommittedMorpheme, ImeKeyOutcome, ImePhase,
    ImeRenderState, InlineClauseSpan,
};
use crate::kernel::{
    HardwareKeyStroke, ImeEngine, ImePrefs, KeyCode, LearningSaveSnapshot, WritingDirection,
};
use std::io;
use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy)]
pub(super) enum TranslitCmd {
    Hiragana,
    FullKatakana,
    HalfKatakana,
    LatinCycle,
    KanaCycle,
}

pub struct JapaneseImeController {
    pub(in crate::ime) kkc_engine: ViterbiKkcEngine,
    pub(super) phase: ImePhase,
    pub(super) learning_enabled: bool,
    pub(super) hiragana_buf: String,
    pub(super) raw_romaji_buf: String,
    pub(super) pending_romaji: String,
    pub(super) latin_cycle_stage: usize,
    pub(super) clauses: Vec<BunsetsuClause>,
    pub(super) focused_clause_index: usize,
    pub(super) last_committed_conversion: Option<CommittedConversion>,
}

impl JapaneseImeController {
    pub fn new(kkc_engine: ViterbiKkcEngine) -> Self {
        Self {
            kkc_engine,
            phase: ImePhase::Idle,
            learning_enabled: true,
            hiragana_buf: String::new(),
            raw_romaji_buf: String::new(),
            pending_romaji: String::new(),
            latin_cycle_stage: 0,
            clauses: Vec::new(),
            focused_clause_index: 0,
            last_committed_conversion: None,
        }
    }

    pub fn take_last_committed_conversion(&mut self) -> Option<CommittedConversion> {
        self.last_committed_conversion.take()
    }

    pub fn phase(&self) -> ImePhase {
        self.phase
    }

    pub fn set_learning_enabled(&mut self, enabled: bool) {
        self.learning_enabled = enabled;
    }

    pub fn learning_enabled(&self) -> bool {
        self.learning_enabled
    }

    /// Discards any active composition straight back to [`ImePhase::Idle`]
    /// without returning committed text and without mutating `user_store`.
    /// Returns `true` iff any composition state was non-idle.
    pub fn discard_composition(&mut self) -> bool {
        self.last_committed_conversion = None;
        let was_active = self.phase != ImePhase::Idle
            || !self.hiragana_buf.is_empty()
            || !self.raw_romaji_buf.is_empty()
            || !self.pending_romaji.is_empty()
            || !self.clauses.is_empty();
        self.reset_buffers();
        was_active
    }

    #[cfg(test)]
    pub(crate) fn preedit_romaji_is_aligned_for_test(&self) -> bool {
        let (hiragana, pending) = pre_edit::replay_pre_edit_romaji(&self.raw_romaji_buf);
        hiragana == self.hiragana_buf && pending == self.pending_romaji
    }
}

#[cfg(test)]
pub(crate) fn convert_truncate_for_test(
    slot: &mut Option<CommittedConversion>,
    truncate_at: usize,
) {
    convert::truncate_committed_conversion(slot, truncate_at);
}

impl JapaneseImeController {
    pub fn render_state(&self) -> ImeRenderState {
        match self.phase {
            ImePhase::Idle => ImeRenderState::idle(),
            ImePhase::PreEdit => {
                let mut inline =
                    String::with_capacity(self.hiragana_buf.len() + self.pending_romaji.len());
                inline.push_str(&self.hiragana_buf);
                inline.push_str(&self.pending_romaji);
                let len = inline.len();
                let phase = if len == 0 {
                    ImePhase::Idle
                } else {
                    ImePhase::PreEdit
                };
                let spans = if len == 0 {
                    Vec::new()
                } else {
                    vec![InlineClauseSpan {
                        start_byte: 0,
                        end_byte: len,
                        is_focused: false,
                    }]
                };
                ImeRenderState {
                    phase,
                    inline_text: inline,
                    inline_cursor_byte: len,
                    clause_spans: spans,
                    active_candidates: Vec::new(),
                    selected_candidate_index: 0,
                }
            }
            ImePhase::InlineConvert | ImePhase::CandidateBar => {
                let mut inline = String::new();
                let mut spans = Vec::with_capacity(self.clauses.len());
                let mut cursor_byte = 0;
                for (idx, clause) in self.clauses.iter().enumerate() {
                    let start_byte = inline.len();
                    inline.push_str(clause.current_surface());
                    let end_byte = inline.len();
                    let is_focused = idx == self.focused_clause_index;
                    spans.push(InlineClauseSpan {
                        start_byte,
                        end_byte,
                        is_focused,
                    });
                    if is_focused {
                        cursor_byte = end_byte;
                    }
                }
                let active = self.clauses.get(self.focused_clause_index);
                ImeRenderState {
                    phase: self.phase,
                    inline_text: inline,
                    inline_cursor_byte: cursor_byte,
                    clause_spans: spans,
                    active_candidates: active.map(|c| c.candidates.clone()).unwrap_or_default(),
                    selected_candidate_index: active.map(|c| c.selected_index).unwrap_or(0),
                }
            }
        }
    }

    pub fn flush_and_commit_all(&mut self) -> String {
        self.last_committed_conversion = None;
        match self.phase {
            ImePhase::Idle => String::new(),
            ImePhase::PreEdit => {
                let mut flushed = self.hiragana_buf.clone();
                flushed.push_str(&romaji::flush_pending(&self.pending_romaji));
                self.reset_buffers();
                flushed
            }
            ImePhase::InlineConvert | ImePhase::CandidateBar => self.commit_converted_clauses(),
        }
    }

    pub fn pick_candidate_by_index(&mut self, absolute_idx: usize) -> Option<String> {
        self.last_committed_conversion = None;
        if self.phase != ImePhase::CandidateBar && self.phase != ImePhase::InlineConvert {
            return None;
        }
        let clause = self.clauses.get_mut(self.focused_clause_index)?;
        if absolute_idx >= clause.candidates.len() {
            return None;
        }
        clause.select_candidate(absolute_idx as isize);

        if self.focused_clause_index + 1 < self.clauses.len() {
            self.focused_clause_index += 1;
            self.phase = ImePhase::InlineConvert;
            Some(String::new())
        } else {
            Some(self.commit_converted_clauses())
        }
    }

    pub fn focus_candidate_by_index(&mut self, absolute_idx: usize) -> bool {
        if self.phase != ImePhase::CandidateBar && self.phase != ImePhase::InlineConvert {
            return false;
        }
        let Some(clause) = self.clauses.get_mut(self.focused_clause_index) else {
            return false;
        };
        if absolute_idx >= clause.candidates.len() {
            return false;
        }
        clause.select_candidate(absolute_idx as isize);
        self.phase = ImePhase::CandidateBar;
        true
    }

    pub fn handle_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: &mut ImePrefs,
        writing_direction: WritingDirection,
        preceding_doc_text: &str,
        visible_page_range: Option<RangeInclusive<usize>>,
    ) -> ImeKeyOutcome {
        self.last_committed_conversion = None;
        if is_mode_toggle_or_switch_stroke(stroke) {
            let flushed = if stroke.key == KeyCode::Kana && prefs.native_mode {
                String::new()
            } else {
                self.flush_and_commit_all()
            };
            prefs.native_mode = match stroke.key {
                KeyCode::Kana => true,
                KeyCode::Eisu => false,
                _ => !prefs.native_mode,
            };
            return ImeKeyOutcome::consumed_commit(flushed);
        }
        // Conditional dual-use for JIS Muhenkan / Henkan (Windows MS-IME / Mozc
        // convention, also supporting JIS keyboards whose thumb keys emit
        // Muhenkan/Henkan instead of Mac Eisu/Kana):
        // - Idle Muhenkan switches [あ] -> [A]; composing keeps KanaCycle.
        // - Idle Henkan in [A] switches [A] -> [あ]; composing keeps conversion.
        // Repeated presses when already in the target mode return NotHandled
        // so E-Ink avoids redundant refreshes and viewport resets.
        if self.phase == ImePhase::Idle && !stroke.ctrl && !stroke.alt {
            if stroke.key == KeyCode::Muhenkan {
                return if prefs.native_mode {
                    prefs.native_mode = false;
                    ImeKeyOutcome::consumed_empty()
                } else {
                    ImeKeyOutcome::NotHandled
                };
            }
            if stroke.key == KeyCode::Henkan {
                return if !prefs.native_mode {
                    prefs.native_mode = true;
                    ImeKeyOutcome::consumed_empty()
                } else {
                    ImeKeyOutcome::NotHandled
                };
            }
        }

        let snapshot_prefs = *prefs;
        match self.phase {
            ImePhase::Idle => self.handle_idle_key(stroke, snapshot_prefs, preceding_doc_text),
            ImePhase::PreEdit => self.handle_pre_edit_key(stroke, snapshot_prefs),
            ImePhase::InlineConvert | ImePhase::CandidateBar => self.handle_convert_key(
                stroke,
                snapshot_prefs,
                writing_direction,
                preceding_doc_text,
                visible_page_range,
            ),
        }
    }

    pub(super) fn reset_buffers(&mut self) {
        self.hiragana_buf.clear();
        self.raw_romaji_buf.clear();
        self.pending_romaji.clear();
        self.latin_cycle_stage = 0;
        self.clauses.clear();
        self.focused_clause_index = 0;
        self.phase = ImePhase::Idle;
    }
}

impl ImeEngine for JapaneseImeController {
    fn phase(&self) -> ImePhase {
        self.phase()
    }

    fn render_state(&self) -> ImeRenderState {
        self.render_state()
    }

    fn learning_enabled(&self) -> bool {
        self.learning_enabled()
    }

    fn user_word_count(&self) -> usize {
        self.kkc_engine.user_store.user_word_count()
    }

    fn learned_count(&self) -> usize {
        self.kkc_engine.user_store.learned_count()
    }

    fn is_learning_dirty(&self) -> bool {
        self.kkc_engine.user_store.is_learning_dirty()
    }

    fn learning_revision(&self) -> u64 {
        self.kkc_engine.user_store.learning_revision()
    }

    fn is_mode_toggle_key(&self, stroke: HardwareKeyStroke) -> bool {
        is_mode_toggle_or_switch_stroke(stroke)
    }

    fn is_ime_control_key(&self, stroke: HardwareKeyStroke, _prefs: ImePrefs) -> bool {
        is_ime_control_stroke(stroke)
    }

    fn handle_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: &mut ImePrefs,
        writing_direction: WritingDirection,
        preceding_doc_text: &str,
        visible_page_range: Option<RangeInclusive<usize>>,
    ) -> ImeKeyOutcome {
        self.handle_key(
            stroke,
            prefs,
            writing_direction,
            preceding_doc_text,
            visible_page_range,
        )
    }

    fn flush_and_commit_all(&mut self) -> String {
        self.flush_and_commit_all()
    }

    fn discard_composition(&mut self) -> bool {
        self.discard_composition()
    }

    fn pick_candidate_by_index(&mut self, idx: usize) -> Option<String> {
        self.pick_candidate_by_index(idx)
    }

    fn focus_candidate_by_index(&mut self, idx: usize) -> bool {
        self.focus_candidate_by_index(idx)
    }

    fn set_learning_enabled(&mut self, enabled: bool) {
        self.set_learning_enabled(enabled);
    }

    fn take_last_committed_conversion(&mut self) -> Option<CommittedConversion> {
        self.take_last_committed_conversion()
    }

    fn record_selection(&mut self, reading: &str, surface: &str) {
        self.kkc_engine
            .user_store
            .record_selection(reading, surface);
    }

    fn record_bigram_selection(&mut self, prev_context: &str, reading: &str, surface: &str) {
        self.kkc_engine
            .user_store
            .record_bigram_selection(prev_context, reading, surface);
    }

    fn reload_user_dict(&mut self) -> usize {
        self.kkc_engine.user_store.reload_user_dict()
    }

    fn flush_learning_now(&mut self) -> io::Result<()> {
        self.kkc_engine.user_store.flush_learning_now()
    }

    fn snapshot_learning_for_save(&self) -> LearningSaveSnapshot {
        self.kkc_engine.user_store.snapshot_learning_for_save()
    }

    fn complete_learning_save(&mut self, saved_revision: u64) {
        self.kkc_engine
            .user_store
            .complete_learning_save(saved_revision);
    }

    fn clear_learning_dirty_without_file(&mut self) {
        self.kkc_engine
            .user_store
            .clear_learning_dirty_without_file();
    }
}

fn is_mode_toggle_stroke(stroke: HardwareKeyStroke) -> bool {
    if stroke.key == KeyCode::ZenkakuHankaku {
        return true;
    }
    if stroke.ctrl && !stroke.alt && matches!(stroke.key, KeyCode::Space | KeyCode::Semicolon) {
        return true;
    }
    if stroke.alt && !stroke.ctrl && stroke.key == KeyCode::Grave {
        return true;
    }
    false
}

fn is_mode_toggle_or_switch_stroke(stroke: HardwareKeyStroke) -> bool {
    is_mode_toggle_stroke(stroke) || matches!(stroke.key, KeyCode::Kana | KeyCode::Eisu)
}

fn is_ime_control_stroke(stroke: HardwareKeyStroke) -> bool {
    is_mode_toggle_or_switch_stroke(stroke)
        || resolve_translit_cmd(stroke).is_some()
        || (!stroke.ctrl && !stroke.alt && stroke.key == KeyCode::Henkan)
}

pub(super) fn resolve_translit_cmd(stroke: HardwareKeyStroke) -> Option<TranslitCmd> {
    if stroke.alt {
        return None;
    }
    if !stroke.ctrl {
        return Some(match stroke.key {
            KeyCode::F6 => TranslitCmd::Hiragana,
            KeyCode::F7 => TranslitCmd::FullKatakana,
            KeyCode::F8 => TranslitCmd::HalfKatakana,
            KeyCode::F9 | KeyCode::F10 => TranslitCmd::LatinCycle,
            KeyCode::Muhenkan => TranslitCmd::KanaCycle,
            _ => return None,
        });
    }
    Some(match stroke.key {
        KeyCode::U => TranslitCmd::Hiragana,
        KeyCode::I => TranslitCmd::FullKatakana,
        KeyCode::K => TranslitCmd::HalfKatakana,
        KeyCode::P => TranslitCmd::LatinCycle,
        _ => return None,
    })
}
