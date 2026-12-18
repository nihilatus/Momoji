use crate::ime::homophone_notes;
#[cfg(test)]
use crate::ime::mozc_dict::EmptyKkcDictionary;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::user_dict::UserDictionaryStore;
use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display};
use std::collections::{HashMap, HashSet};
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
pub struct BunsetsuClause {
    pub yomi: String,
    pub candidates: Vec<KkcCandidate>,
    pub selected_index: usize,
}

impl BunsetsuClause {
    pub fn current_surface(&self) -> &str {
        self.candidates
            .get(self.selected_index)
            .map(|c| c.surface.as_str())
            .unwrap_or(self.yomi.as_str())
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
const MAX_CANDIDATES_PER_CLAUSE: usize = 30;
const INF_COST: i64 = i64::MAX / 4;

#[derive(Clone)]
struct LatticeNode {
    start_byte: usize,
    end_byte: usize,
    token: DictToken,
    best_total_cost: i64,
    prev_idx: Option<usize>,
}

struct BunsetsuSpan {
    start_byte: usize,
    end_byte: usize,
    tokens: Vec<DictToken>,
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
        mut stats: Option<&mut ConvertPerfStats>,
    ) -> Vec<BunsetsuClause> {
        if full_yomi.is_empty() {
            return Vec::new();
        }
        let t_vit = stats.as_ref().map(|_| Instant::now());
        let morphemes = self.viterbi_best_morphemes(full_yomi, BOS_EOS_ID);
        if let (Some(t), Some(st)) = (t_vit, stats.as_deref_mut()) {
            st.viterbi_us = st.viterbi_us.saturating_add(duration_us(t.elapsed()));
            st.morphemes = st.morphemes.saturating_add(morphemes.len());
        }
        let grouped = group_morphemes_into_bunsetsu(full_yomi, morphemes);

        let mut result = Vec::with_capacity(grouped.len());
        let mut prev_rid = BOS_EOS_ID;
        for span in grouped {
            let clause_yomi = &full_yomi[span.start_byte..span.end_byte];
            let primary_surface: String = span.tokens.iter().map(|t| t.surface.as_str()).collect();
            let t_clause = stats.as_ref().map(|_| Instant::now());
            let mut inner_us = 0u64;
            let candidates = self.build_clause_candidates(
                clause_yomi,
                prev_rid,
                Some(primary_surface.as_str()),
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
            result.push(BunsetsuClause {
                yomi: clause_yomi.to_string(),
                candidates,
                selected_index: 0,
            });
            prev_rid = span.tokens.last().map(|t| t.rid).unwrap_or(BOS_EOS_ID);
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

        let perf_t0 = perf_debug_enabled().then(Instant::now);
        let mut perf_stats = perf_t0.map(|_| ConvertPerfStats::default());

        let t_vit = perf_stats.as_ref().map(|_| Instant::now());
        let resized_morphemes = self.viterbi_best_morphemes(resized_yomi, BOS_EOS_ID);
        if let (Some(t), Some(st)) = (t_vit, perf_stats.as_mut()) {
            st.viterbi_us = st.viterbi_us.saturating_add(duration_us(t.elapsed()));
            st.morphemes = st.morphemes.saturating_add(resized_morphemes.len());
        }
        let resized_primary: String = resized_morphemes
            .iter()
            .map(|n| n.token.surface.as_str())
            .collect();
        let t_clause = perf_stats.as_ref().map(|_| Instant::now());
        let mut inner_us = 0u64;
        let resized_candidates = self.build_clause_candidates(
            resized_yomi,
            BOS_EOS_ID,
            Some(&resized_primary),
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
        };

        let mut out = Vec::with_capacity(clauses.len() + 1);
        out.extend_from_slice(&clauses[..clause_index]);
        out.push(resized_clause);
        if !rest_yomi.is_empty() {
            out.extend(self.convert_sentence_inner(rest_yomi, perf_stats.as_mut()));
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
            best_total_cost: 0,
            prev_idx: None,
        });
        ends_at[0].push(0);

        for (i, ch) in text.char_indices() {
            if ends_at[i].is_empty() {
                continue;
            }
            let single_end = i + ch.len_utf8();
            let sys_tokens = self.dictionary.lookup_common_prefixes(text, i, 16, 20);
            let usr_tokens = self.user_store.lookup_user_prefixes(text, i, 16);

            let mut starts_here: Vec<usize> =
                Vec::with_capacity(sys_tokens.len() + usr_tokens.len() + 1);
            let mut has_single_char = false;

            for t in usr_tokens.into_iter().chain(sys_tokens) {
                let end = i + t.yomi.len();
                if end <= len {
                    if end == single_end {
                        has_single_char = true;
                    }
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte: end,
                        token: t,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                    });
                    starts_here.push(idx);
                    ends_at[end].push(idx);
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
                    best_total_cost: INF_COST,
                    prev_idx: None,
                });
                starts_here.push(idx);
                ends_at[single_end].push(idx);
            }

            let incoming = &ends_at[i];
            for next_idx in starts_here {
                let (tok_cost, tok_lid, tok_rid, learn_delta) = {
                    let tok = &nodes[next_idx].token;
                    (
                        tok.cost as i64,
                        tok.lid,
                        tok.rid,
                        self.user_store.learning_cost_delta(&tok.yomi, &tok.surface) as i64,
                    )
                };
                let word_cost = tok_cost + learn_delta;

                let mut best_cost = INF_COST;
                let mut best_prev = None;
                for &prev_idx in incoming {
                    let prev_node = &nodes[prev_idx];
                    let conn = if prev_idx == 0 && tok_lid == 0 && tok_rid == 0 {
                        0i64
                    } else {
                        self.dictionary
                            .transition_cost(prev_node.token.rid, tok_lid)
                            as i64
                    };
                    let total = prev_node.best_total_cost + conn + word_cost;
                    if total < best_cost {
                        best_cost = total;
                        best_prev = Some(prev_idx);
                    }
                }
                nodes[next_idx].best_total_cost = best_cost;
                nodes[next_idx].prev_idx = best_prev;
            }
        }

        let mut best_final = None;
        let mut best_final_cost = INF_COST;
        for &last_idx in &ends_at[len] {
            let last = &nodes[last_idx];
            let eos_conn = self.dictionary.transition_cost(last.token.rid, BOS_EOS_ID) as i64;
            let total = last.best_total_cost + eos_conn;
            if total < best_final_cost {
                best_final_cost = total;
                best_final = Some(last_idx);
            }
        }

        let mut path = Vec::new();
        let mut cur = best_final;
        while let Some(idx) = cur {
            if idx == 0 {
                break;
            }
            path.push(nodes[idx].clone());
            cur = nodes[idx].prev_idx;
        }
        path.reverse();
        path
    }

    fn build_clause_candidates(
        &self,
        clause_yomi: &str,
        prev_rid: usize,
        preferred_first_surface: Option<&str>,
        mut inner_viterbi_us: Option<&mut u64>,
    ) -> Vec<KkcCandidate> {
        struct Scored {
            surface: String,
            score: i32,
            custom_comment: Option<String>,
        }

        let mut best_by_surface: HashMap<String, Scored> = HashMap::with_capacity(32);

        let offer_into = |map: &mut HashMap<String, Scored>,
                          user_store: &UserDictionaryStore,
                          surface: String,
                          raw_score: i32,
                          custom_comment: Option<String>| {
            if surface.is_empty() {
                return;
            }
            let learned_delta = user_store.learning_cost_delta(clause_yomi, &surface);
            let final_score = raw_score.saturating_add(learned_delta);
            match map.get_mut(&surface) {
                Some(prev) => {
                    if final_score < prev.score {
                        prev.score = final_score;
                        if custom_comment.is_some() {
                            prev.custom_comment = custom_comment;
                        }
                    } else if prev.custom_comment.is_none() && custom_comment.is_some() {
                        prev.custom_comment = custom_comment;
                    }
                }
                None => {
                    map.insert(
                        surface.clone(),
                        Scored {
                            surface,
                            score: final_score,
                            custom_comment,
                        },
                    );
                }
            }
        };

        // 1. User dictionary exact matches
        for ut in self.user_store.lookup_user_exact(clause_yomi) {
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                ut.surface,
                ut.cost - 1200,
                ut.comment,
            );
        }

        // 2. System dictionary exact full-clause matches
        for st in self.dictionary.lookup_exact(clause_yomi, 32) {
            let conn = self.dictionary.transition_cost(prev_rid, st.lid);
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                st.surface,
                conn + st.cost,
                st.comment,
            );
        }

        // 3. Stem + Functional suffix compound candidates
        let char_offsets: Vec<usize> = clause_yomi.char_indices().map(|(i, _)| i).collect();
        if char_offsets.len() >= 2 {
            let max_split = (char_offsets.len() - 1).min(12);
            for split_chars in 1..=max_split {
                let tail_chars = char_offsets.len() - split_chars;
                if tail_chars > 6 {
                    continue;
                }
                let split_byte = char_offsets[split_chars];
                let stem_yomi = &clause_yomi[..split_byte];
                let tail_yomi = &clause_yomi[split_byte..];

                let t_inner = inner_viterbi_us.as_ref().map(|_| Instant::now());
                let tail_nodes = self.viterbi_best_morphemes(tail_yomi, BOS_EOS_ID);
                if let (Some(t), Some(acc)) = (t_inner, inner_viterbi_us.as_deref_mut()) {
                    *acc = acc.saturating_add(duration_us(t.elapsed()));
                }
                if tail_nodes.is_empty()
                    || !tail_nodes
                        .iter()
                        .all(|n| n.token.role == PosRole::Functional)
                {
                    continue;
                }

                let first_tail_lid = tail_nodes[0].token.lid;
                let tail_internal_cost: i32 = tail_nodes.iter().map(|n| n.token.cost).sum();
                let tail_surface: String = tail_nodes
                    .iter()
                    .map(|n| n.token.surface.as_str())
                    .collect();

                let mut stem_tokens = self.user_store.lookup_user_exact(stem_yomi);
                stem_tokens.extend(self.dictionary.lookup_exact(stem_yomi, 16));

                for stem in stem_tokens {
                    if stem.role == PosRole::Functional {
                        continue;
                    }
                    let conn_in = self.dictionary.transition_cost(prev_rid, stem.lid);
                    let conn_mid = self.dictionary.transition_cost(stem.rid, first_tail_lid);
                    let stem_boost = self
                        .user_store
                        .learning_cost_delta(stem_yomi, &stem.surface)
                        / 2;
                    let compound = format!("{}{}", stem.surface, tail_surface);
                    let total_score =
                        conn_in + stem.cost + stem_boost + conn_mid + tail_internal_cost;
                    offer_into(
                        &mut best_by_surface,
                        &self.user_store,
                        compound,
                        total_score,
                        stem.comment,
                    );
                }
            }
        }

        // 4. Ensure Viterbi's contextual 1st choice is present
        if let Some(pref) = preferred_first_surface.filter(|s| !s.is_empty()) {
            let current_min = best_by_surface
                .values()
                .map(|s| s.score)
                .min()
                .unwrap_or(5000);
            let pref_learned = self.user_store.is_learned(clause_yomi, pref);
            let any_other_learned = best_by_surface
                .keys()
                .any(|k| k != pref && self.user_store.is_learned(clause_yomi, k));
            let target_score = if any_other_learned && !pref_learned {
                current_min + 1500
            } else {
                (current_min - 1).min(0)
            };
            offer_into(
                &mut best_by_surface,
                &self.user_store,
                pref.to_string(),
                target_score,
                None,
            );
        }

        let mut sorted: Vec<Scored> = best_by_surface.into_values().collect();
        sorted.sort_by_key(|s| s.score);
        sorted.truncate(MAX_CANDIDATES_PER_CLAUSE);

        let mut result = Vec::with_capacity(sorted.len() + 3);
        let mut seen = HashSet::with_capacity(sorted.len() + 4);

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
            }
        }

        // 5. Guaranteed Kana fallbacks
        let kata = hiragana_to_katakana(clause_yomi);
        let half_kata = hiragana_to_half_katakana(clause_yomi);
        for fb in [clause_yomi.to_string(), kata, half_kata] {
            if !fb.is_empty() && seen.insert(fb.clone()) {
                let note = homophone_notes::lookup(clause_yomi, &fb, None);
                let is_learned = self.user_store.is_learned(clause_yomi, &fb);
                result.push(KkcCandidate {
                    surface: fb,
                    yomi: clause_yomi.to_string(),
                    note,
                    is_learned,
                });
            }
        }

        result
    }
}

fn group_morphemes_into_bunsetsu(full_yomi: &str, nodes: Vec<LatticeNode>) -> Vec<BunsetsuSpan> {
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
        }];
    }

    // Consume the morphemes by value so each `DictToken` is moved into its
    // span instead of cloned.
    let mut nodes = nodes.into_iter();
    let first = nodes.next().expect("non-empty morpheme list");
    let mut spans = Vec::new();
    let mut cur_start = first.start_byte;
    let mut cur_end = first.end_byte;
    let mut attach_next_to_prefix = first.token.role == PosRole::Prefix;
    let mut cur_tokens = vec![first.token];

    for node in nodes {
        let role = node.token.role;
        let should_attach = role == PosRole::Functional || attach_next_to_prefix;
        if should_attach {
            cur_end = node.end_byte;
            cur_tokens.push(node.token);
            attach_next_to_prefix = role == PosRole::Prefix;
        } else {
            spans.push(BunsetsuSpan {
                start_byte: cur_start,
                end_byte: cur_end,
                tokens: cur_tokens,
            });
            cur_start = node.start_byte;
            cur_end = node.end_byte;
            cur_tokens = vec![node.token];
            attach_next_to_prefix = role == PosRole::Prefix;
        }
    }
    spans.push(BunsetsuSpan {
        start_byte: cur_start,
        end_byte: cur_end,
        tokens: cur_tokens,
    });
    spans
}
