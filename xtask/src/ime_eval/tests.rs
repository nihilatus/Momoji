use super::classify::{classify_aligned_clause_error, is_kana_kanji_style_variation};
use super::corpus::{parse_spans_field, span_boundary_map};
use super::runner::levenshtein_chars;
use super::{ErrorCategory, GoldSpan};
use momoji::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use std::collections::HashMap;

struct MockDict {
    entries: HashMap<String, Vec<DictToken>>,
}

impl MockDict {
    fn with_tokens(tokens: Vec<(&str, &str, usize, i32)>) -> Self {
        let mut entries: HashMap<String, Vec<DictToken>> = HashMap::new();
        for (yomi, surface, lid, cost) in tokens {
            entries
                .entry(yomi.to_string())
                .or_default()
                .push(DictToken {
                    yomi: yomi.to_string(),
                    surface: surface.to_string(),
                    lid,
                    rid: lid,
                    cost,
                    role: PosRole::Content,
                    comment: None,
                });
        }
        Self { entries }
    }
}

impl KkcDictionary for MockDict {
    fn pos_count(&self) -> usize {
        3000
    }

    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
        self.entries
            .get(yomi)
            .map(|v| v.iter().take(max_results).cloned().collect())
            .unwrap_or_default()
    }

    fn lookup_common_prefixes(
        &self,
        _text: &str,
        _start_byte: usize,
        _max_chars: usize,
        _per_reading_limit: usize,
    ) -> Vec<DictToken> {
        Vec::new()
    }

    fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
        0
    }

    fn pos_role(&self, _lid: usize) -> PosRole {
        PosRole::Content
    }
}

#[test]
fn levenshtein_chars_handles_multibyte_japanese() {
    assert_eq!(levenshtein_chars("雨が降る", "雨が降る"), 0);
    assert_eq!(levenshtein_chars("雨がフル", "雨が降る"), 2);
    assert_eq!(levenshtein_chars("こと", "事"), 2);
    assert_eq!(levenshtein_chars("早い", "速い"), 1);
}

#[test]
fn spans_parse_and_alignment_detects_misaligned_clause() {
    let spans = parse_spans_field("今日=きょう|は=は|雨=あめ").unwrap();
    let (map, offsets) = span_boundary_map(&spans);
    assert_eq!(offsets.len(), 4);
    assert_eq!(map.get(&0), Some(&0));
    assert_eq!(map.get(&"きょう".len()), Some(&1));
    assert!(!map.contains_key(&"きょ".len()));
}

#[test]
fn kana_kanji_style_accepts_hira_kanji_and_rejects_katakana_and_homophones() {
    assert!(is_kana_kanji_style_variation("こと", "事"));
    assert!(is_kana_kanji_style_variation("いる", "居る"));
    assert!(is_kana_kanji_style_variation("現れる", "現われる"));
    // Must NEVER treat katakana vs kanji or kanji homophones as style noise!
    assert!(!is_kana_kanji_style_variation("フル", "降る"));
    assert!(!is_kana_kanji_style_variation("ハズレ", "外れ"));
    assert!(!is_kana_kanji_style_variation("早い", "速い"));
    assert!(!is_kana_kanji_style_variation("橋", "箸"));
}

#[test]
fn classifier_distinguishes_missing_pos_homophone_oov_and_pruning() {
    let dict = MockDict::with_tokens(vec![
        ("ふる", "フル", 1931, 3080),
        ("ふる", "降る", 837, 3411),
        ("はし", "橋", 1851, 3200),
        ("はし", "箸", 1851, 3500),
    ]);
    let mut id_def = HashMap::new();
    id_def.insert(1931, "名詞,形容動詞語幹,*,*".to_string());
    id_def.insert(837, "動詞,自立,*,*".to_string());
    id_def.insert(1851, "名詞,一般,*,*".to_string());

    let (cat_pos, _) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "降る".to_string(),
            yomi: "ふる".to_string(),
        }],
        "ふる",
        "フル",
        &["フル", "降る"],
        "降る",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_pos, ErrorCategory::MissingPos);

    let (cat_homo, _) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "箸".to_string(),
            yomi: "はし".to_string(),
        }],
        "はし",
        "橋",
        &["橋", "箸"],
        "箸",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_homo, ErrorCategory::HomophoneSamePos);

    let (cat_prune, _) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "箸".to_string(),
            yomi: "はし".to_string(),
        }],
        "はし",
        "橋",
        &["橋"],
        "箸",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_prune, ErrorCategory::CandidatePruningOrRerank);

    let (cat_oov, _) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "幻蒼術".to_string(),
            yomi: "げんそうじゅつ".to_string(),
        }],
        "げんそうじゅつ",
        "ゲンソウジュツ",
        &["ゲンソウジュツ"],
        "幻蒼術",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_oov, ErrorCategory::MissingWordOrOov);
}

#[test]
fn classifier_handles_noun_subtype_katakana_pos_and_verb_stem_okurigana() {
    let dict = MockDict::with_tokens(vec![
        ("こうじょう", "工場", 1851, 3929),
        ("こうじょう", "向上", 1841, 3291),
        ("はずれ", "外れ", 1931, 4306),
        ("はずれ", "ハズレ", 1851, 5204),
        ("つい", "注い", 701, 4100),
        ("つい", "継い", 701, 3800),
    ]);
    let mut id_def = HashMap::new();
    id_def.insert(1851, "名詞,一般,*,*".to_string());
    id_def.insert(1841, "名詞,サ変接続,*,*".to_string());
    id_def.insert(1931, "名詞,形容動詞語幹,*,*".to_string());
    id_def.insert(701, "動詞,自立,*,*".to_string());

    // Same top-level POS (名詞,一般 vs 名詞,サ変接続) -> HomophoneSamePos, not MissingPos.
    let (cat_noun_sub, diag_sub) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "工場".to_string(),
            yomi: "こうじょう".to_string(),
        }],
        "こうじょう",
        "向上",
        &["向上", "工場"],
        "工場",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_noun_sub, ErrorCategory::HomophoneSamePos);
    assert!(diag_sub.contains("pos_subtype_diff"));

    // Katakana noun vs kanji na-adjective stem -> preserves true MissingPos.
    let (cat_hazure, _) = classify_aligned_clause_error(
        &[GoldSpan {
            surface: "外れ".to_string(),
            yomi: "はずれ".to_string(),
        }],
        "はずれ",
        "ハズレ",
        &["ハズレ", "外れ"],
        "外れ",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_hazure, ErrorCategory::MissingPos);

    // NDL splits verb stem `注=つ` from `い=い`; okurigana extension matches Mozc `注い/継い`.
    let (cat_stem, diag_stem) = classify_aligned_clause_error(
        &[
            GoldSpan {
                surface: "注".to_string(),
                yomi: "つ".to_string(),
            },
            GoldSpan {
                surface: "い".to_string(),
                yomi: "い".to_string(),
            },
            GoldSpan {
                surface: "だ".to_string(),
                yomi: "だ".to_string(),
            },
        ],
        "ついだ",
        "継いだ",
        &["継いだ", "注いだ"],
        "注いだ",
        "",
        &dict,
        &id_def,
    );
    assert_eq!(cat_stem, ErrorCategory::HomophoneSamePos);
    assert!(diag_stem.contains("ext_diff=つい"));
}
