use super::{
    hiragana_to_half_katakana, hiragana_to_katakana, CandidateMeta, KkcCandidate, LearnedMorpheme,
    ViterbiKkcEngine, CLAUSE_SYS_PER_READING_LIMIT, MAX_CANDIDATES_PER_CLAUSE,
};
use crate::ime::mozc_dict::PosRole;
use crate::ime::number_rewriter;
use crate::ime::single_kanji;
use crate::ime::user_dict::{UserDictionaryStore, LEARNED_OOV_BASE_COST, MOZC_POS_GENERAL_NOUN};
use crate::sys_util::duration_us;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

const LEARNED_OOV_MIN_BASE_COST: i32 = 1500;
const SINGLE_KANJI_MAX_YOMI_CHARS: usize = 4;
const SINGLE_KANJI_TAIL_LIMIT: usize = 8;

impl ViterbiKkcEngine {
    fn resolve_candidate_note(
        &self,
        yomi: &str,
        surface: &str,
        custom_comment: Option<&str>,
    ) -> Option<String> {
        if let Some(comment) = custom_comment {
            let trimmed = comment.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        if yomi.is_empty() || surface.is_empty() {
            return None;
        }
        self.note_provider.lookup_note(yomi, surface)
    }

    pub(super) fn build_clause_candidates(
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
                let note =
                    self.resolve_candidate_note(clause_yomi, &item.surface, comment.as_deref());
                let is_learned = self.user_store.is_learned(clause_yomi, &item.surface);
                result.push(KkcCandidate {
                    surface: item.surface,
                    reading: clause_yomi.to_string(),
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
                let note = self.resolve_candidate_note(clause_yomi, &surface, None);
                result.push(KkcCandidate {
                    surface: surface.clone(),
                    reading: clause_yomi.to_string(),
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
                let note = self.resolve_candidate_note(clause_yomi, &fb, None);
                let is_learned = self.user_store.is_learned(clause_yomi, &fb);
                result.push(KkcCandidate {
                    surface: fb.clone(),
                    reading: clause_yomi.to_string(),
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
