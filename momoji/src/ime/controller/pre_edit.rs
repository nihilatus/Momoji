use super::{resolve_translit_cmd, ImeKeyOutcome, ImePhase, JapaneseImeController, TranslitCmd};
use crate::ime::key_layout::resolve_printable_char;
use crate::ime::mozc_dict::PosRole;
use crate::ime::romaji;
use crate::ime::user_dict::MOZC_POS_GENERAL_NOUN;
use crate::ime::viterbi::{
    hiragana_to_half_katakana, hiragana_to_katakana, to_full_width_ascii, BunsetsuClause,
    CandidateMeta, KkcCandidate, LearnedMorpheme,
};
use crate::kernel::{HardwareKeyStroke, ImePrefs, KeyCode, SpaceWidthMode};

impl JapaneseImeController {
    pub(super) fn handle_idle_key(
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

    pub(super) fn handle_pre_edit_key(
        &mut self,
        stroke: HardwareKeyStroke,
        prefs: ImePrefs,
    ) -> ImeKeyOutcome {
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

    pub(super) fn flush_pending_into_hiragana(&mut self) {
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

    pub(super) fn cycle_latin_form(&mut self, raw: &str) -> String {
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
}

pub(super) fn replay_pre_edit_romaji(raw: &str) -> (String, String) {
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

pub(super) fn slice_raw_romaji_for_hiragana_span(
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
