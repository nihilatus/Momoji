use crate::ime::key_layout::{
    resolve_printable_char, HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
    VerticalImeArrowMode,
};
use crate::ime::mozc_dict::PosRole;
use crate::ime::romaji;
use crate::ime::user_dict::MOZC_POS_GENERAL_NOUN;
use crate::ime::viterbi::{
    hiragana_to_half_katakana, hiragana_to_katakana, to_full_width_ascii, BunsetsuClause,
    CandidateMeta, KkcCandidate, LearnedMorpheme, ViterbiKkcEngine,
};
use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WritingDirection {
    Horizontal,
    VerticalRl,
}

impl WritingDirection {
    pub fn jp_short(self) -> &'static str {
        match self {
            Self::Horizontal => "横",
            Self::VerticalRl => "縦",
        }
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::VerticalRl => "vertical",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        if s.trim().eq_ignore_ascii_case("horizontal") {
            Some(Self::Horizontal)
        } else if s.trim().eq_ignore_ascii_case("vertical") {
            Some(Self::VerticalRl)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImePrefs {
    pub japanese_mode: bool,
    pub keyboard_layout: PhysicalKeyboardLayout,
    pub space_width_mode: SpaceWidthMode,
    pub vertical_arrow_mode: VerticalImeArrowMode,
}

impl Default for ImePrefs {
    fn default() -> Self {
        Self {
            japanese_mode: true,
            keyboard_layout: PhysicalKeyboardLayout::Us,
            space_width_mode: SpaceWidthMode::GenkoFullWidth,
            vertical_arrow_mode: VerticalImeArrowMode::StandardIme,
        }
    }
}

impl ImePrefs {
    pub fn mode_badge(self) -> &'static str {
        if self.japanese_mode {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineClauseSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub is_focused: bool,
}

#[derive(Debug, Clone)]
pub struct ImeRenderState {
    pub phase: ImePhase,
    pub inline_text: String,
    pub inline_cursor_byte: usize,
    pub clause_spans: Vec<InlineClauseSpan>,
    pub active_candidates: Vec<KkcCandidate>,
    pub selected_candidate_index: usize,
}

impl ImeRenderState {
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
    fn consumed_empty() -> Self {
        Self::Consumed {
            commit_text: String::new(),
            delete_before_chars: 0,
        }
    }

    fn consumed_commit(text: impl Into<String>) -> Self {
        Self::Consumed {
            commit_text: text.into(),
            delete_before_chars: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum TranslitCmd {
    Hiragana,
    FullKatakana,
    HalfKatakana,
    LatinCycle,
    KanaCycle,
}

pub struct JapaneseImeController {
    pub kkc_engine: ViterbiKkcEngine,
    phase: ImePhase,
    hiragana_buf: String,
    raw_romaji_buf: String,
    pending_romaji: String,
    latin_cycle_stage: usize,
    clauses: Vec<BunsetsuClause>,
    focused_clause_index: usize,
}

impl JapaneseImeController {
    pub fn new(kkc_engine: ViterbiKkcEngine) -> Self {
        Self {
            kkc_engine,
            phase: ImePhase::Idle,
            hiragana_buf: String::new(),
            raw_romaji_buf: String::new(),
            pending_romaji: String::new(),
            latin_cycle_stage: 0,
            clauses: Vec::new(),
            focused_clause_index: 0,
        }
    }

    pub fn phase(&self) -> ImePhase {
        self.phase
    }

    #[cfg(test)]
    pub(crate) fn preedit_romaji_is_aligned_for_test(&self) -> bool {
        let (hiragana, pending) = replay_pre_edit_romaji(&self.raw_romaji_buf);
        hiragana == self.hiragana_buf && pending == self.pending_romaji
    }

    pub fn render_state(&self) -> ImeRenderState {
        match self.phase {
            ImePhase::Idle => ImeRenderState {
                phase: ImePhase::Idle,
                inline_text: String::new(),
                inline_cursor_byte: 0,
                clause_spans: Vec::new(),
                active_candidates: Vec::new(),
                selected_candidate_index: 0,
            },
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
        if is_mode_toggle_stroke(stroke) {
            let flushed = self.flush_and_commit_all();
            prefs.japanese_mode = !prefs.japanese_mode;
            return ImeKeyOutcome::consumed_commit(flushed);
        }
        if matches!(stroke.key, KeyCode::Kana | KeyCode::KatakanaHiragana) {
            let flushed = if !prefs.japanese_mode {
                self.flush_and_commit_all()
            } else {
                String::new()
            };
            prefs.japanese_mode = true;
            return ImeKeyOutcome::consumed_commit(flushed);
        }
        if stroke.key == KeyCode::Eisu {
            let flushed = self.flush_and_commit_all();
            prefs.japanese_mode = false;
            return ImeKeyOutcome::consumed_commit(flushed);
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

    fn handle_idle_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: ImePrefs,
        preceding_doc_text: &str,
    ) -> ImeKeyOutcome {
        if stroke.ctrl || stroke.alt {
            return ImeKeyOutcome::NotHandled;
        }
        if stroke.key == KeyCode::Space {
            if !prefs.japanese_mode {
                return ImeKeyOutcome::consumed_commit(" ");
            }
            let use_full = match prefs.space_width_mode {
                SpaceWidthMode::GenkoFullWidth => !stroke.shift,
                SpaceWidthMode::MarkdownHalfWidth => stroke.shift,
            };
            return ImeKeyOutcome::consumed_commit(if use_full { "\u{3000}" } else { " " });
        }
        if stroke.key == KeyCode::Enter {
            return ImeKeyOutcome::consumed_commit("\n");
        }

        let Some(ch) = resolve_printable_char(stroke, prefs.keyboard_layout) else {
            return ImeKeyOutcome::NotHandled;
        };

        if !prefs.japanese_mode {
            return ImeKeyOutcome::consumed_commit(ch.to_string());
        }
        if ch.is_ascii_digit() {
            return ImeKeyOutcome::consumed_commit(ch.to_string());
        }
        if ch.is_ascii_alphabetic() {
            self.phase = ImePhase::PreEdit;
            self.latin_cycle_stage = 0;
            self.raw_romaji_buf.push(ch);
            let res = romaji::feed("", ch, "");
            self.hiragana_buf.push_str(&res.committed_kana);
            self.pending_romaji = res.new_pending;
            return ImeKeyOutcome::consumed_empty();
        }

        let punct = romaji::feed("", ch, preceding_doc_text);
        ImeKeyOutcome::Consumed {
            commit_text: format!("{}{}", punct.committed_kana, punct.new_pending),
            delete_before_chars: punct.replace_prev_chars,
        }
    }

    fn handle_pre_edit_key(&mut self, stroke: HardwareKeyStroke, prefs: ImePrefs) -> ImeKeyOutcome {
        if let Some(cmd) = resolve_translit_cmd(stroke) {
            self.apply_pre_edit_transliteration(cmd);
            return ImeKeyOutcome::consumed_empty();
        }
        if stroke.ctrl || stroke.alt {
            return ImeKeyOutcome::NotHandled;
        }

        match stroke.key {
            KeyCode::Escape => {
                self.reset_buffers();
                return ImeKeyOutcome::consumed_empty();
            }
            KeyCode::Backspace => {
                if !self.pending_romaji.is_empty() {
                    self.pending_romaji.pop();
                    self.raw_romaji_buf.pop();
                } else if !self.hiragana_buf.is_empty() {
                    let (replayed_hira, replayed_pend) =
                        replay_pre_edit_romaji(&self.raw_romaji_buf);
                    let aligned =
                        replayed_hira == self.hiragana_buf && replayed_pend == self.pending_romaji;
                    let unit = if aligned {
                        last_committed_romaji_unit(&self.raw_romaji_buf)
                    } else {
                        None
                    };
                    if let Some((start, committed_chars, replaced_chars)) = unit {
                        self.raw_romaji_buf.truncate(start);
                        let (mut hiragana, mut pending) =
                            replay_pre_edit_romaji(&self.raw_romaji_buf);
                        if replaced_chars == 0 && !pending.is_empty() {
                            let mut remaining = self.hiragana_buf.clone();
                            for _ in 0..committed_chars {
                                remaining.pop();
                            }
                            // A trailing doubled consonant or `n` represented one or more
                            // already-visible っ/ん before this deletion. Canonicalize
                            // that residue so replay(raw) still exactly reproduces it.
                            let canonical = if pending == "n"
                                && remaining == format!("{}ん", hiragana)
                            {
                                Some((pending.len(), "n'".to_string()))
                            } else if pending.len() == 1
                                && self.raw_romaji_buf.ends_with(pending.as_str())
                            {
                                let b = pending.as_bytes()[0];
                                let run_len = self
                                    .raw_romaji_buf
                                    .as_bytes()
                                    .iter()
                                    .rev()
                                    .take_while(|&&x| x == b)
                                    .count();
                                let prefix_raw =
                                    &self.raw_romaji_buf[..self.raw_romaji_buf.len() - run_len];
                                let (prefix_hira, prefix_pend) = replay_pre_edit_romaji(prefix_raw);
                                if prefix_pend.is_empty()
                                    && remaining
                                        == format!("{}{}", prefix_hira, "っ".repeat(run_len))
                                {
                                    Some((run_len, "xtu".repeat(run_len)))
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            if let Some((trim_len, replacement)) = canonical {
                                let new_len = self.raw_romaji_buf.len() - trim_len;
                                self.raw_romaji_buf.truncate(new_len);
                                self.raw_romaji_buf.push_str(&replacement);
                                (hiragana, pending) = replay_pre_edit_romaji(&self.raw_romaji_buf);
                            }
                        }
                        self.hiragana_buf = hiragana;
                        self.pending_romaji = pending;
                    } else {
                        self.hiragana_buf.pop();
                        self.raw_romaji_buf.pop();
                    }
                }
                if self.hiragana_buf.is_empty() && self.pending_romaji.is_empty() {
                    self.reset_buffers();
                }
                return ImeKeyOutcome::consumed_empty();
            }
            KeyCode::Enter => {
                let mut committed = self.hiragana_buf.clone();
                committed.push_str(&romaji::flush_pending(&self.pending_romaji));
                self.reset_buffers();
                return ImeKeyOutcome::consumed_commit(committed);
            }
            KeyCode::Space | KeyCode::Henkan => {
                self.start_inline_conversion();
                return ImeKeyOutcome::consumed_empty();
            }
            KeyCode::Down => {
                self.start_inline_conversion();
                if self.phase == ImePhase::InlineConvert {
                    self.phase = ImePhase::CandidateBar;
                }
                return ImeKeyOutcome::consumed_empty();
            }
            KeyCode::Up | KeyCode::Left | KeyCode::Right => {
                return ImeKeyOutcome::consumed_empty();
            }
            _ => {}
        }

        let Some(ch) = resolve_printable_char(stroke, prefs.keyboard_layout) else {
            return ImeKeyOutcome::NotHandled;
        };

        self.raw_romaji_buf.push(ch);
        let res = romaji::feed(&self.pending_romaji, ch, &self.hiragana_buf);
        for _ in 0..res.replace_prev_chars {
            self.hiragana_buf.pop();
        }
        self.hiragana_buf.push_str(&res.committed_kana);
        self.pending_romaji = res.new_pending;
        ImeKeyOutcome::consumed_empty()
    }

    fn handle_convert_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: ImePrefs,
        writing_direction: WritingDirection,
        preceding_doc_text: &str,
        visible_page_range: Option<RangeInclusive<usize>>,
    ) -> ImeKeyOutcome {
        if let Some(cmd) = resolve_translit_cmd(stroke) {
            self.apply_clause_transliteration(cmd);
            return ImeKeyOutcome::consumed_empty();
        }
        if stroke.ctrl || stroke.alt {
            return ImeKeyOutcome::NotHandled;
        }

        let use_visual_vertical = writing_direction == WritingDirection::VerticalRl
            && prefs.vertical_arrow_mode == VerticalImeArrowMode::VisualDirection;

        let prev_clause_key = if use_visual_vertical {
            KeyCode::Up
        } else {
            KeyCode::Left
        };
        let next_clause_key = if use_visual_vertical {
            KeyCode::Down
        } else {
            KeyCode::Right
        };
        let prev_cand_arrow = if use_visual_vertical {
            KeyCode::Left
        } else {
            KeyCode::Up
        };
        let next_cand_arrow = if use_visual_vertical {
            KeyCode::Right
        } else {
            KeyCode::Down
        };

        match stroke.key {
            KeyCode::Escape | KeyCode::Backspace => {
                self.pending_romaji.clear();
                self.latin_cycle_stage = 0;
                self.clauses.clear();
                self.focused_clause_index = 0;
                self.phase = if self.hiragana_buf.is_empty() {
                    ImePhase::Idle
                } else {
                    ImePhase::PreEdit
                };
                return ImeKeyOutcome::consumed_empty();
            }
            KeyCode::Enter => {
                let committed = self.commit_converted_clauses();
                return ImeKeyOutcome::consumed_commit(committed);
            }
            KeyCode::Space | KeyCode::Henkan | KeyCode::Tab => {
                self.step_candidate(if stroke.shift { -1 } else { 1 });
                self.phase = ImePhase::CandidateBar;
                return ImeKeyOutcome::consumed_empty();
            }
            k if k == prev_cand_arrow && !stroke.shift => {
                if self.phase == ImePhase::InlineConvert {
                    self.phase = ImePhase::CandidateBar;
                } else {
                    self.step_candidate(-1);
                }
                return ImeKeyOutcome::consumed_empty();
            }
            k if k == next_cand_arrow && !stroke.shift => {
                if self.phase == ImePhase::InlineConvert {
                    self.phase = ImePhase::CandidateBar;
                } else {
                    self.step_candidate(1);
                }
                return ImeKeyOutcome::consumed_empty();
            }
            k if k == prev_clause_key => {
                if stroke.shift {
                    self.clauses =
                        self.kkc_engine
                            .resize_clause(&self.clauses, self.focused_clause_index, -1);
                    if !self.clauses.is_empty() {
                        self.focused_clause_index =
                            self.focused_clause_index.min(self.clauses.len() - 1);
                    }
                    self.latin_cycle_stage = 0;
                } else if self.focused_clause_index > 0 {
                    self.focused_clause_index -= 1;
                    self.latin_cycle_stage = 0;
                    self.phase = ImePhase::InlineConvert;
                }
                return ImeKeyOutcome::consumed_empty();
            }
            k if k == next_clause_key => {
                if stroke.shift {
                    self.clauses =
                        self.kkc_engine
                            .resize_clause(&self.clauses, self.focused_clause_index, 1);
                    if !self.clauses.is_empty() {
                        self.focused_clause_index =
                            self.focused_clause_index.min(self.clauses.len() - 1);
                    }
                    self.latin_cycle_stage = 0;
                } else if self.focused_clause_index + 1 < self.clauses.len() {
                    self.focused_clause_index += 1;
                    self.latin_cycle_stage = 0;
                    self.phase = ImePhase::InlineConvert;
                }
                return ImeKeyOutcome::consumed_empty();
            }
            _ => {}
        }

        let Some(ch) = resolve_printable_char(stroke, prefs.keyboard_layout) else {
            return ImeKeyOutcome::NotHandled;
        };

        // Direct number key 1..9 picks visible candidate when Candidate Bar is open
        if self.phase == ImePhase::CandidateBar && !stroke.shift && ('1'..='9').contains(&ch) {
            let slot = (ch as usize) - ('1' as usize);
            let default_last = self
                .clauses
                .get(self.focused_clause_index)
                .map(|c| c.candidates.len().saturating_sub(1))
                .unwrap_or(0);
            let range = visible_page_range.unwrap_or(0..=default_last);
            let target_idx = *range.start() + slot;
            if target_idx <= *range.end() {
                let committed = self.pick_candidate_by_index(target_idx).unwrap_or_default();
                return ImeKeyOutcome::consumed_commit(committed);
            }
        }

        // Next-character auto-commit
        let auto_committed = self.commit_converted_clauses();
        let combined_preceding = format!("{}{}", preceding_doc_text, auto_committed);
        // A converted foreign word's final ー is part of that word, not a
        // punctuation shortcut to replace. The first fresh '-' therefore adds
        // another ー; a later '-' in Idle can still form ――.
        let preserve_converted_long_vowel = ch == '-' && auto_committed.ends_with('ー');
        let idle_preceding = if preserve_converted_long_vowel {
            ""
        } else {
            combined_preceding.as_str()
        };
        match self.handle_idle_key(stroke, prefs, idle_preceding) {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                let replaced_auto_chars = delete_before_chars.min(auto_committed.chars().count());
                let mut committed_text = auto_committed;
                if replaced_auto_chars > 0 {
                    let truncate_at = committed_text
                        .char_indices()
                        .rev()
                        .nth(replaced_auto_chars - 1)
                        .expect(
                            "replacement count is bounded by the auto-committed character count",
                        )
                        .0;
                    committed_text.truncate(truncate_at);
                }
                ImeKeyOutcome::Consumed {
                    commit_text: format!("{}{}", committed_text, commit_text),
                    delete_before_chars: delete_before_chars - replaced_auto_chars,
                }
            }
            ImeKeyOutcome::NotHandled => ImeKeyOutcome::consumed_commit(auto_committed),
        }
    }

    fn flush_pending_into_hiragana(&mut self) {
        if self.pending_romaji.is_empty() {
            return;
        }
        if self.pending_romaji == "n" {
            self.hiragana_buf.push('ん');
            self.raw_romaji_buf.push('\'');
        } else {
            let flushed = romaji::flush_pending(&self.pending_romaji);
            self.hiragana_buf.push_str(&flushed);
        }
        self.pending_romaji.clear();
    }

    fn start_inline_conversion(&mut self) {
        self.flush_pending_into_hiragana();
        if self.hiragana_buf.is_empty() {
            self.reset_buffers();
            return;
        }
        self.latin_cycle_stage = 0;
        self.clauses = self.kkc_engine.convert_sentence(&self.hiragana_buf);
        self.focused_clause_index = 0;
        self.phase = ImePhase::InlineConvert;
    }

    fn step_candidate(&mut self, delta: isize) {
        if let Some(clause) = self.clauses.get_mut(self.focused_clause_index) {
            let next = clause.selected_index as isize + delta;
            clause.select_candidate(next);
        }
    }

    fn commit_converted_clauses(&mut self) -> String {
        let mut out = String::new();
        let mut prev_surface: Option<String> = None;
        for c in &self.clauses {
            let surf = c.current_surface();
            out.push_str(surf);
            self.kkc_engine.user_store.record_selection(&c.yomi, surf);
            if let Some(prev) = prev_surface.as_deref() {
                self.kkc_engine
                    .user_store
                    .record_bigram_selection(prev, &c.yomi, surf);
                if let Some(first_content) = c
                    .current_meta()
                    .and_then(|m| m.morphemes.first())
                    .filter(|m| m.role == PosRole::Content && m.yomi != c.yomi)
                {
                    self.kkc_engine.user_store.record_bigram_selection(
                        prev,
                        &first_content.yomi,
                        &first_content.surface,
                    );
                }
            }
            if let Some(meta) = c.current_meta() {
                for m in &meta.morphemes {
                    if m.role == PosRole::Content
                        && !m.yomi.is_empty()
                        && !m.surface.is_empty()
                        && m.yomi != c.yomi
                    {
                        self.kkc_engine
                            .user_store
                            .record_selection(&m.yomi, &m.surface);
                    }
                }
            }
            prev_surface = if crate::ime::viterbi::ends_with_bigram_boundary_punct(surf) {
                None
            } else {
                Some(surf.to_string())
            };
        }
        self.reset_buffers();
        out
    }

    fn apply_pre_edit_transliteration(&mut self, cmd: TranslitCmd) {
        let pre_flush_raw = self.raw_romaji_buf.clone();
        self.flush_pending_into_hiragana();
        if self.hiragana_buf.is_empty() {
            return;
        }
        let flushed = self.hiragana_buf.clone();

        let target = match cmd {
            TranslitCmd::Hiragana => flushed.clone(),
            TranslitCmd::FullKatakana | TranslitCmd::KanaCycle => hiragana_to_katakana(&flushed),
            TranslitCmd::HalfKatakana => hiragana_to_half_katakana(&flushed),
            TranslitCmd::LatinCycle => {
                let raw = if pre_flush_raw.is_empty() {
                    flushed.clone()
                } else {
                    pre_flush_raw
                };
                self.cycle_latin_form(&raw)
            }
        };

        let mut cands = Vec::new();
        let mut metas = Vec::new();
        for surf in [
            target,
            flushed.clone(),
            hiragana_to_katakana(&flushed),
            hiragana_to_half_katakana(&flushed),
        ] {
            if !cands.iter().any(|c: &KkcCandidate| c.surface == surf) {
                metas.push(CandidateMeta {
                    morphemes: vec![LearnedMorpheme {
                        yomi: flushed.clone(),
                        surface: surf.clone(),
                        role: PosRole::Content,
                    }],
                    last_rid: Some(MOZC_POS_GENERAL_NOUN),
                });
                cands.push(KkcCandidate {
                    surface: surf,
                    yomi: flushed.clone(),
                    note: None,
                    is_learned: false,
                });
            }
        }
        self.clauses = vec![BunsetsuClause {
            yomi: flushed,
            candidates: cands,
            selected_index: 0,
            prev_rid: 0,
            last_rid: MOZC_POS_GENERAL_NOUN,
            candidate_meta: metas,
        }];
        self.focused_clause_index = 0;
        self.phase = ImePhase::InlineConvert;
    }

    fn apply_clause_transliteration(&mut self, cmd: TranslitCmd) {
        let Some(clause) = self.clauses.get(self.focused_clause_index) else {
            return;
        };
        let yomi = clause.yomi.clone();
        let current_surface = clause.current_surface().to_string();
        let kata = hiragana_to_katakana(&yomi);
        let half_kata = hiragana_to_half_katakana(&yomi);
        let tail_split = split_trailing_functional_morphemes(clause);
        let clause_last_rid = clause.effective_last_rid();

        let (target, target_meta) = match cmd {
            TranslitCmd::Hiragana => (
                yomi.clone(),
                single_content_meta(&yomi, &yomi, clause_last_rid),
            ),
            TranslitCmd::FullKatakana | TranslitCmd::HalfKatakana => {
                let is_half = matches!(cmd, TranslitCmd::HalfKatakana);
                let full_form = if is_half { half_kata } else { kata };
                if let Some((stem_yomi, tail_morphemes)) = tail_split {
                    let stem_kata = if is_half {
                        hiragana_to_half_katakana(&stem_yomi)
                    } else {
                        hiragana_to_katakana(&stem_yomi)
                    };
                    let mut stem_plus_tail = stem_kata.clone();
                    for m in &tail_morphemes {
                        // Always use the Hiragana reading for the preserved particle/auxiliary
                        // so a Mozc ヲ particle candidate cannot lock F7 into katakana ヲ.
                        stem_plus_tail.push_str(&m.yomi);
                    }
                    if current_surface != stem_plus_tail {
                        let mut morphemes = Vec::with_capacity(1 + tail_morphemes.len());
                        morphemes.push(LearnedMorpheme {
                            yomi: stem_yomi,
                            surface: stem_kata,
                            role: PosRole::Content,
                        });
                        for m in tail_morphemes {
                            morphemes.push(LearnedMorpheme {
                                surface: m.yomi.clone(),
                                yomi: m.yomi,
                                role: m.role,
                            });
                        }
                        (
                            stem_plus_tail,
                            CandidateMeta {
                                morphemes,
                                last_rid: Some(clause_last_rid),
                            },
                        )
                    } else {
                        let meta = single_content_meta(&yomi, &full_form, MOZC_POS_GENERAL_NOUN);
                        (full_form, meta)
                    }
                } else {
                    let meta = single_content_meta(&yomi, &full_form, MOZC_POS_GENERAL_NOUN);
                    (full_form, meta)
                }
            }
            TranslitCmd::KanaCycle => {
                let form = if current_surface == yomi {
                    kata
                } else if current_surface == kata {
                    half_kata
                } else {
                    yomi.clone()
                };
                let meta = single_content_meta(&yomi, &form, clause_last_rid);
                (form, meta)
            }
            TranslitCmd::LatinCycle => {
                let hira_start_byte: usize = self.clauses[..self.focused_clause_index]
                    .iter()
                    .map(|c| c.yomi.len())
                    .sum();
                let hira_end_byte = hira_start_byte + yomi.len();
                let base = if !self.raw_romaji_buf.is_empty() {
                    slice_raw_romaji_for_hiragana_span(
                        &self.raw_romaji_buf,
                        hira_start_byte,
                        hira_end_byte,
                    )
                    .unwrap_or_else(|| yomi.clone())
                } else {
                    yomi.clone()
                };
                let form = self.cycle_latin_form(&base);
                let meta = single_content_meta(&yomi, &form, MOZC_POS_GENERAL_NOUN);
                (form, meta)
            }
        };

        if let Some(clause_mut) = self.clauses.get_mut(self.focused_clause_index) {
            if let Some(pos) = clause_mut
                .candidates
                .iter()
                .position(|c| c.surface == target)
            {
                if target_meta.morphemes.len() >= 2 {
                    if let Some(existing_meta) = clause_mut.candidate_meta.get_mut(pos) {
                        *existing_meta = target_meta;
                    }
                }
                clause_mut.selected_index = pos;
            } else {
                clause_mut.candidates.insert(
                    0,
                    KkcCandidate {
                        surface: target,
                        yomi,
                        note: None,
                        is_learned: false,
                    },
                );
                clause_mut.candidate_meta.insert(0, target_meta);
                clause_mut.selected_index = 0;
            }
        }
    }

    fn cycle_latin_form(&mut self, raw: &str) -> String {
        let lower = raw.to_ascii_lowercase();
        let upper = raw.to_ascii_uppercase();
        let full_lower = to_full_width_ascii(&lower);
        let mut forms = Vec::with_capacity(3);
        for f in [lower, upper, full_lower] {
            if !forms.contains(&f) {
                forms.push(f);
            }
        }
        let pick = forms[self.latin_cycle_stage % forms.len()].clone();
        self.latin_cycle_stage += 1;
        pick
    }

    fn reset_buffers(&mut self) {
        self.hiragana_buf.clear();
        self.raw_romaji_buf.clear();
        self.pending_romaji.clear();
        self.latin_cycle_stage = 0;
        self.clauses.clear();
        self.focused_clause_index = 0;
        self.phase = ImePhase::Idle;
    }
}

fn single_content_meta(yomi: &str, surface: &str, last_rid: usize) -> CandidateMeta {
    CandidateMeta {
        morphemes: vec![LearnedMorpheme {
            yomi: yomi.to_string(),
            surface: surface.to_string(),
            role: PosRole::Content,
        }],
        last_rid: Some(last_rid),
    }
}

fn split_trailing_functional_morphemes(
    clause: &BunsetsuClause,
) -> Option<(String, Vec<LearnedMorpheme>)> {
    let meta = clause
        .current_meta()
        .filter(|m| m.morphemes.len() >= 2)
        .or_else(|| {
            clause
                .candidate_meta
                .iter()
                .find(|m| m.morphemes.len() >= 2)
        })?;
    let mut split = meta.morphemes.len();
    while split > 0 && meta.morphemes[split - 1].role == PosRole::Functional {
        split -= 1;
    }
    if split == 0 || split == meta.morphemes.len() {
        return None;
    }
    let stem_yomi: String = meta.morphemes[..split]
        .iter()
        .map(|m| m.yomi.as_str())
        .collect();
    if stem_yomi.is_empty() {
        return None;
    }
    let tail = meta.morphemes[split..].to_vec();
    Some((stem_yomi, tail))
}

fn replay_pre_edit_romaji(raw: &str) -> (String, String) {
    let mut hiragana = String::new();
    let mut pending = String::new();
    for ch in raw.chars() {
        let res = romaji::feed(&pending, ch, &hiragana);
        for _ in 0..res.replace_prev_chars {
            hiragana.pop();
        }
        hiragana.push_str(&res.committed_kana);
        pending = res.new_pending;
    }
    (hiragana, pending)
}

fn last_committed_romaji_unit(raw: &str) -> Option<(usize, usize, usize)> {
    let mut hiragana = String::new();
    let mut pending = String::new();
    let mut pending_start = None;
    let mut last_committed_start = None;

    for (index, ch) in raw.char_indices() {
        let unit_start = pending_start.unwrap_or(index);
        let res = romaji::feed(&pending, ch, &hiragana);
        if !res.committed_kana.is_empty() {
            let start = if res.replace_prev_chars > 0 {
                index
            } else {
                unit_start
            };
            last_committed_start = Some((
                start,
                res.committed_kana.chars().count(),
                res.replace_prev_chars,
            ));
        }
        for _ in 0..res.replace_prev_chars {
            hiragana.pop();
        }
        hiragana.push_str(&res.committed_kana);
        pending = res.new_pending;
        pending_start = if pending.is_empty() {
            None
        } else if res.committed_kana.is_empty() {
            pending_start.or(Some(index))
        } else {
            Some(index)
        };
    }

    last_committed_start
}

fn slice_raw_romaji_for_hiragana_span(
    raw: &str,
    hira_start_byte: usize,
    hira_end_byte: usize,
) -> Option<String> {
    if raw.is_empty() || hira_start_byte >= hira_end_byte {
        return None;
    }
    let mut hiragana = String::new();
    let mut pending = String::new();
    let mut pending_start: Option<usize> = None;
    let mut units: Vec<(usize, usize, usize, usize)> = Vec::new();

    for (index, ch) in raw.char_indices() {
        let unit_raw_start = pending_start.unwrap_or(index);
        let res = romaji::feed(&pending, ch, &hiragana);
        let mut merged_raw_start = unit_raw_start;
        if res.replace_prev_chars > 0 {
            for _ in 0..res.replace_prev_chars {
                hiragana.pop();
            }
            let new_hira_start = hiragana.len();
            while let Some(&(uh_s, uh_e, ur_s, _)) = units.last() {
                if uh_e > new_hira_start {
                    merged_raw_start = merged_raw_start.min(ur_s);
                    units.pop();
                    if uh_s < new_hira_start {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        if !res.committed_kana.is_empty() {
            let uh_start = hiragana.len();
            hiragana.push_str(&res.committed_kana);
            let uh_end = hiragana.len();
            let ur_end = if res.new_pending.is_empty() {
                index + ch.len_utf8()
            } else {
                index
            };
            units.push((uh_start, uh_end, merged_raw_start, ur_end));
        }
        pending = res.new_pending;
        pending_start = if pending.is_empty() {
            None
        } else if res.committed_kana.is_empty() {
            pending_start.or(Some(index))
        } else {
            Some(index)
        };
    }

    if !pending.is_empty() {
        let flushed = romaji::flush_pending(&pending);
        if !flushed.is_empty() {
            let uh_start = hiragana.len();
            let uh_end = uh_start + flushed.len();
            units.push((
                uh_start,
                uh_end,
                pending_start.unwrap_or(raw.len()),
                raw.len(),
            ));
        }
    }

    let raw_start = units
        .iter()
        .find(|&&(uh_s, _, _, _)| uh_s == hira_start_byte)
        .map(|&(_, _, ur_s, _)| ur_s)?;
    let raw_end = units
        .iter()
        .rev()
        .find(|&&(_, uh_e, _, _)| uh_e == hira_end_byte)
        .map(|&(_, _, _, ur_e)| ur_e)?;
    if raw_start < raw_end && raw_end <= raw.len() {
        Some(raw[raw_start..raw_end].to_string())
    } else {
        None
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

fn resolve_translit_cmd(stroke: HardwareKeyStroke) -> Option<TranslitCmd> {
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
