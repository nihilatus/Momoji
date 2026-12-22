use crate::ime::homophone_notes;
#[cfg(test)]
use crate::ime::mozc_dict::EmptyKkcDictionary;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::number_rewriter;
use crate::ime::single_kanji;
use crate::ime::suffix_supp;
use crate::ime::user_dict::{UserDictionaryStore, LEARNED_OOV_BASE_COST, MOZC_POS_GENERAL_NOUN};
use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub fn hiragana_to_katakana(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ('\u{3041}'..='\u{3096}').contains(&ch) {
                char::from_u32(ch as u32 + 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

pub fn hiragana_to_half_katakana(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for ch in input.chars() {
        let hira = if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
            char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
        } else {
            ch
        };
        if let Some(mapped) = half_katakana_for(hira) {
            out.push_str(mapped);
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn to_full_width_ascii(input: &str) -> String {
    input
        .chars()
        .map(|ch| match ch {
            ' ' => '\u{3000}',
            '!'..='~' => char::from_u32(ch as u32 + 0xFEE0).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

fn half_katakana_for(ch: char) -> Option<&'static str> {
    Some(match ch {
        'あ' => "ｱ",
        'い' => "ｲ",
        'う' => "ｳ",
        'え' => "ｴ",
        'お' => "ｵ",
        'か' => "ｶ",
        'き' => "ｷ",
        'く' => "ｸ",
        'け' => "ｹ",
        'こ' => "ｺ",
        'さ' => "ｻ",
        'し' => "ｼ",
        'す' => "ｽ",
        'せ' => "ｾ",
        'そ' => "ｿ",
        'た' => "ﾀ",
        'ち' => "ﾁ",
        'つ' => "ﾂ",
        'て' => "ﾃ",
        'と' => "ﾄ",
        'な' => "ﾅ",
        'に' => "ﾆ",
        'ぬ' => "ﾇ",
        'ね' => "ﾈ",
        'の' => "ﾉ",
        'は' => "ﾊ",
        'ひ' => "ﾋ",
        'ふ' => "ﾌ",
        'へ' => "ﾍ",
        'ほ' => "ﾎ",
        'ま' => "ﾏ",
        'み' => "ﾐ",
        'む' => "ﾑ",
        'め' => "ﾒ",
        'も' => "ﾓ",
        'や' => "ﾔ",
        'ゆ' => "ﾕ",
        'よ' => "ﾖ",
        'ら' => "ﾗ",
        'り' => "ﾘ",
        'る' => "ﾙ",
        'れ' => "ﾚ",
        'ろ' => "ﾛ",
        'わ' => "ﾜ",
        'を' => "ｦ",
        'ん' => "ﾝ",
        'ぁ' => "ｧ",
        'ぃ' => "ｨ",
        'ぅ' => "ｩ",
        'ぇ' => "ｪ",
        'ぉ' => "ｫ",
        'っ' => "ｯ",
        'ゃ' => "ｬ",
        'ゅ' => "ｭ",
        'ょ' => "ｮ",
        'が' => "ｶﾞ",
        'ぎ' => "ｷﾞ",
        'ぐ' => "ｸﾞ",
        'げ' => "ｹﾞ",
        'ご' => "ｺﾞ",
        'ざ' => "ｻﾞ",
        'じ' => "ｼﾞ",
        'ず' => "ｽﾞ",
        'ぜ' => "ｾﾞ",
        'ぞ' => "ｿﾞ",
        'だ' => "ﾀﾞ",
        'ぢ' => "ﾁﾞ",
        'づ' => "ﾂﾞ",
        'で' => "ﾃﾞ",
        'ど' => "ﾄﾞ",
        'ば' => "ﾊﾞ",
        'び' => "ﾋﾞ",
        'ぶ' => "ﾌﾞ",
        'べ' => "ﾍﾞ",
        'ぼ' => "ﾎﾞ",
        'ぱ' => "ﾊﾟ",
        'ぴ' => "ﾋﾟ",
        'ぷ' => "ﾌﾟ",
        'ぺ' => "ﾍﾟ",
        'ぽ' => "ﾎﾟ",
        'ゔ' => "ｳﾞ",
        'ー' => "ｰ",
        '。' => "｡",
        '、' => "､",
        '「' => "｢",
        '」' => "｣",
        '・' => "･",
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KkcCandidate {
    pub surface: String,
    pub yomi: String,
    pub note: Option<String>,
    pub is_learned: bool,
}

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

const BOS_EOS_ID: usize = 0;
const UNKNOWN_CHAR_COST: i32 = 9500;
const LEARNED_OOV_MIN_BASE_COST: i32 = 1500;
const MAX_CANDIDATES_PER_CLAUSE: usize = 30;
const INF_COST: i64 = i64::MAX / 4;

const SENTENCE_SYS_MAX_CHARS: usize = 24;
const SENTENCE_SYS_PER_READING_LIMIT: usize = 48;
const CLAUSE_SYS_PER_READING_LIMIT: usize = 64;
const USER_LEARNED_MAX_CHARS: usize = 32;

const MAX_ASTAR_POPS: usize = 512;
const MAX_NODE_VISITS: usize = 64;
const ASTAR_BEAM_MARGIN: i64 = 14_000;
const EOS_SENTINEL: usize = usize::MAX;
const SINGLE_KANJI_MAX_YOMI_CHARS: usize = 4;
const SINGLE_KANJI_TAIL_LIMIT: usize = 8;

// Stage-1 damping for system-dictionary tokens so single-morpheme unigram learning
// cannot shatter native Mozc collocations (e.g. 熱いお茶 / 暑い日差し / 紙飛行機).
const STAGE1_SYS_LEARNING_DIVISOR: i64 = 4;
const STAGE1_SYS_LEARNING_MIN_DELTA: i64 = -1000;

// O(N) 2-state Katakana OOV chain costs.
const MAX_KATA_OOV_RUN_CHARS: u16 = 16;
const KATA_OOV_OPEN_COST: i64 = 5200;
const KATA_OOV_PLAIN_CHAR_COST: i64 = 2200;
const KATA_OOV_STRONG_DISCOUNT: i64 = 3000;
const KATA_OOV_STRONG_CHAR_COST: i64 = 650;
const KATA_OOV_NEAR_CUE_CHAR_COST: i64 = 1750;
const KATA_OOV_SINGLE_CHAR_EXIT_PENALTY: i64 = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KataOovKind {
    None,
    Plain,
    Strong,
}

#[derive(Clone)]
struct LatticeNode {
    start_byte: usize,
    end_byte: usize,
    token: DictToken,
    word_cost: i64,
    best_total_cost: i64,
    prev_idx: Option<usize>,
    kata_oov_kind: KataOovKind,
    is_strong_cue: bool,
    oov_run_chars: u16,
    oov_since_cue: u8,
}

fn is_kata_oov_char(ch: char) -> bool {
    (('\u{3041}'..='\u{3096}').contains(&ch) && ch != 'を') || matches!(ch, 'ー' | '・')
}

fn is_kata_oov_common_particle(ch: char) -> bool {
    matches!(ch, 'は' | 'が' | 'の' | 'に' | 'で' | 'と' | 'も')
}

pub(crate) fn ends_with_bigram_boundary_punct(s: &str) -> bool {
    s.chars().last().is_some_and(|ch| {
        matches!(
            ch,
            '。' | '、' | '！' | '？' | '「' | '」' | '『' | '』' | '…' | '―'
        )
    })
}

fn is_strong_kata_single_char(ch: char) -> bool {
    matches!(ch, 'ー' | 'ゔ' | '・')
}

fn strong_kata_digraph_bytes(tail: &str) -> Option<usize> {
    const DIGRAPHS: &[&str] = &[
        "ふぁ", "ふぃ", "ふぇ", "ふぉ", "てぃ", "でぃ", "うぃ", "うぇ", "うぉ", "しぇ", "じぇ",
        "ちぇ", "つぁ", "つぃ", "つぇ", "つぉ", "くぁ", "くぃ", "くぇ", "くぉ", "ぐぁ", "とぅ",
        "どぅ", "ゔぁ", "ゔぃ", "ゔぇ", "ゔぉ",
    ];
    for &d in DIGRAPHS {
        if tail.starts_with(d) {
            return Some(d.len());
        }
    }
    None
}

#[derive(Eq, PartialEq)]
struct AStarState {
    f_cost: i64,
    g_back: i64,
    parent_g_back: i64,
    from_node: usize,
    rank: usize,
    target_node: usize,
    parent_path_idx: Option<usize>,
}

impl Ord for AStarState {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.g_back.cmp(&self.g_back))
            .then_with(|| other.target_node.cmp(&self.target_node))
            .then_with(|| other.from_node.cmp(&self.from_node))
            .then_with(|| other.rank.cmp(&self.rank))
            .then_with(|| other.parent_g_back.cmp(&self.parent_g_back))
            .then_with(|| other.parent_path_idx.cmp(&self.parent_path_idx))
    }
}

impl PartialOrd for AStarState {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

struct BunsetsuSpan {
    start_byte: usize,
    end_byte: usize,
    tokens: Vec<DictToken>,
    stage1_span_cost: i64,
    stage1_prev_rid: usize,
    has_stage1_oov: bool,
}

#[derive(Default)]
struct ConvertPerfStats {
    viterbi_us: u64,
    build_clauses_us: u64,
    inner_viterbi_us: u64,
    max_clause_us: u64,
    morphemes: usize,
    clauses: usize,
    total_cands: usize,
}

pub struct ViterbiKkcEngine {
    pub dictionary: Box<dyn KkcDictionary + Send + Sync>,
    pub user_store: UserDictionaryStore,
    perf_convert_seq: AtomicU64,
}

impl ViterbiKkcEngine {
    pub fn new(
        dictionary: Box<dyn KkcDictionary + Send + Sync>,
        user_store: UserDictionaryStore,
    ) -> Self {
        Self {
            dictionary,
            user_store,
            perf_convert_seq: AtomicU64::new(0),
        }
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
        let grouped = group_morphemes_into_bunsetsu(full_yomi, start_prev_rid, morphemes);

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
        let resized_has_stage1_oov = resized_morphemes
            .iter()
            .any(|n| n.kata_oov_kind != KataOovKind::None);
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

    fn viterbi_best_morphemes(&self, text: &str, start_prev_rid: usize) -> Vec<LatticeNode> {
        let len = text.len();
        let mut nodes: Vec<LatticeNode> = Vec::with_capacity(64);
        let mut ends_at: Vec<Vec<usize>> = vec![Vec::new(); len + 1];

        // Node 0 is BOS
        nodes.push(LatticeNode {
            start_byte: 0,
            end_byte: 0,
            token: DictToken {
                yomi: String::new(),
                surface: String::new(),
                lid: BOS_EOS_ID,
                rid: start_prev_rid,
                cost: 0,
                role: PosRole::Content,
                comment: None,
            },
            word_cost: 0,
            best_total_cost: 0,
            prev_idx: None,
            kata_oov_kind: KataOovKind::None,
            is_strong_cue: false,
            oov_run_chars: 0,
            oov_since_cue: 0,
        });
        ends_at[0].push(0);

        for (i, ch) in text.char_indices() {
            if ends_at[i].is_empty() {
                continue;
            }
            let single_end = i + ch.len_utf8();
            let sys_tokens = self.dictionary.lookup_common_prefixes(
                text,
                i,
                SENTENCE_SYS_MAX_CHARS,
                SENTENCE_SYS_PER_READING_LIMIT,
            );
            let usr_tokens = self
                .user_store
                .lookup_user_prefixes(text, i, USER_LEARNED_MAX_CHARS);
            let learned_tokens =
                self.user_store
                    .lookup_learned_prefixes(text, i, USER_LEARNED_MAX_CHARS);
            let num_tokens = number_rewriter::digit_run_tokens(text, i);
            let kana_num_tokens = number_rewriter::kana_number_prefix_tokens(text, i);
            let supp_suffixes = suffix_supp::lookup_suffix_prefixes(text, i);

            let mut existing_pairs: HashSet<(String, String)> = HashSet::new();
            let mut existing_suffix_keys: HashSet<(String, String, usize)> = HashSet::new();
            for t in usr_tokens.iter().chain(sys_tokens.iter()) {
                existing_pairs.insert((t.yomi.clone(), t.surface.clone()));
                existing_suffix_keys.insert((t.yomi.clone(), t.surface.clone(), t.lid));
            }
            let dedup_learned: Vec<DictToken> = learned_tokens
                .into_iter()
                .filter(|t| !existing_pairs.contains(&(t.yomi.clone(), t.surface.clone())))
                .collect();
            let dedup_suffixes: Vec<DictToken> = supp_suffixes
                .into_iter()
                .filter(|t| {
                    !existing_suffix_keys.contains(&(t.yomi.clone(), t.surface.clone(), t.lid))
                })
                .collect();

            let mut starts_here: Vec<usize> = Vec::with_capacity(
                sys_tokens.len()
                    + usr_tokens.len()
                    + dedup_learned.len()
                    + num_tokens.len()
                    + kana_num_tokens.len()
                    + dedup_suffixes.len()
                    + 4,
            );
            let mut has_single_char = false;

            for (is_sys, t) in usr_tokens
                .into_iter()
                .chain(dedup_learned)
                .chain(num_tokens)
                .chain(kana_num_tokens)
                .chain(dedup_suffixes)
                .map(|t| (false, t))
                .chain(sys_tokens.into_iter().map(|t| (true, t)))
            {
                let end = i + t.yomi.len();
                if end <= len {
                    if end == single_end {
                        has_single_char = true;
                    }
                    let raw_learning = if t.role != PosRole::Functional {
                        self.user_store.learning_cost_delta(&t.yomi, &t.surface) as i64
                    } else {
                        0
                    };
                    let learning_delta = if is_sys {
                        (raw_learning / STAGE1_SYS_LEARNING_DIVISOR)
                            .max(STAGE1_SYS_LEARNING_MIN_DELTA)
                    } else {
                        raw_learning
                    };
                    let word_cost = t.cost as i64 + learning_delta;
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte: end,
                        token: t,
                        word_cost,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                        kata_oov_kind: KataOovKind::None,
                        is_strong_cue: false,
                        oov_run_chars: 0,
                        oov_since_cue: 0,
                    });
                    starts_here.push(idx);
                }
            }

            if !has_single_char {
                let ch_str = &text[i..single_end];
                let idx = nodes.len();
                nodes.push(LatticeNode {
                    start_byte: i,
                    end_byte: single_end,
                    token: DictToken {
                        yomi: ch_str.to_string(),
                        surface: ch_str.to_string(),
                        lid: BOS_EOS_ID,
                        rid: BOS_EOS_ID,
                        cost: UNKNOWN_CHAR_COST,
                        role: PosRole::Content,
                        comment: None,
                    },
                    word_cost: UNKNOWN_CHAR_COST as i64,
                    best_total_cost: INF_COST,
                    prev_idx: None,
                    kata_oov_kind: KataOovKind::None,
                    is_strong_cue: false,
                    oov_run_chars: 0,
                    oov_since_cue: 0,
                });
                starts_here.push(idx);
            }

            // O(N) 2-state Katakana OOV chain nodes
            if is_kata_oov_char(ch) {
                let has_strong_incoming = ends_at[i]
                    .iter()
                    .any(|&p| nodes[p].kata_oov_kind == KataOovKind::Strong);
                let is_strong_single = is_strong_kata_single_char(ch);
                let ch_str = &text[i..single_end];

                if !is_strong_single {
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte: single_end,
                        token: DictToken {
                            yomi: ch_str.to_string(),
                            surface: ch_str.to_string(),
                            lid: MOZC_POS_GENERAL_NOUN,
                            rid: MOZC_POS_GENERAL_NOUN,
                            cost: 0,
                            role: PosRole::Content,
                            comment: None,
                        },
                        word_cost: 0,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                        kata_oov_kind: KataOovKind::Plain,
                        is_strong_cue: false,
                        oov_run_chars: 1,
                        oov_since_cue: 0,
                    });
                    starts_here.push(idx);
                }

                if is_strong_single || has_strong_incoming {
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte: single_end,
                        token: DictToken {
                            yomi: ch_str.to_string(),
                            surface: ch_str.to_string(),
                            lid: MOZC_POS_GENERAL_NOUN,
                            rid: MOZC_POS_GENERAL_NOUN,
                            cost: 0,
                            role: PosRole::Content,
                            comment: None,
                        },
                        word_cost: 0,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                        kata_oov_kind: KataOovKind::Strong,
                        is_strong_cue: is_strong_single,
                        oov_run_chars: 1,
                        oov_since_cue: 0,
                    });
                    starts_here.push(idx);
                }

                if let Some(digraph_len) = strong_kata_digraph_bytes(&text[i..]) {
                    let digraph_end = i + digraph_len;
                    if digraph_end <= len {
                        let d_str = &text[i..digraph_end];
                        let idx = nodes.len();
                        nodes.push(LatticeNode {
                            start_byte: i,
                            end_byte: digraph_end,
                            token: DictToken {
                                yomi: d_str.to_string(),
                                surface: d_str.to_string(),
                                lid: MOZC_POS_GENERAL_NOUN,
                                rid: MOZC_POS_GENERAL_NOUN,
                                cost: 0,
                                role: PosRole::Content,
                                comment: None,
                            },
                            word_cost: 0,
                            best_total_cost: INF_COST,
                            prev_idx: None,
                            kata_oov_kind: KataOovKind::Strong,
                            is_strong_cue: true,
                            oov_run_chars: 2,
                            oov_since_cue: 0,
                        });
                        starts_here.push(idx);
                    }
                }
            }

            // Snapshot each starting node's immutable attributes before relaxing
            // incoming edges, because `nodes[idx].oov_run_chars` is overwritten
            // with the accumulated run length on improvement. Iterating
            // `prev_idx` in the outer loop keeps `momoji_conn.bin` lookups
            // row-major (`prev_rid * pos_count + next_lid`) while preserving
            // ascending `prev_idx` tie-breaking with strict `<`.
            struct StartMeta {
                idx: usize,
                kind: KataOovKind,
                is_strong_cue: bool,
                is_particle: bool,
                run_chars: u16,
                lid: usize,
                rid: usize,
                word_cost: i64,
            }
            let start_metas: Vec<StartMeta> = starts_here
                .iter()
                .map(|&next_idx| {
                    let n = &nodes[next_idx];
                    let is_particle = n.kata_oov_kind != KataOovKind::None
                        && !n.is_strong_cue
                        && n.oov_run_chars == 1
                        && n.token
                            .yomi
                            .chars()
                            .next()
                            .is_some_and(is_kata_oov_common_particle);
                    StartMeta {
                        idx: next_idx,
                        kind: n.kata_oov_kind,
                        is_strong_cue: n.is_strong_cue,
                        is_particle,
                        run_chars: n.oov_run_chars,
                        lid: n.token.lid,
                        rid: n.token.rid,
                        word_cost: n.word_cost,
                    }
                })
                .collect();

            for &prev_idx in &ends_at[i] {
                let (prev_rid, prev_cost, prev_kind, prev_run_chars, prev_since_cue) = {
                    let prev_node = &nodes[prev_idx];
                    (
                        prev_node.token.rid,
                        prev_node.best_total_cost,
                        prev_node.kata_oov_kind,
                        prev_node.oov_run_chars,
                        prev_node.oov_since_cue,
                    )
                };
                let prev_exit_pen = if prev_kind != KataOovKind::None && prev_run_chars < 2 {
                    KATA_OOV_SINGLE_CHAR_EXIT_PENALTY
                } else {
                    0
                };
                for meta in &start_metas {
                    let run_len = if prev_kind == KataOovKind::None {
                        meta.run_chars
                    } else {
                        prev_run_chars.saturating_add(meta.run_chars)
                    };
                    if meta.kind != KataOovKind::None
                        && prev_kind != KataOovKind::None
                        && run_len > MAX_KATA_OOV_RUN_CHARS
                    {
                        continue;
                    }
                    let (total, since_cue) = match meta.kind {
                        KataOovKind::None => {
                            let conn = if prev_idx == 0 && meta.lid == 0 && meta.rid == 0 {
                                0i64
                            } else {
                                self.dictionary.transition_cost(prev_rid, meta.lid) as i64
                            };
                            (
                                prev_cost
                                    .saturating_add(conn)
                                    .saturating_add(prev_exit_pen)
                                    .saturating_add(meta.word_cost),
                                0,
                            )
                        }
                        KataOovKind::Plain => match prev_kind {
                            KataOovKind::Plain => {
                                (prev_cost.saturating_add(KATA_OOV_PLAIN_CHAR_COST), 0)
                            }
                            KataOovKind::Strong => continue,
                            KataOovKind::None => {
                                let conn = self
                                    .dictionary
                                    .transition_cost(prev_rid, MOZC_POS_GENERAL_NOUN)
                                    as i64;
                                (
                                    prev_cost
                                        .saturating_add(conn)
                                        .saturating_add(KATA_OOV_OPEN_COST)
                                        .saturating_add(KATA_OOV_PLAIN_CHAR_COST),
                                    0,
                                )
                            }
                        },
                        KataOovKind::Strong => {
                            let since_cue = if meta.is_strong_cue {
                                0
                            } else {
                                prev_since_cue
                                    .saturating_add(meta.run_chars.min(u8::MAX as u16) as u8)
                            };
                            let char_cost = if meta.is_strong_cue {
                                KATA_OOV_STRONG_CHAR_COST
                            } else if prev_kind == KataOovKind::Strong
                                && prev_since_cue < 2
                                && !meta.is_particle
                            {
                                KATA_OOV_NEAR_CUE_CHAR_COST
                            } else {
                                KATA_OOV_PLAIN_CHAR_COST
                            };
                            let step_cost = char_cost * i64::from(meta.run_chars);
                            match prev_kind {
                                KataOovKind::Strong => {
                                    (prev_cost.saturating_add(step_cost), since_cue)
                                }
                                KataOovKind::Plain => {
                                    if !meta.is_strong_cue {
                                        continue;
                                    }
                                    (
                                        prev_cost
                                            .saturating_sub(KATA_OOV_STRONG_DISCOUNT)
                                            .saturating_add(step_cost),
                                        since_cue,
                                    )
                                }
                                KataOovKind::None => {
                                    if !meta.is_strong_cue {
                                        continue;
                                    }
                                    let conn = self
                                        .dictionary
                                        .transition_cost(prev_rid, MOZC_POS_GENERAL_NOUN)
                                        as i64;
                                    (
                                        prev_cost
                                            .saturating_add(conn)
                                            .saturating_add(KATA_OOV_OPEN_COST)
                                            .saturating_sub(KATA_OOV_STRONG_DISCOUNT)
                                            .saturating_add(step_cost),
                                        since_cue,
                                    )
                                }
                            }
                        }
                    };
                    let next_node = &mut nodes[meta.idx];
                    if total < next_node.best_total_cost {
                        next_node.best_total_cost = total;
                        next_node.prev_idx = Some(prev_idx);
                        next_node.oov_run_chars = run_len;
                        next_node.oov_since_cue = since_cue;
                    }
                }
            }
            for next_idx in starts_here {
                let next_node = &nodes[next_idx];
                if next_node.prev_idx.is_some() {
                    ends_at[next_node.end_byte].push(next_idx);
                }
            }
        }

        let mut best_final = None;
        let mut best_final_cost = INF_COST;
        for &last_idx in &ends_at[len] {
            let last = &nodes[last_idx];
            let eos_conn = self.dictionary.transition_cost(last.token.rid, BOS_EOS_ID) as i64;
            let exit_pen = if last.kata_oov_kind != KataOovKind::None && last.oov_run_chars < 2 {
                KATA_OOV_SINGLE_CHAR_EXIT_PENALTY
            } else {
                0
            };
            let total = last
                .best_total_cost
                .saturating_add(eos_conn)
                .saturating_add(exit_pen);
            if total < best_final_cost {
                best_final_cost = total;
                best_final = Some(last_idx);
            }
        }

        let mut raw_path = Vec::new();
        let mut cur = best_final;
        while let Some(idx) = cur {
            if idx == 0 {
                break;
            }
            raw_path.push(nodes[idx].clone());
            cur = nodes[idx].prev_idx;
        }
        raw_path.reverse();

        // Coalesce contiguous Katakana OOV chain nodes into a single noun token.
        let mut merged = Vec::with_capacity(raw_path.len());
        let mut pos = 0;
        while pos < raw_path.len() {
            if raw_path[pos].kata_oov_kind == KataOovKind::None {
                merged.push(raw_path[pos].clone());
                pos += 1;
                continue;
            }
            let start_idx = pos;
            let start_byte = raw_path[start_idx].start_byte;
            let mut end_byte = raw_path[start_idx].end_byte;
            pos += 1;
            while pos < raw_path.len() && raw_path[pos].kata_oov_kind != KataOovKind::None {
                end_byte = raw_path[pos].end_byte;
                pos += 1;
            }
            let yomi = text[start_byte..end_byte].to_string();
            let surface = hiragana_to_katakana(&yomi);
            merged.push(LatticeNode {
                start_byte,
                end_byte,
                token: DictToken {
                    yomi,
                    surface,
                    lid: MOZC_POS_GENERAL_NOUN,
                    rid: MOZC_POS_GENERAL_NOUN,
                    cost: LEARNED_OOV_BASE_COST,
                    role: PosRole::Content,
                    comment: None,
                },
                word_cost: raw_path[pos - 1].best_total_cost,
                best_total_cost: raw_path[pos - 1].best_total_cost,
                prev_idx: raw_path[start_idx].prev_idx,
                kata_oov_kind: raw_path[pos - 1].kata_oov_kind,
                is_strong_cue: false,
                oov_run_chars: 0,
                oov_since_cue: 0,
            });
        }
        merged
    }

    /// Single-clause Forward Viterbi + Backward A* N-best path generator.
    /// Returns `(surface, total_cost, first_content_comment, meta, path_boost_applied)`.
    pub(super) fn clause_nbest_paths(
        &self,
        clause_yomi: &str,
        prev_rid: usize,
        next_lid: usize,
        prev_context: Option<&str>,
    ) -> Vec<(String, i64, Option<String>, CandidateMeta, i64)> {
        let len = clause_yomi.len();
        if len == 0 {
            return Vec::new();
        }
        #[derive(Clone, Copy)]
        struct ClauseNodeBoost {
            is_sys: bool,
            unigram: i64,
            bigram: i64,
        }

        let mut nodes: Vec<LatticeNode> = Vec::with_capacity(64);
        let mut node_boosts: Vec<ClauseNodeBoost> = Vec::with_capacity(64);
        let mut ends_at: Vec<Vec<usize>> = vec![Vec::new(); len + 1];

        nodes.push(LatticeNode {
            start_byte: 0,
            end_byte: 0,
            token: DictToken {
                yomi: String::new(),
                surface: String::new(),
                lid: BOS_EOS_ID,
                rid: prev_rid,
                cost: 0,
                role: PosRole::Content,
                comment: None,
            },
            word_cost: 0,
            best_total_cost: 0,
            prev_idx: None,
            kata_oov_kind: KataOovKind::None,
            is_strong_cue: false,
            oov_run_chars: 0,
            oov_since_cue: 0,
        });
        node_boosts.push(ClauseNodeBoost {
            is_sys: false,
            unigram: 0,
            bigram: 0,
        });
        ends_at[0].push(0);

        for (i, ch) in clause_yomi.char_indices() {
            if ends_at[i].is_empty() {
                continue;
            }
            let single_end = i + ch.len_utf8();
            let sys_tokens = self.dictionary.lookup_common_prefixes(
                clause_yomi,
                i,
                SENTENCE_SYS_MAX_CHARS,
                CLAUSE_SYS_PER_READING_LIMIT,
            );
            let usr_tokens =
                self.user_store
                    .lookup_user_prefixes(clause_yomi, i, USER_LEARNED_MAX_CHARS);
            let learned_tokens =
                self.user_store
                    .lookup_learned_prefixes(clause_yomi, i, USER_LEARNED_MAX_CHARS);
            let num_tokens = number_rewriter::digit_run_tokens(clause_yomi, i);
            let kana_num_tokens = number_rewriter::kana_number_prefix_tokens(clause_yomi, i);
            let supp_suffixes = suffix_supp::lookup_suffix_prefixes(clause_yomi, i);

            let mut existing_pairs: HashSet<(String, String)> = HashSet::new();
            let mut existing_suffix_keys: HashSet<(String, String, usize)> = HashSet::new();
            for t in usr_tokens.iter().chain(sys_tokens.iter()) {
                existing_pairs.insert((t.yomi.clone(), t.surface.clone()));
                existing_suffix_keys.insert((t.yomi.clone(), t.surface.clone(), t.lid));
            }
            let dedup_learned: Vec<DictToken> = learned_tokens
                .into_iter()
                .filter(|t| !existing_pairs.contains(&(t.yomi.clone(), t.surface.clone())))
                .collect();
            let dedup_suffixes: Vec<DictToken> = supp_suffixes
                .into_iter()
                .filter(|t| {
                    !existing_suffix_keys.contains(&(t.yomi.clone(), t.surface.clone(), t.lid))
                })
                .collect();

            let mut starts_here: Vec<usize> = Vec::with_capacity(
                sys_tokens.len()
                    + usr_tokens.len()
                    + dedup_learned.len()
                    + num_tokens.len()
                    + kana_num_tokens.len()
                    + dedup_suffixes.len()
                    + 1,
            );
            let mut has_single_char = false;

            for (is_sys, t) in usr_tokens
                .into_iter()
                .chain(dedup_learned)
                .chain(num_tokens)
                .chain(kana_num_tokens)
                .chain(dedup_suffixes)
                .map(|t| (false, t))
                .chain(sys_tokens.into_iter().map(|t| (true, t)))
            {
                let end = i + t.yomi.len();
                if end <= len {
                    if end == single_end {
                        has_single_char = true;
                    }
                    let unigram_delta = if t.role != PosRole::Functional {
                        self.user_store.learning_cost_delta(&t.yomi, &t.surface) as i64
                    } else {
                        0
                    };
                    let bigram_delta = if i == 0 {
                        prev_context.map_or(0, |ctx| {
                            self.user_store.bigram_cost_delta(ctx, &t.yomi, &t.surface) as i64
                        })
                    } else {
                        0
                    };
                    let word_cost = t.cost as i64 + unigram_delta + bigram_delta;
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte: end,
                        token: t,
                        word_cost,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                        kata_oov_kind: KataOovKind::None,
                        is_strong_cue: false,
                        oov_run_chars: 0,
                        oov_since_cue: 0,
                    });
                    node_boosts.push(ClauseNodeBoost {
                        is_sys,
                        unigram: unigram_delta,
                        bigram: bigram_delta,
                    });
                    starts_here.push(idx);
                }
            }

            if !has_single_char {
                let ch_str = &clause_yomi[i..single_end];
                let idx = nodes.len();
                nodes.push(LatticeNode {
                    start_byte: i,
                    end_byte: single_end,
                    token: DictToken {
                        yomi: ch_str.to_string(),
                        surface: ch_str.to_string(),
                        lid: BOS_EOS_ID,
                        rid: BOS_EOS_ID,
                        cost: UNKNOWN_CHAR_COST,
                        role: PosRole::Content,
                        comment: None,
                    },
                    word_cost: UNKNOWN_CHAR_COST as i64,
                    best_total_cost: INF_COST,
                    prev_idx: None,
                    kata_oov_kind: KataOovKind::None,
                    is_strong_cue: false,
                    oov_run_chars: 0,
                    oov_since_cue: 0,
                });
                node_boosts.push(ClauseNodeBoost {
                    is_sys: false,
                    unigram: 0,
                    bigram: 0,
                });
                starts_here.push(idx);
            }

            // Outer loop over `prev_idx` keeps `momoji_conn.bin` lookups
            // row-major (`prev_rid * pos_count + next_lid`) while preserving
            // ascending `prev_idx` tie-breaking with strict `<`.
            for &prev_idx in &ends_at[i] {
                let (prev_rid, prev_cost) = {
                    let prev_node = &nodes[prev_idx];
                    (prev_node.token.rid, prev_node.best_total_cost)
                };
                for &next_idx in &starts_here {
                    let next_node = &mut nodes[next_idx];
                    let tok_lid = next_node.token.lid;
                    let tok_rid = next_node.token.rid;
                    let conn = if prev_idx == 0 && tok_lid == 0 && tok_rid == 0 {
                        0i64
                    } else {
                        self.dictionary.transition_cost(prev_rid, tok_lid) as i64
                    };
                    let total = prev_cost
                        .saturating_add(conn)
                        .saturating_add(next_node.word_cost);
                    if total < next_node.best_total_cost {
                        next_node.best_total_cost = total;
                        next_node.prev_idx = Some(prev_idx);
                    }
                }
            }
            for next_idx in starts_here {
                let next_node = &nodes[next_idx];
                if next_node.prev_idx.is_some() {
                    ends_at[next_node.end_byte].push(next_idx);
                }
            }
        }

        if ends_at[len].is_empty() {
            return Vec::new();
        }

        // Lazy Backward K-best A* (Jiménez-Marzal / Huang-Chiang) with exact
        // admissible heuristic `nodes[u].best_total_cost`. Each pop emits at most
        // one sibling and one child edge, preventing heap starvation under high fanout.
        let mut eos_edges: Vec<(i64, i64, usize)> = Vec::with_capacity(ends_at[len].len());
        for &last_idx in &ends_at[len] {
            let last = &nodes[last_idx];
            let eos_conn = self.dictionary.transition_cost(last.token.rid, next_lid) as i64;
            let base_f = last.best_total_cost.saturating_add(eos_conn);
            eos_edges.push((base_f, eos_conn, last_idx));
        }
        eos_edges.sort_unstable();

        let best_root_f = eos_edges[0].0;
        let beam_limit = best_root_f.saturating_add(ASTAR_BEAM_MARGIN);
        let mut sorted_incoming: Vec<Option<Vec<(i64, i64, usize)>>> = vec![None; nodes.len()];
        let mut visits: Vec<usize> = vec![0; nodes.len()];
        let mut heap: BinaryHeap<AStarState> = BinaryHeap::new();
        let mut parent_links: Vec<(usize, Option<usize>)> = Vec::with_capacity(256);

        let (first_f, first_eos_conn, first_last_idx) = eos_edges[0];
        heap.push(AStarState {
            f_cost: first_f,
            g_back: first_eos_conn,
            parent_g_back: 0,
            from_node: EOS_SENTINEL,
            rank: 0,
            target_node: first_last_idx,
            parent_path_idx: None,
        });

        let mut results: Vec<(String, i64, Option<String>, CandidateMeta, i64)> = Vec::new();
        let mut seen_surfaces: HashMap<String, (i64, usize)> = HashMap::new();
        let mut pops = 0usize;

        while pops < MAX_ASTAR_POPS {
            let Some(state) = heap.pop() else {
                break;
            };
            pops += 1;

            // Push sibling edge (`rank + 1` from the same `from_node`) before
            // emitting a complete path or checking `MAX_NODE_VISITS`.
            let next_rank = state.rank + 1;
            let next_edge = if state.from_node == EOS_SENTINEL {
                eos_edges.get(next_rank).copied()
            } else {
                sorted_incoming[state.from_node]
                    .as_deref()
                    .and_then(|edges| edges.get(next_rank).copied())
            };
            if let Some((next_base_f, next_step, next_target)) = next_edge {
                let next_f = state.parent_g_back.saturating_add(next_base_f);
                if next_f <= beam_limit {
                    heap.push(AStarState {
                        f_cost: next_f,
                        g_back: state.parent_g_back.saturating_add(next_step),
                        parent_g_back: state.parent_g_back,
                        from_node: state.from_node,
                        rank: next_rank,
                        target_node: next_target,
                        parent_path_idx: state.parent_path_idx,
                    });
                }
            }

            if state.target_node == 0 {
                let mut surface = String::new();
                let mut morphemes = Vec::new();
                let mut comment = None;
                let mut last_rid = None;
                let mut sys_unigram_boost = 0i64;
                let mut non_sys_unigram_boost = 0i64;
                let mut bigram_boost = 0i64;
                let mut content_count = 0usize;
                let mut cur_link = state.parent_path_idx;
                while let Some(link_idx) = cur_link {
                    let (n_idx, next_link) = parent_links[link_idx];
                    let tok = &nodes[n_idx].token;
                    let boost = node_boosts[n_idx];
                    surface.push_str(&tok.surface);
                    if comment.is_none() && tok.role != PosRole::Functional && tok.comment.is_some()
                    {
                        comment = tok.comment.clone();
                    }
                    if tok.role == PosRole::Content {
                        content_count += 1;
                    }
                    if boost.is_sys {
                        sys_unigram_boost = sys_unigram_boost.saturating_add(boost.unigram);
                    } else {
                        non_sys_unigram_boost = non_sys_unigram_boost.saturating_add(boost.unigram);
                    }
                    bigram_boost = bigram_boost.saturating_add(boost.bigram);
                    morphemes.push(LearnedMorpheme {
                        yomi: tok.yomi.clone(),
                        surface: tok.surface.clone(),
                        role: tok.role,
                    });
                    last_rid = Some(tok.rid);
                    cur_link = next_link;
                }
                if !surface.is_empty() {
                    let (adjusted_cost, path_boost_applied) =
                        if content_count >= 2 && sys_unigram_boost < 0 {
                            let damped = (sys_unigram_boost / STAGE1_SYS_LEARNING_DIVISOR)
                                .max(STAGE1_SYS_LEARNING_MIN_DELTA);
                            let adjusted = state
                                .g_back
                                .saturating_sub(sys_unigram_boost)
                                .saturating_add(damped);
                            let applied = damped
                                .saturating_add(non_sys_unigram_boost)
                                .saturating_add(bigram_boost);
                            (adjusted, applied)
                        } else {
                            let applied = sys_unigram_boost
                                .saturating_add(non_sys_unigram_boost)
                                .saturating_add(bigram_boost);
                            (state.g_back, applied)
                        };
                    match seen_surfaces.get_mut(&surface) {
                        Some((prev_cost, result_idx)) => {
                            if adjusted_cost < *prev_cost {
                                *prev_cost = adjusted_cost;
                                results[*result_idx] = (
                                    surface,
                                    adjusted_cost,
                                    comment,
                                    CandidateMeta {
                                        morphemes,
                                        last_rid,
                                    },
                                    path_boost_applied,
                                );
                            }
                        }
                        None => {
                            let idx = results.len();
                            seen_surfaces.insert(surface.clone(), (adjusted_cost, idx));
                            results.push((
                                surface,
                                adjusted_cost,
                                comment,
                                CandidateMeta {
                                    morphemes,
                                    last_rid,
                                },
                                path_boost_applied,
                            ));
                            if seen_surfaces.len() >= MAX_CANDIDATES_PER_CLAUSE * 2 {
                                break;
                            }
                        }
                    }
                }
                continue;
            }

            let target = state.target_node;
            visits[target] += 1;
            if visits[target] > MAX_NODE_VISITS {
                continue;
            }

            let incoming_edges = sorted_incoming[target].get_or_insert_with(|| {
                let cur_node = &nodes[target];
                let incoming = &ends_at[cur_node.start_byte];
                let mut edges = Vec::with_capacity(incoming.len());
                for &prev_idx in incoming {
                    let prev_node = &nodes[prev_idx];
                    let conn =
                        if prev_idx == 0 && cur_node.token.lid == 0 && cur_node.token.rid == 0 {
                            0i64
                        } else {
                            self.dictionary
                                .transition_cost(prev_node.token.rid, cur_node.token.lid)
                                as i64
                        };
                    let step = cur_node.word_cost.saturating_add(conn);
                    let base_f = prev_node.best_total_cost.saturating_add(step);
                    edges.push((base_f, step, prev_idx));
                }
                edges.sort_unstable();
                edges
            });

            if let Some(&(first_base_f, first_step, first_prev)) = incoming_edges.first() {
                let child_f = state.g_back.saturating_add(first_base_f);
                if child_f <= beam_limit {
                    let new_path_idx = parent_links.len();
                    parent_links.push((target, state.parent_path_idx));
                    heap.push(AStarState {
                        f_cost: child_f,
                        g_back: state.g_back.saturating_add(first_step),
                        parent_g_back: state.g_back,
                        from_node: target,
                        rank: 0,
                        target_node: first_prev,
                        parent_path_idx: Some(new_path_idx),
                    });
                }
            }
        }

        results
    }

    fn build_clause_candidates(
        &self,
        clause_yomi: &str,
        prev_rid: usize,
        next_lid: usize,
        prev_context: Option<&str>,
        preferred_first: Option<(&str, i32, bool, CandidateMeta)>,
        inner_viterbi_us: Option<&mut u64>,
    ) -> (Vec<KkcCandidate>, Vec<CandidateMeta>) {
        struct Scored {
            surface: String,
            score: i32,
            custom_comment: Option<String>,
            meta: CandidateMeta,
        }

        let mut best_by_surface: HashMap<String, Scored> = HashMap::with_capacity(48);

        let offer_into = |map: &mut HashMap<String, Scored>,
                          user_store: &UserDictionaryStore,
                          surface: String,
                          raw_score: i32,
                          custom_comment: Option<String>,
                          meta: CandidateMeta,
                          apply_clause_delta: bool,
                          path_boost_applied: i64| {
            if surface.is_empty() {
                return;
            }
            let final_score = if apply_clause_delta {
                let learned_delta = user_store.learning_cost_delta(clause_yomi, &surface);
                let bigram_delta = prev_context.map_or(0, |ctx| {
                    user_store.bigram_cost_delta(ctx, clause_yomi, &surface)
                });
                let clause_boost = i64::from(learned_delta).saturating_add(i64::from(bigram_delta));
                let extra_delta = clause_boost.saturating_sub(path_boost_applied).min(0);
                i64::from(raw_score)
                    .saturating_add(extra_delta)
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
            } else {
                raw_score
            };
            match map.get_mut(&surface) {
                Some(prev) => {
                    if final_score < prev.score {
                        prev.score = final_score;
                        if custom_comment.is_some() {
                            prev.custom_comment = custom_comment;
                        }
                        if !meta.morphemes.is_empty() {
                            prev.meta = meta;
                        }
                    } else {
                        if prev.custom_comment.is_none() && custom_comment.is_some() {
                            prev.custom_comment = custom_comment;
                        }
                        if prev.meta.morphemes.is_empty() && !meta.morphemes.is_empty() {
                            prev.meta = meta;
                        }
                    }
                }
                None => {
                    map.insert(
                        surface.clone(),
                        Scored {
                            surface,
                            score: final_score,
                            custom_comment,
                            meta,
                        },
                    );
                }
            }
        };

        // 1. User dictionary exact matches
        for ut in self.user_store.lookup_user_exact(clause_yomi) {
            let meta = CandidateMeta {
                morphemes: vec![LearnedMorpheme {
                    yomi: clause_yomi.to_string(),
                    surface: ut.surface.clone(),
                    role: ut.role,
                }],
                last_rid: Some(ut.rid),
            };
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                ut.surface,
                ut.cost - 1200,
                ut.comment,
                meta,
                true,
                0,
            );
        }

        let kata = hiragana_to_katakana(clause_yomi);
        let half_kata = hiragana_to_half_katakana(clause_yomi);
        let is_learned_kana_fallback = |surface: &str| {
            (surface == clause_yomi || surface == kata.as_str() || surface == half_kata.as_str())
                && self.user_store.is_learned(clause_yomi, surface)
        };

        // 2. Single-clause Forward Viterbi + Backward A* N-best (replaces exact + old Step 3)
        let t_inner = inner_viterbi_us.as_ref().map(|_| Instant::now());
        let nbest = self.clause_nbest_paths(clause_yomi, prev_rid, next_lid, prev_context);
        if let (Some(t), Some(acc)) = (t_inner, inner_viterbi_us) {
            *acc = acc.saturating_add(duration_us(t.elapsed()));
        }
        for (surface, total_cost, comment, meta, path_boost_applied) in nbest {
            // A* already applied its path-level boosts. For a whole-clause boost, add only
            // the difference so the stronger of the two applies exactly once.
            let apply_clause_delta = meta.morphemes.len() >= 2;
            let score = total_cost.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                surface,
                score,
                comment,
                meta,
                apply_clause_delta,
                path_boost_applied,
            );
        }

        // 2b. Vertical-friendly NumberRewriter candidates for kana numeral clauses
        for (surface, raw_score, pos_id) in number_rewriter::kana_number_candidates(clause_yomi) {
            let meta = CandidateMeta {
                morphemes: vec![LearnedMorpheme {
                    yomi: clause_yomi.to_string(),
                    surface: surface.clone(),
                    role: PosRole::Content,
                }],
                last_rid: Some(pos_id),
            };
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                surface,
                raw_score,
                None,
                meta,
                true,
                0,
            );
        }

        let is_any_learned = |surface: &str| -> bool {
            self.user_store.is_learned(clause_yomi, surface)
                || prev_context
                    .is_some_and(|ctx| self.user_store.is_bigram_learned(ctx, clause_yomi, surface))
        };

        // 3. Learned exact full-clause matches supplement OOV paths only. Never flatten
        // an A* candidate's grammar-sensitive score or replace its CandidateMeta.
        // Base against the best UNLEARNED score so a 1-hit learned override doesn't stack its
        // learning delta on top of another learned entry's already-discounted score.
        let unlearned_min = best_by_surface
            .values()
            .filter(|s| !is_any_learned(&s.surface))
            .map(|s| s.score)
            .min()
            .unwrap_or(LEARNED_OOV_BASE_COST);
        let any_non_kana_learned_before_oov = best_by_surface.keys().any(|k| {
            k != clause_yomi && k != kata.as_str() && k != half_kata.as_str() && is_any_learned(k)
        });
        let oov_learned_base = if any_non_kana_learned_before_oov {
            LEARNED_OOV_BASE_COST
        } else {
            unlearned_min.clamp(LEARNED_OOV_MIN_BASE_COST, LEARNED_OOV_BASE_COST)
        };
        let learned_exact = self.user_store.lookup_learned_exact(clause_yomi);
        let dictionary_surfaces: HashSet<String> = if learned_exact.is_empty() {
            HashSet::new()
        } else {
            self.dictionary
                .lookup_exact(clause_yomi, CLAUSE_SYS_PER_READING_LIMIT)
                .into_iter()
                .map(|t| t.surface)
                .collect()
        };
        for lt in learned_exact {
            if is_learned_kana_fallback(&lt.surface)
                || best_by_surface.contains_key(&lt.surface)
                || dictionary_surfaces.contains(&lt.surface)
            {
                continue;
            }
            let meta = CandidateMeta {
                morphemes: vec![LearnedMorpheme {
                    yomi: clause_yomi.to_string(),
                    surface: lt.surface.clone(),
                    role: lt.role,
                }],
                last_rid: Some(lt.rid),
            };
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                lt.surface,
                oov_learned_base,
                None,
                meta,
                true,
                0,
            );
        }

        // 4. Promote any learned Kana fallbacks BEFORE sorting so they float to rank #1
        // without replacing an A* candidate's CandidateMeta or flattening scores when a
        // competing non-kana candidate is also learned.
        let any_non_kana_learned = best_by_surface.keys().any(|k| {
            k != clause_yomi && k != kata.as_str() && k != half_kata.as_str() && is_any_learned(k)
        });
        let max_non_kana_learned_seq = best_by_surface
            .keys()
            .filter(|k| {
                k.as_str() != clause_yomi
                    && k.as_str() != kata.as_str()
                    && k.as_str() != half_kata.as_str()
                    && is_any_learned(k)
            })
            .map(|k| self.user_store.learning_last_seq(clause_yomi, k))
            .max()
            .unwrap_or(0);
        for fb in [clause_yomi.to_string(), kata.clone(), half_kata.clone()] {
            if !fb.is_empty() && self.user_store.is_learned(clause_yomi, &fb) {
                let fb_is_newer_oov_override = !dictionary_surfaces.contains(&fb)
                    && self.user_store.learning_last_seq(clause_yomi, &fb)
                        > max_non_kana_learned_seq;
                let kana_learned_base = if !any_non_kana_learned || fb_is_newer_oov_override {
                    unlearned_min.clamp(LEARNED_OOV_MIN_BASE_COST, LEARNED_OOV_BASE_COST)
                } else {
                    LEARNED_OOV_BASE_COST
                };
                if let Some(existing) = best_by_surface.get_mut(&fb) {
                    // Promote only if no competing non-kana candidate is learned, or if `fb`
                    // is an OOV entry (not in the dictionary) whose cost is a synthetic placeholder.
                    if !any_non_kana_learned || !dictionary_surfaces.contains(&fb) {
                        let learned_delta = self.user_store.learning_cost_delta(clause_yomi, &fb);
                        let bigram_delta = prev_context.map_or(0, |ctx| {
                            self.user_store.bigram_cost_delta(ctx, clause_yomi, &fb)
                        });
                        let target = kana_learned_base
                            .saturating_add(learned_delta)
                            .saturating_add(bigram_delta);
                        existing.score = existing.score.min(target);
                    }
                    continue;
                }
                let meta = CandidateMeta {
                    morphemes: vec![LearnedMorpheme {
                        yomi: clause_yomi.to_string(),
                        surface: fb.clone(),
                        role: PosRole::Content,
                    }],
                    last_rid: Some(MOZC_POS_GENERAL_NOUN),
                };
                offer_into(
                    &mut best_by_surface,
                    &self.user_store,
                    fb,
                    kana_learned_base,
                    None,
                    meta,
                    true,
                    0,
                );
            }
        }

        // 5. Preserve Stage-1-only paths (such as Katakana OOV chains or compound
        // kana numerals) using their actual Stage-1 sub-path cost. For Stage-1
        // Katakana OOV spans, offer the honest cost so Stage 2 fragmentation
        // cannot outrank it; non-OOV spans never overwrite Stage-2 candidates.
        if let Some((pref, pref_cost, is_stage1_oov, pref_meta)) =
            preferred_first.filter(|(s, _, _, _)| !s.is_empty())
        {
            if is_stage1_oov || !best_by_surface.contains_key(pref) {
                offer_into(
                    &mut best_by_surface,
                    &self.user_store,
                    pref.to_string(),
                    pref_cost,
                    None,
                    pref_meta,
                    true,
                    0,
                );
            }
        }

        let mut sorted: Vec<Scored> = best_by_surface.into_values().collect();
        sorted.sort_by(|a, b| {
            a.score
                .cmp(&b.score)
                .then_with(|| {
                    self.user_store
                        .learning_last_seq(clause_yomi, &b.surface)
                        .cmp(&self.user_store.learning_last_seq(clause_yomi, &a.surface))
                })
                .then_with(|| a.surface.cmp(&b.surface))
        });
        sorted.truncate(MAX_CANDIDATES_PER_CLAUSE);

        let mut result = Vec::with_capacity(sorted.len() + SINGLE_KANJI_TAIL_LIMIT + 3);
        let mut metas = Vec::with_capacity(sorted.len() + SINGLE_KANJI_TAIL_LIMIT + 3);
        let mut seen = HashSet::with_capacity(sorted.len() + SINGLE_KANJI_TAIL_LIMIT + 4);

        for item in sorted {
            if seen.insert(item.surface.clone()) {
                let comment = item.custom_comment.or_else(|| {
                    self.user_store
                        .custom_comment_for(clause_yomi, &item.surface)
                });
                let note = homophone_notes::lookup(clause_yomi, &item.surface, comment.as_deref());
                let is_learned = self.user_store.is_learned(clause_yomi, &item.surface);
                result.push(KkcCandidate {
                    surface: item.surface,
                    yomi: clause_yomi.to_string(),
                    note,
                    is_learned,
                });
                metas.push(item.meta);
            }
        }

        // 6. Supplement short-reading single kanji after the normal top-30 cut.
        // This keeps rare literary choices reachable without displacing Mozc candidates.
        if clause_yomi.chars().count() <= SINGLE_KANJI_MAX_YOMI_CHARS {
            let mut appended = 0usize;
            for &kanji in single_kanji::lookup(clause_yomi) {
                if appended >= SINGLE_KANJI_TAIL_LIMIT {
                    break;
                }
                let surface = kanji.to_string();
                if !seen.insert(surface.clone()) {
                    continue;
                }
                let note = homophone_notes::lookup(clause_yomi, &surface, None);
                result.push(KkcCandidate {
                    surface: surface.clone(),
                    yomi: clause_yomi.to_string(),
                    note,
                    is_learned: self.user_store.is_learned(clause_yomi, &surface),
                });
                metas.push(CandidateMeta {
                    morphemes: vec![LearnedMorpheme {
                        yomi: clause_yomi.to_string(),
                        surface,
                        role: PosRole::Content,
                    }],
                    last_rid: Some(MOZC_POS_GENERAL_NOUN),
                });
                appended += 1;
            }
        }

        // 7. Guaranteed unlearned Kana fallbacks at tail
        for fb in [clause_yomi.to_string(), kata, half_kata] {
            if !fb.is_empty() && seen.insert(fb.clone()) {
                let note = homophone_notes::lookup(clause_yomi, &fb, None);
                let is_learned = self.user_store.is_learned(clause_yomi, &fb);
                result.push(KkcCandidate {
                    surface: fb.clone(),
                    yomi: clause_yomi.to_string(),
                    note,
                    is_learned,
                });
                metas.push(CandidateMeta {
                    morphemes: vec![LearnedMorpheme {
                        yomi: clause_yomi.to_string(),
                        surface: fb,
                        role: PosRole::Content,
                    }],
                    last_rid: Some(MOZC_POS_GENERAL_NOUN),
                });
            }
        }

        (result, metas)
    }
}

fn group_morphemes_into_bunsetsu(
    full_yomi: &str,
    start_prev_rid: usize,
    nodes: Vec<LatticeNode>,
) -> Vec<BunsetsuSpan> {
    if nodes.is_empty() {
        return vec![BunsetsuSpan {
            start_byte: 0,
            end_byte: full_yomi.len(),
            tokens: vec![DictToken {
                yomi: full_yomi.to_string(),
                surface: full_yomi.to_string(),
                lid: 0,
                rid: 0,
                cost: UNKNOWN_CHAR_COST,
                role: PosRole::Content,
                comment: None,
            }],
            stage1_span_cost: UNKNOWN_CHAR_COST as i64,
            stage1_prev_rid: start_prev_rid,
            has_stage1_oov: false,
        }];
    }

    // Consume the morphemes by value so each `DictToken` is moved into its
    // span instead of cloned.
    let mut nodes = nodes.into_iter();
    let first = nodes.next().expect("non-empty morpheme list");
    let mut spans = Vec::new();
    let mut cur_start = first.start_byte;
    let mut cur_end = first.end_byte;
    let mut cur_span_prev_cost = 0i64;
    let mut cur_last_total_cost = first.best_total_cost;
    let mut cur_stage1_prev_rid = start_prev_rid;
    let mut cur_has_stage1_oov = first.kata_oov_kind != KataOovKind::None;
    let mut attach_next_to_prefix = first.token.role == PosRole::Prefix;
    let mut cur_tokens = vec![first.token];

    for node in nodes {
        let role = node.token.role;
        let should_attach = role == PosRole::Functional || attach_next_to_prefix;
        if should_attach {
            cur_end = node.end_byte;
            cur_last_total_cost = node.best_total_cost;
            cur_has_stage1_oov |= node.kata_oov_kind != KataOovKind::None;
            cur_tokens.push(node.token);
            attach_next_to_prefix = role == PosRole::Prefix;
        } else {
            let prev_span_last_rid = cur_tokens.last().map(|t| t.rid).unwrap_or(BOS_EOS_ID);
            spans.push(BunsetsuSpan {
                start_byte: cur_start,
                end_byte: cur_end,
                tokens: cur_tokens,
                stage1_span_cost: cur_last_total_cost.saturating_sub(cur_span_prev_cost),
                stage1_prev_rid: cur_stage1_prev_rid,
                has_stage1_oov: cur_has_stage1_oov,
            });
            cur_span_prev_cost = cur_last_total_cost;
            cur_stage1_prev_rid = prev_span_last_rid;
            cur_start = node.start_byte;
            cur_end = node.end_byte;
            cur_last_total_cost = node.best_total_cost;
            cur_has_stage1_oov = node.kata_oov_kind != KataOovKind::None;
            cur_tokens = vec![node.token];
            attach_next_to_prefix = role == PosRole::Prefix;
        }
    }
    spans.push(BunsetsuSpan {
        start_byte: cur_start,
        end_byte: cur_end,
        tokens: cur_tokens,
        stage1_span_cost: cur_last_total_cost.saturating_sub(cur_span_prev_cost),
        stage1_prev_rid: cur_stage1_prev_rid,
        has_stage1_oov: cur_has_stage1_oov,
    });
    spans
}
