use super::{
    CandidateMeta, KataOovState, LatticeNode, LearnedMorpheme, ViterbiKkcEngine, BOS_EOS_ID,
    CLAUSE_SYS_PER_READING_LIMIT, INF_COST, MAX_CANDIDATES_PER_CLAUSE, STAGE1_SYS_LEARNING_DIVISOR,
    STAGE1_SYS_LEARNING_MIN_DELTA, UNKNOWN_CHAR_COST,
};
use crate::ime::mozc_dict::{DictToken, PosRole};
use std::collections::{BinaryHeap, HashMap};

const MAX_ASTAR_POPS: usize = 512;
const MAX_NODE_VISITS: usize = 64;
const ASTAR_BEAM_MARGIN: i64 = 14_000;
const EOS_SENTINEL: usize = usize::MAX;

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

impl ViterbiKkcEngine {
    /// Single-clause Forward Viterbi + Backward A* N-best path generator.
    /// Returns `(surface, total_cost, first_content_comment, meta, path_boost_applied)`.
    pub(in crate::ime) fn clause_nbest_paths(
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
            kata_oov_state: KataOovState::None,
            oov_run_chars: 0,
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
            let pos_tokens =
                self.collect_position_tokens(clause_yomi, i, CLAUSE_SYS_PER_READING_LIMIT, true);
            let mut starts_here: Vec<usize> = Vec::with_capacity(pos_tokens.total_len() + 1);
            let mut has_single_char = false;

            for (is_sys, t) in pos_tokens.into_iter_tagged() {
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
                        kata_oov_state: KataOovState::None,
                        oov_run_chars: 0,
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
                    kata_oov_state: KataOovState::None,
                    oov_run_chars: 0,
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
}
