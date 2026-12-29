use super::pre_edit::slice_raw_romaji_for_hiragana_span;
use super::{
    resolve_translit_cmd, CommittedClause, CommittedConversion, CommittedMorpheme, ImeKeyOutcome,
    ImePhase, JapaneseImeController, TranslitCmd,
};
use crate::ime::key_layout::resolve_printable_char;
use crate::ime::mozc_dict::PosRole;
use crate::ime::user_dict::MOZC_POS_GENERAL_NOUN;
use crate::ime::viterbi::{
    hiragana_to_half_katakana, hiragana_to_katakana, BunsetsuClause, CandidateMeta, KkcCandidate,
    LearnedMorpheme,
};
use crate::kernel::{HardwareKeyStroke, ImePrefs, KeyCode, VerticalImeArrowMode, WritingDirection};
use std::ops::RangeInclusive;

impl JapaneseImeController {
    pub(super) fn handle_convert_key(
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
                    truncate_committed_conversion(&mut self.last_committed_conversion, truncate_at);
                }
                ImeKeyOutcome::Consumed {
                    commit_text: format!("{}{}", committed_text, commit_text),
                    delete_before_chars: delete_before_chars - replaced_auto_chars,
                }
            }
            ImeKeyOutcome::NotHandled => ImeKeyOutcome::consumed_commit(auto_committed),
        }
    }

    pub(super) fn start_inline_conversion(&mut self) {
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

    pub(super) fn commit_converted_clauses(&mut self) -> String {
        let mut out = String::new();
        let mut prev_surface: Option<String> = None;
        let mut committed_clauses = Vec::with_capacity(self.clauses.len());
        for c in &self.clauses {
            let surf = c.current_surface();
            out.push_str(surf);
            let morphemes = committed_morphemes_for_clause(c, surf);
            committed_clauses.push(CommittedClause {
                surface: surf.to_string(),
                reading: c.yomi.clone(),
                morphemes,
            });
            if self.learning_enabled {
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
        }
        self.reset_buffers();
        self.last_committed_conversion = (!out.is_empty()).then_some(CommittedConversion {
            surface: out.clone(),
            clauses: committed_clauses,
        });
        out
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
                        reading: yomi,
                        note: None,
                        is_learned: false,
                    },
                );
                clause_mut.candidate_meta.insert(0, target_meta);
                clause_mut.selected_index = 0;
            }
        }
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

fn committed_morphemes_for_clause(
    clause: &BunsetsuClause,
    surface: &str,
) -> Vec<CommittedMorpheme> {
    if let Some(meta) = clause.current_meta() {
        if !meta.morphemes.is_empty()
            && meta
                .morphemes
                .iter()
                .all(|m| !m.surface.is_empty() && !m.yomi.is_empty())
        {
            let joined_surface: String =
                meta.morphemes.iter().map(|m| m.surface.as_str()).collect();
            let joined_yomi: String = meta.morphemes.iter().map(|m| m.yomi.as_str()).collect();
            if joined_surface == surface && joined_yomi == clause.yomi {
                return meta
                    .morphemes
                    .iter()
                    .map(|m| CommittedMorpheme {
                        surface: m.surface.clone(),
                        reading: m.yomi.clone(),
                    })
                    .collect();
            }
        }
    }
    vec![CommittedMorpheme {
        surface: surface.to_string(),
        reading: clause.yomi.clone(),
    }]
}

pub(super) fn truncate_committed_conversion(
    slot: &mut Option<CommittedConversion>,
    truncate_at: usize,
) {
    if truncate_at == 0 {
        *slot = None;
        return;
    }
    let Some(conv) = slot.as_mut() else {
        return;
    };
    if truncate_at >= conv.surface.len() {
        return;
    }
    let mut acc = 0usize;
    let mut kept_clauses = Vec::new();
    for clause in &conv.clauses {
        if acc == truncate_at {
            break;
        }
        let next = acc + clause.surface.len();
        if next <= truncate_at {
            kept_clauses.push(clause.clone());
            acc = next;
            continue;
        }
        let target_in_clause = truncate_at - acc;
        let mut m_acc = 0usize;
        let mut kept_morphemes = Vec::new();
        let mut truncated_reading = String::new();
        let mut aligned = false;
        for m in &clause.morphemes {
            let m_next = m_acc + m.surface.len();
            if m_next <= target_in_clause {
                truncated_reading.push_str(&m.reading);
                kept_morphemes.push(m.clone());
                m_acc = m_next;
                if m_acc == target_in_clause {
                    aligned = true;
                    break;
                }
            } else {
                break;
            }
        }
        if !aligned || kept_morphemes.is_empty() {
            *slot = None;
            return;
        }
        kept_clauses.push(CommittedClause {
            surface: clause.surface[..target_in_clause].to_string(),
            reading: truncated_reading,
            morphemes: kept_morphemes,
        });
        acc = truncate_at;
        break;
    }
    if acc != truncate_at || kept_clauses.is_empty() {
        *slot = None;
        return;
    }
    conv.surface.truncate(truncate_at);
    conv.clauses = kept_clauses;
}
