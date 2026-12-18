use momoji::ime::mozc_dict::{DictToken, PosRole};
use momoji::ime::KkcDictionary;
use std::sync::Arc;

/// Shares a single `mmap`-loaded dictionary (e.g. `MozcMmapDictionary`) across scenarios
/// without re-opening or copying underlying tables.
pub struct SharedKkcDictionary(pub Arc<dyn KkcDictionary + Send + Sync>);

impl KkcDictionary for SharedKkcDictionary {
    fn pos_count(&self) -> usize {
        self.0.pos_count()
    }

    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
        self.0.lookup_exact(yomi, max_results)
    }

    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
        per_reading_limit: usize,
    ) -> Vec<DictToken> {
        self.0
            .lookup_common_prefixes(text, start_byte, max_chars, per_reading_limit)
    }

    fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32 {
        self.0.transition_cost(prev_rid, next_lid)
    }

    fn pos_role(&self, lid: usize) -> PosRole {
        self.0.pos_role(lid)
    }
}

/// Deterministic mini KKC dictionary used ONLY for the asset-free fallback (bundled assets
/// missing and `--allow-empty-assets` set), so such runs still exercise two-stage conversion,
/// candidate bars, homophone notes, and learning persistence.
pub struct FallbackSimDictionary {
    entries: Vec<DictToken>,
}

impl FallbackSimDictionary {
    pub fn new() -> Self {
        let content = |yomi: &str, surface: &str, cost: i32| DictToken {
            yomi: yomi.to_string(),
            surface: surface.to_string(),
            lid: 1,
            rid: 1,
            cost,
            role: PosRole::Content,
            comment: None,
        };
        let func = |yomi: &str, surface: &str, cost: i32| DictToken {
            yomi: yomi.to_string(),
            surface: surface.to_string(),
            lid: 2,
            rid: 2,
            cost,
            role: PosRole::Functional,
            comment: None,
        };

        Self {
            entries: vec![
                content("きょう", "今日", 1000),
                content("きょう", "京", 2200),
                func("は", "は", 500),
                content("いい", "いい", 800),
                content("いい", "良い", 1200),
                content("てんき", "天気", 900),
                func("です", "です", 500),
                func("ね", "ね", 500),
                content("はかる", "測る", 900),
                content("はかる", "計る", 1100),
                content("はかる", "量る", 1300),
                content("はかる", "図る", 1500),
                content("ほしょう", "保障", 900),
                content("ほしょう", "保証", 1100),
                content("ほしょう", "補償", 1300),
            ],
        }
    }
}

impl KkcDictionary for FallbackSimDictionary {
    fn pos_count(&self) -> usize {
        10
    }

    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
        let mut matches: Vec<DictToken> = self
            .entries
            .iter()
            .filter(|tok| tok.yomi == yomi)
            .cloned()
            .collect();
        matches.sort_by_key(|tok| tok.cost);
        matches.truncate(max_results);
        matches
    }

    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
        per_reading_limit: usize,
    ) -> Vec<DictToken> {
        let tail = &text[start_byte..];
        let mut matches: Vec<DictToken> = self
            .entries
            .iter()
            .filter(|tok| tail.starts_with(&tok.yomi) && tok.yomi.chars().count() <= max_chars)
            .cloned()
            .collect();
        matches.sort_by_key(|tok| tok.cost);
        if per_reading_limit > 0 {
            let mut per_yomi = std::collections::HashMap::<String, usize>::new();
            matches.retain(|tok| {
                let count = per_yomi.entry(tok.yomi.clone()).or_insert(0);
                if *count < per_reading_limit {
                    *count += 1;
                    true
                } else {
                    false
                }
            });
        }
        matches
    }

    fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32 {
        if prev_rid == 1 && next_lid == 2 {
            50
        } else {
            100
        }
    }

    fn pos_role(&self, lid: usize) -> PosRole {
        if lid == 2 {
            PosRole::Functional
        } else {
            PosRole::Content
        }
    }
}
