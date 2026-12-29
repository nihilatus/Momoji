mod astar;
mod kana;
mod ranking;
mod stage1;

pub use kana::{hiragana_to_half_katakana, hiragana_to_katakana, to_full_width_ascii};

#[cfg(test)]
use crate::ime::mozc_dict::EmptyKkcDictionary;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::notes::{CandidateNoteProvider, NoopNoteProvider};
use crate::ime::number_rewriter;
use crate::ime::suffix_supp;
use crate::ime::user_dict::UserDictionaryStore;
use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub use crate::kernel::ImeCandidate;

/// Backward-compatible alias for [`ImeCandidate`] inside the Japanese KKC engine.
pub type KkcCandidate = ImeCandidate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LearnedMorpheme {
    pub yomi: String,
    pub surface: String,
    pub role: PosRole,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CandidateMeta {
    pub morphemes: Vec<LearnedMorpheme>,
    pub last_rid: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BunsetsuClause {
    pub yomi: String,
    pub candidates: Vec<KkcCandidate>,
    pub selected_index: usize,
    pub(crate) prev_rid: usize,
    pub(crate) last_rid: usize,
    pub(crate) candidate_meta: Vec<CandidateMeta>,
}

impl BunsetsuClause {
    pub fn current_surface(&self) -> &str {
        self.candidates
            .get(self.selected_index)
            .map(|c| c.surface.as_str())
            .unwrap_or(self.yomi.as_str())
    }

    pub(crate) fn current_meta(&self) -> Option<&CandidateMeta> {
        self.candidate_meta.get(self.selected_index)
    }

    pub(crate) fn effective_last_rid(&self) -> usize {
        self.current_meta()
            .and_then(|m| m.last_rid)
            .unwrap_or(self.last_rid)
    }

    pub fn select_candidate(&mut self, index: isize) {
        if self.candidates.is_empty() {
            return;
        }
        let n = self.candidates.len() as isize;
        self.selected_index = (((index % n) + n) % n) as usize;
    }
}

pub(super) const BOS_EOS_ID: usize = 0;
pub(super) const UNKNOWN_CHAR_COST: i32 = 9500;
pub(super) const MAX_CANDIDATES_PER_CLAUSE: usize = 30;
pub(super) const INF_COST: i64 = i64::MAX / 4;

const SENTENCE_SYS_MAX_CHARS: usize = 24;
pub(super) const CLAUSE_SYS_PER_READING_LIMIT: usize = 64;
const USER_LEARNED_MAX_CHARS: usize = 32;

// Stage-1 damping for system-dictionary tokens so single-morpheme unigram learning
// cannot shatter native Mozc collocations (e.g. 熱いお茶 / 暑い日差し / 紙飛行機).
pub(super) const STAGE1_SYS_LEARNING_DIVISOR: i64 = 4;
pub(super) const STAGE1_SYS_LEARNING_MIN_DELTA: i64 = -1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KataOovState {
    None,
    PlainLen1,
    PlainLen2Plus,
    StrongLen1,
    StrongCue0,
    StrongCue1,
    StrongFar,
}

impl KataOovState {
    pub(super) fn is_oov(self) -> bool {
        self != Self::None
    }

    pub(super) fn is_len1(self) -> bool {
        matches!(self, Self::PlainLen1 | Self::StrongLen1)
    }
}

#[derive(Clone)]
pub(super) struct LatticeNode {
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
    pub(super) token: DictToken,
    pub(super) word_cost: i64,
    pub(super) best_total_cost: i64,
    pub(super) prev_idx: Option<usize>,
    pub(super) kata_oov_state: KataOovState,
    pub(super) oov_run_chars: u16,
}

pub(crate) fn ends_with_bigram_boundary_punct(s: &str) -> bool {
    s.chars().last().is_some_and(|ch| {
        matches!(
            ch,
            '。' | '、' | '！' | '？' | '「' | '」' | '『' | '』' | '…' | '―'
        )
    })
}

pub(super) struct BunsetsuSpan {
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
    pub(super) tokens: Vec<DictToken>,
    pub(super) stage1_span_cost: i64,
    pub(super) stage1_prev_rid: usize,
    pub(super) has_stage1_oov: bool,
}

#[derive(Default)]
pub(super) struct ConvertPerfStats {
    viterbi_us: u64,
    build_clauses_us: u64,
    inner_viterbi_us: u64,
    max_clause_us: u64,
    morphemes: usize,
    clauses: usize,
    total_cands: usize,
}

pub(super) struct PositionTokens {
    usr: Vec<DictToken>,
    learned: Vec<DictToken>,
    num: Vec<DictToken>,
    kana_num: Vec<DictToken>,
    suffixes: Vec<DictToken>,
    sys: Vec<DictToken>,
}

impl PositionTokens {
    pub(super) fn total_len(&self) -> usize {
        self.sys.len()
            + self.usr.len()
            + self.learned.len()
            + self.num.len()
            + self.kana_num.len()
            + self.suffixes.len()
    }

    pub(super) fn into_iter_tagged(self) -> impl Iterator<Item = (bool, DictToken)> {
        self.usr
            .into_iter()
            .chain(self.learned)
            .chain(self.num)
            .chain(self.kana_num)
            .chain(self.suffixes)
            .map(|t| (false, t))
            .chain(self.sys.into_iter().map(|t| (true, t)))
    }
}

pub struct ViterbiKkcEngine {
    pub(in crate::ime) dictionary: Box<dyn KkcDictionary + Send + Sync>,
    pub(in crate::ime) user_store: UserDictionaryStore,
    pub(super) note_provider: Box<dyn CandidateNoteProvider>,
    perf_convert_seq: AtomicU64,
}

impl ViterbiKkcEngine {
    pub fn new(
        dictionary: Box<dyn KkcDictionary + Send + Sync>,
        user_store: UserDictionaryStore,
    ) -> Self {
        Self::with_note_provider(dictionary, user_store, Box::new(NoopNoteProvider))
    }

    pub fn with_note_provider(
        dictionary: Box<dyn KkcDictionary + Send + Sync>,
        user_store: UserDictionaryStore,
        note_provider: Box<dyn CandidateNoteProvider>,
    ) -> Self {
        Self {
            dictionary,
            user_store,
            note_provider,
            perf_convert_seq: AtomicU64::new(0),
        }
    }

    pub fn dictionary(&self) -> &(dyn KkcDictionary + Send + Sync) {
        self.dictionary.as_ref()
    }

    #[cfg(test)]
    pub fn empty() -> Self {
        Self::new(
            Box::new(EmptyKkcDictionary),
            UserDictionaryStore::in_memory(),
        )
    }

    pub fn convert_sentence(&self, full_yomi: &str) -> Vec<BunsetsuClause> {
        if full_yomi.is_empty() {
            return Vec::new();
        }
        if !perf_debug_enabled() {
            return self.convert_sentence_inner(full_yomi, None);
        }
        let seq = self.perf_convert_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let mut stats = ConvertPerfStats::default();
        let t0 = Instant::now();
        let result = self.convert_sentence_inner(full_yomi, Some(&mut stats));
        let total_us = duration_us(t0.elapsed());
        eprintln!(
            "[perf][ime] op=convert seq={} yomi_chars={} yomi_bytes={} morphemes={} clauses={} cands={} total={} viterbi={} build_clauses={} inner_viterbi={} max_clause={}",
            seq,
            full_yomi.chars().count(),
            full_yomi.len(),
            stats.morphemes,
            stats.clauses,
            stats.total_cands,
            perf_us_display(total_us),
            perf_us_display(stats.viterbi_us),
            perf_us_display(stats.build_clauses_us),
            perf_us_display(stats.inner_viterbi_us),
            perf_us_display(stats.max_clause_us),
        );
        result
    }

    fn convert_sentence_inner(
        &self,
        full_yomi: &str,
        stats: Option<&mut ConvertPerfStats>,
    ) -> Vec<BunsetsuClause> {
        self.convert_sentence_inner_from(full_yomi, BOS_EOS_ID, None, stats)
    }

    fn convert_sentence_inner_from(
        &self,
        full_yomi: &str,
        start_prev_rid: usize,
        start_prev_context: Option<&str>,
        mut stats: Option<&mut ConvertPerfStats>,
    ) -> Vec<BunsetsuClause> {
        if full_yomi.is_empty() {
            return Vec::new();
        }
        let t_vit = stats.as_ref().map(|_| Instant::now());
        let morphemes = self.viterbi_best_morphemes(full_yomi, start_prev_rid);
        if let (Some(t), Some(st)) = (t_vit, stats.as_deref_mut()) {
            st.viterbi_us = st.viterbi_us.saturating_add(duration_us(t.elapsed()));
            st.morphemes = st.morphemes.saturating_add(morphemes.len());
        }
        self.build_clauses_from_morphemes(
            full_yomi,
            morphemes,
            start_prev_rid,
            start_prev_context,
            stats,
        )
    }

    fn build_clauses_from_morphemes(
        &self,
        full_yomi: &str,
        morphemes: Vec<LatticeNode>,
        start_prev_rid: usize,
        start_prev_context: Option<&str>,
        mut stats: Option<&mut ConvertPerfStats>,
    ) -> Vec<BunsetsuClause> {
        let grouped = stage1::group_morphemes_into_bunsetsu(full_yomi, start_prev_rid, morphemes);

        let mut result = Vec::with_capacity(grouped.len());
        let mut prev_rid = start_prev_rid;
        let mut prev_context: Option<String> = start_prev_context.map(|s| s.to_string());
        for (idx, span) in grouped.iter().enumerate() {
            let clause_yomi = &full_yomi[span.start_byte..span.end_byte];
            let primary_surface: String = span.tokens.iter().map(|t| t.surface.as_str()).collect();
            let first_lid = span.tokens.first().map(|t| t.lid).unwrap_or(BOS_EOS_ID);
            let last_rid = span.tokens.last().map(|t| t.rid).unwrap_or(BOS_EOS_ID);
            let primary_meta = CandidateMeta {
                morphemes: span
                    .tokens
                    .iter()
                    .map(|t| LearnedMorpheme {
                        yomi: t.yomi.clone(),
                        surface: t.surface.clone(),
                        role: t.role,
                    })
                    .collect(),
                last_rid: Some(last_rid),
            };
            let next_lid = grouped
                .get(idx + 1)
                .and_then(|s| s.tokens.first())
                .map(|t| t.lid)
                .unwrap_or(BOS_EOS_ID);
            let left_adj = if prev_rid != span.stage1_prev_rid {
                let old_conn = self
                    .dictionary
                    .transition_cost(span.stage1_prev_rid, first_lid)
                    as i64;
                let new_conn = self.dictionary.transition_cost(prev_rid, first_lid) as i64;
                new_conn.saturating_sub(old_conn)
            } else {
                0
            };
            let right_conn = self.dictionary.transition_cost(last_rid, next_lid) as i64;
            let primary_cost =
                span.stage1_span_cost
                    .saturating_add(left_adj)
                    .saturating_add(right_conn)
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            let t_clause = stats.as_ref().map(|_| Instant::now());
            let mut inner_us = 0u64;
            let (candidates, candidate_meta) = self.build_clause_candidates(
                clause_yomi,
                prev_rid,
                next_lid,
                prev_context.as_deref(),
                Some((
                    primary_surface.as_str(),
                    primary_cost,
                    span.has_stage1_oov,
                    primary_meta,
                )),
                stats.as_ref().map(|_| &mut inner_us),
            );
            if let (Some(t), Some(st)) = (t_clause, stats.as_deref_mut()) {
                let clause_us = duration_us(t.elapsed());
                st.build_clauses_us = st.build_clauses_us.saturating_add(clause_us);
                st.inner_viterbi_us = st.inner_viterbi_us.saturating_add(inner_us);
                st.max_clause_us = st.max_clause_us.max(clause_us);
                st.clauses = st.clauses.saturating_add(1);
                st.total_cands = st.total_cands.saturating_add(candidates.len());
            }
            let clause = BunsetsuClause {
                yomi: clause_yomi.to_string(),
                candidates,
                selected_index: 0,
                prev_rid,
                last_rid,
                candidate_meta,
            };
            prev_context = if ends_with_bigram_boundary_punct(clause.current_surface()) {
                None
            } else {
                Some(clause.current_surface().to_string())
            };
            prev_rid = clause.effective_last_rid();
            result.push(clause);
        }
        result
    }

    pub fn resize_clause(
        &self,
        clauses: &[BunsetsuClause],
        clause_index: usize,
        delta_chars: isize,
    ) -> Vec<BunsetsuClause> {
        if clause_index >= clauses.len() || delta_chars == 0 {
            return clauses.to_vec();
        }
        let tail_yomi: String = clauses[clause_index..]
            .iter()
            .map(|c| c.yomi.as_str())
            .collect();
        let tail_chars: Vec<(usize, char)> = tail_yomi.char_indices().collect();
        if tail_chars.len() <= 1 {
            return clauses.to_vec();
        }

        let cur_chars = clauses[clause_index].yomi.chars().count() as isize;
        let new_chars = (cur_chars + delta_chars).clamp(1, tail_chars.len() as isize) as usize;
        if new_chars == cur_chars as usize {
            return clauses.to_vec();
        }

        let split_byte = if new_chars >= tail_chars.len() {
            tail_yomi.len()
        } else {
            tail_chars[new_chars].0
        };
        let resized_yomi = &tail_yomi[..split_byte];
        let rest_yomi = &tail_yomi[split_byte..];

        let prev_rid = if clause_index == 0 {
            BOS_EOS_ID
        } else {
            clauses[clause_index - 1].effective_last_rid()
        };
        let prev_context = if clause_index == 0 {
            None
        } else {
            let prev_surf = clauses[clause_index - 1].current_surface();
            if ends_with_bigram_boundary_punct(prev_surf) {
                None
            } else {
                Some(prev_surf)
            }
        };

        let perf_t0 = perf_debug_enabled().then(Instant::now);
        let mut perf_stats = perf_t0.map(|_| ConvertPerfStats::default());

        let t_vit = perf_stats.as_ref().map(|_| Instant::now());
        let resized_morphemes = self.viterbi_best_morphemes(resized_yomi, prev_rid);
        if let (Some(t), Some(st)) = (t_vit, perf_stats.as_mut()) {
            st.viterbi_us = st.viterbi_us.saturating_add(duration_us(t.elapsed()));
            st.morphemes = st.morphemes.saturating_add(resized_morphemes.len());
        }
        let resized_primary: String = resized_morphemes
            .iter()
            .map(|n| n.token.surface.as_str())
            .collect();
        let resized_last_rid = resized_morphemes
            .last()
            .map(|n| n.token.rid)
            .unwrap_or(BOS_EOS_ID);
        let resized_stage1_span_cost = resized_morphemes
            .last()
            .map(|n| n.best_total_cost)
            .unwrap_or(UNKNOWN_CHAR_COST as i64);
        let resized_has_stage1_oov = resized_morphemes.iter().any(|n| n.kata_oov_state.is_oov());
        let resized_meta = CandidateMeta {
            morphemes: resized_morphemes
                .iter()
                .map(|n| LearnedMorpheme {
                    yomi: n.token.yomi.clone(),
                    surface: n.token.surface.clone(),
                    role: n.token.role,
                })
                .collect(),
            last_rid: Some(resized_last_rid),
        };

        let (rest_first_lid, rest_morphemes_opt) = if rest_yomi.is_empty() {
            (BOS_EOS_ID, None)
        } else {
            let t_rest = perf_stats.as_ref().map(|_| Instant::now());
            let rest_best = self.viterbi_best_morphemes(rest_yomi, resized_last_rid);
            if let (Some(t), Some(st)) = (t_rest, perf_stats.as_mut()) {
                st.viterbi_us = st.viterbi_us.saturating_add(duration_us(t.elapsed()));
                st.morphemes = st.morphemes.saturating_add(rest_best.len());
            }
            let first_lid = rest_best.first().map(|n| n.token.lid).unwrap_or(BOS_EOS_ID);
            (first_lid, Some(rest_best))
        };
        let resized_primary_cost = resized_stage1_span_cost
            .saturating_add(
                self.dictionary
                    .transition_cost(resized_last_rid, rest_first_lid) as i64,
            )
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
            as i32;

        let t_clause = perf_stats.as_ref().map(|_| Instant::now());
        let mut inner_us = 0u64;
        let (resized_candidates, resized_candidate_meta) = self.build_clause_candidates(
            resized_yomi,
            prev_rid,
            rest_first_lid,
            prev_context,
            Some((
                &resized_primary,
                resized_primary_cost,
                resized_has_stage1_oov,
                resized_meta,
            )),
            perf_stats.as_ref().map(|_| &mut inner_us),
        );
        if let (Some(t), Some(st)) = (t_clause, perf_stats.as_mut()) {
            let clause_us = duration_us(t.elapsed());
            st.build_clauses_us = st.build_clauses_us.saturating_add(clause_us);
            st.inner_viterbi_us = st.inner_viterbi_us.saturating_add(inner_us);
            st.max_clause_us = st.max_clause_us.max(clause_us);
            st.clauses = st.clauses.saturating_add(1);
            st.total_cands = st.total_cands.saturating_add(resized_candidates.len());
        }
        let resized_clause = BunsetsuClause {
            yomi: resized_yomi.to_string(),
            candidates: resized_candidates,
            selected_index: 0,
            prev_rid,
            last_rid: resized_last_rid,
            candidate_meta: resized_candidate_meta,
        };
        let resized_surface = resized_clause.current_surface().to_string();
        let effective_resized_rid = resized_clause.effective_last_rid();

        let mut out = Vec::with_capacity(clauses.len() + 1);
        out.extend_from_slice(&clauses[..clause_index]);
        out.push(resized_clause);
        if let Some(rest_morphemes) = rest_morphemes_opt {
            let rest_prev_context = if ends_with_bigram_boundary_punct(&resized_surface) {
                None
            } else {
                Some(resized_surface.as_str())
            };
            if effective_resized_rid == resized_last_rid {
                out.extend(self.build_clauses_from_morphemes(
                    rest_yomi,
                    rest_morphemes,
                    effective_resized_rid,
                    rest_prev_context,
                    perf_stats.as_mut(),
                ));
            } else {
                out.extend(self.convert_sentence_inner_from(
                    rest_yomi,
                    effective_resized_rid,
                    rest_prev_context,
                    perf_stats.as_mut(),
                ));
            }
        }
        if let (Some(t0), Some(st)) = (perf_t0, perf_stats) {
            let seq = self.perf_convert_seq.fetch_add(1, Ordering::Relaxed) + 1;
            let total_us = duration_us(t0.elapsed());
            eprintln!(
                "[perf][ime] op=resize seq={} yomi_chars={} clauses={} cands={} total={} viterbi={} build_clauses={} inner_viterbi={} max_clause={}",
                seq,
                tail_chars.len(),
                st.clauses,
                st.total_cands,
                perf_us_display(total_us),
                perf_us_display(st.viterbi_us),
                perf_us_display(st.build_clauses_us),
                perf_us_display(st.inner_viterbi_us),
                perf_us_display(st.max_clause_us),
            );
        }
        out
    }

    pub(super) fn collect_position_tokens(
        &self,
        text: &str,
        start_byte: usize,
        sys_per_reading_limit: usize,
        multi_format_kana_numbers: bool,
    ) -> PositionTokens {
        let sys = self.dictionary.lookup_common_prefixes(
            text,
            start_byte,
            SENTENCE_SYS_MAX_CHARS,
            sys_per_reading_limit,
        );
        let usr = self
            .user_store
            .lookup_user_prefixes(text, start_byte, USER_LEARNED_MAX_CHARS);
        let mut learned =
            self.user_store
                .lookup_learned_prefixes(text, start_byte, USER_LEARNED_MAX_CHARS);
        let num = number_rewriter::digit_run_tokens(text, start_byte);
        let kana_num =
            number_rewriter::kana_number_prefix_tokens(text, start_byte, multi_format_kana_numbers);
        let mut suffixes = suffix_supp::lookup_suffix_prefixes(text, start_byte);

        if !learned.is_empty() {
            learned.retain(|t| {
                !usr.iter()
                    .chain(sys.iter())
                    .any(|u| u.yomi == t.yomi && u.surface == t.surface)
            });
        }
        if !suffixes.is_empty() {
            suffixes.retain(|t| {
                !usr.iter()
                    .chain(sys.iter())
                    .any(|u| u.yomi == t.yomi && u.surface == t.surface && u.lid == t.lid)
            });
        }

        PositionTokens {
            usr,
            learned,
            num,
            kana_num,
            suffixes,
            sys,
        }
    }
}
