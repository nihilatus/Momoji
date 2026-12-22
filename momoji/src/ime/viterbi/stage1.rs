use super::{
    hiragana_to_katakana, BunsetsuSpan, KataOovState, LatticeNode, ViterbiKkcEngine, BOS_EOS_ID,
    INF_COST, STAGE1_SYS_LEARNING_DIVISOR, STAGE1_SYS_LEARNING_MIN_DELTA, UNKNOWN_CHAR_COST,
};
use crate::ime::mozc_dict::{DictToken, PosRole};
use crate::ime::user_dict::{LEARNED_OOV_BASE_COST, MOZC_POS_GENERAL_NOUN};

const SENTENCE_SYS_PER_READING_LIMIT: usize = 48;

// O(N) 6-state Katakana OOV chain costs.
const MAX_KATA_OOV_RUN_CHARS: u16 = 16;
const KATA_OOV_OPEN_COST: i64 = 5200;
const KATA_OOV_PLAIN_CHAR_COST: i64 = 2200;
const KATA_OOV_STRONG_DISCOUNT: i64 = 3000;
const KATA_OOV_STRONG_CHAR_COST: i64 = 650;
const KATA_OOV_NEAR_CUE_CHAR_COST: i64 = 1750;
const KATA_OOV_SINGLE_CHAR_EXIT_PENALTY: i64 = 4000;

fn is_kata_oov_char(ch: char) -> bool {
    (('\u{3041}'..='\u{3096}').contains(&ch) && ch != 'を') || matches!(ch, 'ー' | '・')
}

fn is_kata_oov_common_particle(ch: char) -> bool {
    matches!(ch, 'は' | 'が' | 'の' | 'に' | 'で' | 'と' | 'も')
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

impl ViterbiKkcEngine {
    pub(super) fn viterbi_best_morphemes(
        &self,
        text: &str,
        start_prev_rid: usize,
    ) -> Vec<LatticeNode> {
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
            kata_oov_state: KataOovState::None,
            oov_run_chars: 0,
        });
        ends_at[0].push(0);

        for (i, ch) in text.char_indices() {
            if ends_at[i].is_empty() {
                continue;
            }
            let single_end = i + ch.len_utf8();
            let pos_tokens =
                self.collect_position_tokens(text, i, SENTENCE_SYS_PER_READING_LIMIT, false);
            let mut starts_here: Vec<usize> = Vec::with_capacity(pos_tokens.total_len() + 4);
            let mut has_single_char = false;

            for (is_sys, t) in pos_tokens.into_iter_tagged() {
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
                        kata_oov_state: KataOovState::None,
                        oov_run_chars: 0,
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
                    kata_oov_state: KataOovState::None,
                    oov_run_chars: 0,
                });
                starts_here.push(idx);
            }

            // O(N) 6-state Katakana OOV chain nodes (memoryless per state so
            // PlainLen1/StrongLen1 single-char exit penalties preserve optimal substructure).
            if is_kata_oov_char(ch) {
                let mut has_none_in = false;
                let mut has_plain_in = false;
                let mut has_strong_cue0_or_len1_in = false;
                let mut has_strong_cue1_in = false;
                let mut has_strong_far_in = false;
                for &p in &ends_at[i] {
                    match nodes[p].kata_oov_state {
                        KataOovState::None => has_none_in = true,
                        KataOovState::PlainLen1 | KataOovState::PlainLen2Plus => {
                            has_plain_in = true;
                        }
                        KataOovState::StrongLen1 | KataOovState::StrongCue0 => {
                            has_strong_cue0_or_len1_in = true;
                        }
                        KataOovState::StrongCue1 => has_strong_cue1_in = true,
                        KataOovState::StrongFar => has_strong_far_in = true,
                    }
                }
                let has_strong_in =
                    has_strong_cue0_or_len1_in || has_strong_cue1_in || has_strong_far_in;
                let is_strong_single = is_strong_kata_single_char(ch);
                let mut push_oov = |state: KataOovState, end_byte: usize, run_chars: u16| {
                    let s_str = &text[i..end_byte];
                    let idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_byte: i,
                        end_byte,
                        token: DictToken {
                            yomi: s_str.to_string(),
                            surface: s_str.to_string(),
                            lid: MOZC_POS_GENERAL_NOUN,
                            rid: MOZC_POS_GENERAL_NOUN,
                            cost: 0,
                            role: PosRole::Content,
                            comment: None,
                        },
                        word_cost: 0,
                        best_total_cost: INF_COST,
                        prev_idx: None,
                        kata_oov_state: state,
                        oov_run_chars: run_chars,
                    });
                    starts_here.push(idx);
                };

                if !is_strong_single {
                    if has_none_in {
                        push_oov(KataOovState::PlainLen1, single_end, 1);
                    }
                    if has_plain_in {
                        push_oov(KataOovState::PlainLen2Plus, single_end, 1);
                    }
                    if has_strong_cue0_or_len1_in {
                        push_oov(KataOovState::StrongCue1, single_end, 1);
                    }
                    if has_strong_cue1_in || has_strong_far_in {
                        push_oov(KataOovState::StrongFar, single_end, 1);
                    }
                } else {
                    if has_none_in {
                        push_oov(KataOovState::StrongLen1, single_end, 1);
                    }
                    if has_plain_in || has_strong_in {
                        push_oov(KataOovState::StrongCue0, single_end, 1);
                    }
                }

                if let Some(digraph_len) = strong_kata_digraph_bytes(&text[i..]) {
                    let digraph_end = i + digraph_len;
                    if digraph_end <= len {
                        push_oov(KataOovState::StrongCue0, digraph_end, 2);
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
                state: KataOovState,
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
                    let is_particle = matches!(
                        n.kata_oov_state,
                        KataOovState::StrongCue1 | KataOovState::StrongFar
                    ) && n
                        .token
                        .yomi
                        .chars()
                        .next()
                        .is_some_and(is_kata_oov_common_particle);
                    StartMeta {
                        idx: next_idx,
                        state: n.kata_oov_state,
                        is_particle,
                        run_chars: n.oov_run_chars,
                        lid: n.token.lid,
                        rid: n.token.rid,
                        word_cost: n.word_cost,
                    }
                })
                .collect();

            for &prev_idx in &ends_at[i] {
                let (prev_rid, prev_cost, prev_state, prev_run_chars) = {
                    let prev_node = &nodes[prev_idx];
                    (
                        prev_node.token.rid,
                        prev_node.best_total_cost,
                        prev_node.kata_oov_state,
                        prev_node.oov_run_chars,
                    )
                };
                let prev_exit_pen = if prev_state.is_len1() {
                    KATA_OOV_SINGLE_CHAR_EXIT_PENALTY
                } else {
                    0
                };
                for meta in &start_metas {
                    let run_len = if prev_state == KataOovState::None {
                        meta.run_chars
                    } else {
                        prev_run_chars.saturating_add(meta.run_chars)
                    };
                    if meta.state.is_oov()
                        && prev_state.is_oov()
                        && run_len > MAX_KATA_OOV_RUN_CHARS
                    {
                        continue;
                    }
                    let total = match meta.state {
                        KataOovState::None => {
                            let conn = if prev_idx == 0 && meta.lid == 0 && meta.rid == 0 {
                                0i64
                            } else {
                                self.dictionary.transition_cost(prev_rid, meta.lid) as i64
                            };
                            prev_cost
                                .saturating_add(conn)
                                .saturating_add(prev_exit_pen)
                                .saturating_add(meta.word_cost)
                        }
                        KataOovState::PlainLen1 => {
                            if prev_state != KataOovState::None {
                                continue;
                            }
                            let conn = self
                                .dictionary
                                .transition_cost(prev_rid, MOZC_POS_GENERAL_NOUN)
                                as i64;
                            prev_cost
                                .saturating_add(conn)
                                .saturating_add(KATA_OOV_OPEN_COST)
                                .saturating_add(KATA_OOV_PLAIN_CHAR_COST)
                        }
                        KataOovState::PlainLen2Plus => match prev_state {
                            KataOovState::PlainLen1 | KataOovState::PlainLen2Plus => {
                                prev_cost.saturating_add(KATA_OOV_PLAIN_CHAR_COST)
                            }
                            _ => continue,
                        },
                        KataOovState::StrongLen1 => {
                            if prev_state != KataOovState::None {
                                continue;
                            }
                            let conn = self
                                .dictionary
                                .transition_cost(prev_rid, MOZC_POS_GENERAL_NOUN)
                                as i64;
                            prev_cost
                                .saturating_add(conn)
                                .saturating_add(KATA_OOV_OPEN_COST)
                                .saturating_sub(KATA_OOV_STRONG_DISCOUNT)
                                .saturating_add(KATA_OOV_STRONG_CHAR_COST)
                        }
                        KataOovState::StrongCue0 => {
                            let step_cost = KATA_OOV_STRONG_CHAR_COST * i64::from(meta.run_chars);
                            match prev_state {
                                KataOovState::None => {
                                    if meta.run_chars < 2 {
                                        continue;
                                    }
                                    let conn = self
                                        .dictionary
                                        .transition_cost(prev_rid, MOZC_POS_GENERAL_NOUN)
                                        as i64;
                                    prev_cost
                                        .saturating_add(conn)
                                        .saturating_add(KATA_OOV_OPEN_COST)
                                        .saturating_sub(KATA_OOV_STRONG_DISCOUNT)
                                        .saturating_add(step_cost)
                                }
                                KataOovState::PlainLen1 | KataOovState::PlainLen2Plus => prev_cost
                                    .saturating_sub(KATA_OOV_STRONG_DISCOUNT)
                                    .saturating_add(step_cost),
                                KataOovState::StrongLen1
                                | KataOovState::StrongCue0
                                | KataOovState::StrongCue1
                                | KataOovState::StrongFar => prev_cost.saturating_add(step_cost),
                            }
                        }
                        KataOovState::StrongCue1 => match prev_state {
                            KataOovState::StrongLen1 | KataOovState::StrongCue0 => {
                                let char_cost = if meta.is_particle {
                                    KATA_OOV_PLAIN_CHAR_COST
                                } else {
                                    KATA_OOV_NEAR_CUE_CHAR_COST
                                };
                                prev_cost.saturating_add(char_cost)
                            }
                            _ => continue,
                        },
                        KataOovState::StrongFar => match prev_state {
                            KataOovState::StrongCue1 => {
                                let char_cost = if meta.is_particle {
                                    KATA_OOV_PLAIN_CHAR_COST
                                } else {
                                    KATA_OOV_NEAR_CUE_CHAR_COST
                                };
                                prev_cost.saturating_add(char_cost)
                            }
                            KataOovState::StrongFar => {
                                prev_cost.saturating_add(KATA_OOV_PLAIN_CHAR_COST)
                            }
                            _ => continue,
                        },
                    };
                    let next_node = &mut nodes[meta.idx];
                    if total < next_node.best_total_cost {
                        next_node.best_total_cost = total;
                        next_node.prev_idx = Some(prev_idx);
                        next_node.oov_run_chars = run_len;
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
            let exit_pen = if last.kata_oov_state.is_len1() {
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
            if !raw_path[pos].kata_oov_state.is_oov() {
                merged.push(raw_path[pos].clone());
                pos += 1;
                continue;
            }
            let start_idx = pos;
            let start_byte = raw_path[start_idx].start_byte;
            let mut end_byte = raw_path[start_idx].end_byte;
            pos += 1;
            while pos < raw_path.len() && raw_path[pos].kata_oov_state.is_oov() {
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
                kata_oov_state: raw_path[pos - 1].kata_oov_state,
                oov_run_chars: 0,
            });
        }
        merged
    }
}

pub(super) fn group_morphemes_into_bunsetsu(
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
    let mut cur_has_stage1_oov = first.kata_oov_state.is_oov();
    let mut attach_next_to_prefix = first.token.role == PosRole::Prefix;
    let mut cur_tokens = vec![first.token];

    for node in nodes {
        let role = node.token.role;
        let should_attach = role == PosRole::Functional || attach_next_to_prefix;
        if should_attach {
            cur_end = node.end_byte;
            cur_last_total_cost = node.best_total_cost;
            cur_has_stage1_oov |= node.kata_oov_state.is_oov();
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
            cur_has_stage1_oov = node.kata_oov_state.is_oov();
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
