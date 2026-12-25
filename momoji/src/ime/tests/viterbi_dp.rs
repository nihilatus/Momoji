use super::*;

#[test]
fn note_provider_supplies_fallback_notes_and_custom_comments_win() {
    struct StubNotes;
    impl CandidateNoteProvider for StubNotes {
        fn lookup_note(&self, yomi: &str, surface: &str) -> Option<String> {
            match (yomi, surface) {
                ("はかる", "測る") => Some("stub:length".to_string()),
                ("はかる", "計る") => Some("stub:time".to_string()),
                ("あおい", "葵") => Some("stub:plant".to_string()),
                _ => None,
            }
        }
    }

    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "はかる".into(),
                surface: "測る".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "はかる".into(),
                surface: "計る".into(),
                lid: 1,
                rid: 1,
                cost: 1200,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };
    let mut user_store = UserDictionaryStore::in_memory();
    user_store.import_user_tsv("あおい\t葵\t人名\t  主人公・姉  \n", true);
    let engine =
        ViterbiKkcEngine::with_note_provider(Box::new(dict), user_store, Box::new(StubNotes));

    let hakaru = engine.convert_sentence("はかる");
    let measure = hakaru[0]
        .candidates
        .iter()
        .find(|c| c.surface == "測る")
        .expect("測る candidate");
    let time = hakaru[0]
        .candidates
        .iter()
        .find(|c| c.surface == "計る")
        .expect("計る candidate");
    assert_eq!(measure.note.as_deref(), Some("stub:length"));
    assert_eq!(time.note.as_deref(), Some("stub:time"));

    // Custom user_dict.tsv comment takes precedence over the injected provider.
    let aoi = engine.convert_sentence("あおい");
    let aoi_cand = aoi[0]
        .candidates
        .iter()
        .find(|c| c.surface == "葵")
        .expect("葵 candidate");
    assert_eq!(aoi_cand.note.as_deref(), Some("主人公・姉"));

    // Default NoopNoteProvider returns None when no custom comment exists.
    let noop = ViterbiKkcEngine::empty();
    let empty_hakaru = noop.convert_sentence("はかる");
    assert!(empty_hakaru[0].candidates.iter().all(|c| c.note.is_none()));
}

#[test]
fn resize_clause_preserves_left_and_right_context() {
    struct ContextSensitiveDict;
    impl KkcDictionary for ContextSensitiveDict {
        fn pos_count(&self) -> usize {
            10
        }
        fn lookup_exact(&self, yomi: &str, _max_results: usize) -> Vec<DictToken> {
            self.all().into_iter().filter(|t| t.yomi == yomi).collect()
        }
        fn lookup_common_prefixes(
            &self,
            text: &str,
            start_byte: usize,
            _max_chars: usize,
            _per_reading_limit: usize,
        ) -> Vec<DictToken> {
            let tail = &text[start_byte..];
            self.all()
                .into_iter()
                .filter(|t| tail.starts_with(&t.yomi))
                .collect()
        }
        fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32 {
            match (prev_rid, next_lid) {
                (3, 5) => -2000, // favors 乙 after 甲
                (4, 6) => -2000, // favors 丙 after 乙
                _ => 500,
            }
        }
        fn pos_role(&self, _lid: usize) -> PosRole {
            PosRole::Content
        }
    }
    impl ContextSensitiveDict {
        fn all(&self) -> Vec<DictToken> {
            vec![
                DictToken {
                    yomi: "あ".into(),
                    surface: "甲".into(),
                    lid: 1,
                    rid: 3,
                    cost: 100,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "い".into(),
                    surface: "乙".into(),
                    lid: 5,
                    rid: 4,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "い".into(),
                    surface: "誤".into(),
                    lid: 7,
                    rid: 7,
                    cost: 500,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "う".into(),
                    surface: "丙".into(),
                    lid: 6,
                    rid: 6,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "う".into(),
                    surface: "偽".into(),
                    lid: 8,
                    rid: 8,
                    cost: 500,
                    role: PosRole::Content,
                    comment: None,
                },
            ]
        }
    }

    let engine = ViterbiKkcEngine::new(
        Box::new(ContextSensitiveDict),
        UserDictionaryStore::in_memory(),
    );
    let clauses = engine.convert_sentence("あいう");
    assert_eq!(clauses.len(), 3);
    assert_eq!(clauses[0].current_surface(), "甲");
    assert_eq!(clauses[1].current_surface(), "乙");
    assert_eq!(clauses[2].current_surface(), "丙");

    // Expand clause 1 from "い" to "いう", then shrink back to "い".
    let grown = engine.resize_clause(&clauses, 1, 1);
    assert_eq!(grown.len(), 2);
    assert_eq!(grown[1].prev_rid, 3);
    let shrunk = engine.resize_clause(&grown, 1, -1);
    assert_eq!(shrunk.len(), 3);
    assert_eq!(shrunk[1].prev_rid, 3);
    assert_eq!(shrunk[1].current_surface(), "乙");
    assert_eq!(shrunk[2].prev_rid, 4);
    assert_eq!(shrunk[2].current_surface(), "丙");
}

#[test]
fn static_fiction_tables_single_kanji_and_homophones() {
    assert!(single_kanji::lookup("りん").contains(&"凜"));
    assert!(single_kanji::lookup("ほむら").contains(&"焔"));
    assert!(single_kanji::lookup("おぼろ").contains(&"朧"));
    assert!(single_kanji::lookup("みお").contains(&"澪"));
    assert!(single_kanji::lookup("からす").contains(&"鴉"));
    assert!(!single_kanji::lookup("すい").contains(&"凪"));
    assert!(!single_kanji::lookup("せき").contains(&"刹"));

    // Learned single kanji floats to rank #1
    let mut engine = ViterbiKkcEngine::empty();
    engine.user_store.record_selection("ほむら", "焔");
    let clauses = engine.convert_sentence("ほむら");
    assert_eq!(clauses[0].candidates[0].surface, "焔");
}

#[test]
fn number_rewriter_parses_kana_and_formats_vertical_kanji() {
    use crate::ime::number_rewriter::{
        digits_to_fullwidth, digits_to_positional_kanji, kana_number_prefix_tokens,
        number_to_kanji_reading, parse_kana_number, parse_kana_number_for_lattice,
    };

    assert_eq!(parse_kana_number("ぜろ"), Some(0));
    assert_eq!(parse_kana_number("れい"), Some(0));
    assert_eq!(parse_kana_number("じゅうに"), Some(12));
    assert_eq!(parse_kana_number("さんびゃくろくじゅうご"), Some(365));
    assert_eq!(parse_kana_number("にせんにじゅうろく"), Some(2026));
    assert_eq!(parse_kana_number("いちまんにせん"), Some(12_000));
    assert_eq!(parse_kana_number("さんじゅうまんはっぴゃく"), Some(300_800));
    assert_eq!(parse_kana_number("いちおく"), Some(100_000_000));
    assert_eq!(parse_kana_number("じゅうじゅう"), None);
    assert_eq!(parse_kana_number("いちいち"), None);
    assert_eq!(parse_kana_number("きょう"), None);
    assert_eq!(parse_kana_number("しせん"), None);
    assert_eq!(parse_kana_number("くせん"), None);
    assert_eq!(parse_kana_number("しひゃく"), None);
    assert_eq!(parse_kana_number("くひゃく"), None);
    assert_eq!(parse_kana_number("よんせん"), Some(4000));
    assert_eq!(parse_kana_number("きゅうせん"), Some(9000));
    assert_eq!(parse_kana_number("よんひゃく"), Some(400));
    assert_eq!(parse_kana_number("きゅうひゃく"), Some(900));

    for fake_number_word in ["せんし", "せんく", "じゅうし", "じゅうく", "しじゅう"]
    {
        assert_eq!(parse_kana_number_for_lattice(fake_number_word), None);
        assert!(kana_number_prefix_tokens(fake_number_word, 0, false).is_empty());
    }
    assert_eq!(parse_kana_number_for_lattice("しちじゅう"), Some(70));
    assert_eq!(
        parse_kana_number_for_lattice("さんびゃくろくじゅうご"),
        Some(365)
    );
    assert_eq!(parse_kana_number_for_lattice("にせんごひゃく"), Some(2500));
    assert_eq!(
        parse_kana_number_for_lattice("せんきゅうひゃくきゅうじゅうきゅう"),
        Some(1999)
    );
    assert_eq!(parse_kana_number_for_lattice("いちおく"), Some(100_000_000));
    assert_eq!(parse_kana_number_for_lattice("にひゃくごじゅう"), Some(250));
    let year_tokens = kana_number_prefix_tokens("にせんにじゅうろく", 0, false);
    assert_eq!(year_tokens.len(), 1);
    assert_eq!(year_tokens[0].surface, "二千二十六");
    assert!((4800..=5200).contains(&year_tokens[0].cost));

    assert_eq!(digits_to_fullwidth("2026"), "２０２６");
    assert_eq!(digits_to_positional_kanji("2026"), "二〇二六");
    assert_eq!(number_to_kanji_reading(0), "零");
    assert_eq!(number_to_kanji_reading(12), "十二");
    assert_eq!(number_to_kanji_reading(365), "三百六十五");
    assert_eq!(number_to_kanji_reading(2026), "二千二十六");
    assert_eq!(number_to_kanji_reading(12_000), "一万二千");
    assert_eq!(number_to_kanji_reading(100_000_000), "一億");

    let year_cands: Vec<String> = number_rewriter::kana_number_candidates("にせんにじゅうろく")
        .into_iter()
        .map(|(s, _, _)| s)
        .collect();
    assert_eq!(
        year_cands,
        vec!["二千二十六", "二〇二六", "2026", "２０２６"]
    );
    let num_cands: Vec<String> = number_rewriter::kana_number_candidates("にひゃくごじゅう")
        .into_iter()
        .map(|(s, _, _)| s)
        .collect();
    assert_eq!(num_cands, vec!["二百五十", "二五〇", "250", "２５０"]);
}

#[test]
fn lazy_astar_high_fanout_tail_does_not_starve_low_cost_stems() {
    let mut entries = Vec::with_capacity(10 + 1 + 150 + 8);
    // 10 low-cost stem homophones
    for i in 0..10i32 {
        entries.push(DictToken {
            yomi: "ぷぷ".into(),
            surface: format!("幹{i}"),
            lid: 1,
            rid: 1,
            cost: 1000 + i * 20,
            role: PosRole::Content,
            comment: None,
        });
    }
    // 1 best middle morpheme + 150 slightly higher-cost distractor branches
    entries.push(DictToken {
        yomi: "ぺぺ".into(),
        surface: "中".into(),
        lid: 2,
        rid: 2,
        cost: 500,
        role: PosRole::Functional,
        comment: None,
    });
    for k in 0..150i32 {
        entries.push(DictToken {
            yomi: "ぺぺ".into(),
            surface: format!("干{k}"),
            lid: 2,
            rid: 2,
            cost: 900 + k,
            role: PosRole::Functional,
            comment: None,
        });
    }
    // 8 equal-cost tail nodes that previously overflowed MAX_ASTAR_HEAP_SIZE (1024)
    for _ in 0..8 {
        entries.push(DictToken {
            yomi: "ぽぽ".into(),
            surface: "尾".into(),
            lid: 2,
            rid: 2,
            cost: 500,
            role: PosRole::Functional,
            comment: None,
        });
    }

    let engine = ViterbiKkcEngine::new(
        Box::new(MockDict { entries }),
        UserDictionaryStore::in_memory(),
    );
    let paths = engine.clause_nbest_paths("ぷぷぺぺぽぽ", 0, 0, None);
    assert!(
        paths.len() >= 10,
        "expected >= 10 paths without starvation, got {}",
        paths.len()
    );
    for i in 0..10 {
        let expected_surface = format!("幹{i}中尾");
        let expected_cost = 2400 + (i as i64) * 20;
        assert_eq!(paths[i].0, expected_surface, "wrong surface at rank {i}");
        assert_eq!(paths[i].1, expected_cost, "wrong cost at rank {i}");
        if i > 0 {
            assert!(
                paths[i - 1].1 < paths[i].1,
                "costs must be strictly increasing at rank {i}"
            );
        }
    }

    let clauses = engine.convert_sentence("ぷぷぺぺぽぽ");
    assert_eq!(clauses.len(), 1);
    assert_eq!(clauses[0].yomi, "ぷぷぺぺぽぽ");
    for (i, cand) in clauses[0].candidates.iter().enumerate().take(10) {
        assert_eq!(
            cand.surface,
            format!("幹{i}中尾"),
            "wrong candidate surface at rank {i}"
        );
    }
}

#[test]
fn resize_clause_respects_right_context_and_propagates_effective_last_rid() {
    struct RightContextDict {
        entries: Vec<DictToken>,
    }
    impl KkcDictionary for RightContextDict {
        fn pos_count(&self) -> usize {
            10
        }
        fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
            self.entries
                .iter()
                .filter(|t| t.yomi == yomi)
                .take(max_results)
                .cloned()
                .collect()
        }
        fn lookup_common_prefixes(
            &self,
            text: &str,
            start_byte: usize,
            _max_chars: usize,
            _per_reading_limit: usize,
        ) -> Vec<DictToken> {
            let tail = &text[start_byte..];
            self.entries
                .iter()
                .filter(|t| tail.starts_with(&t.yomi))
                .cloned()
                .collect()
        }
        fn transition_cost(&self, prev_rid: usize, next_lid: usize) -> i32 {
            match (prev_rid, next_lid) {
                (3, 0) => 0,    // A preferred at EOS
                (4, 0) => 500,  // B penalized at EOS
                (3, 5) => 1000, // A penalized before いい (lid=5)
                (4, 5) => 0,    // B preferred before いい (lid=5)
                _ => 100,
            }
        }
        fn pos_role(&self, _lid: usize) -> PosRole {
            PosRole::Content
        }
    }

    let dict = RightContextDict {
        entries: vec![
            DictToken {
                yomi: "ああ".into(),
                surface: "Ａ".into(),
                lid: 1,
                rid: 3,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "ああ".into(),
                surface: "Ｂ".into(),
                lid: 1,
                rid: 4,
                cost: 1200,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "いい".into(),
                surface: "Ｃ".into(),
                lid: 5,
                rid: 5,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "ああいい".into(),
                surface: "全".into(),
                lid: 1,
                rid: 1,
                cost: 500,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };
    let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    let initial = engine.convert_sentence("ああいい");
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].current_surface(), "全");

    let resized = engine.resize_clause(&initial, 0, -2);
    assert_eq!(resized.len(), 2);
    assert_eq!(resized[0].current_surface(), "Ｂ");
    assert_eq!(resized[0].effective_last_rid(), 4);
    assert_eq!(resized[1].prev_rid, 4);
}

#[test]
fn kata_oov_six_state_dp_preserves_optimal_substructure() {
    // With MockDict transition_cost=100:
    //   "亜"(1100) + PlainLen1("い")(+7500) = 8600, exits at +4000 penalty (12700 EOS / 13300 before "宇").
    //   PlainLen1("あ")(7500) + PlainLen2Plus("い")(+2200) = 9700, exits free (9800 EOS / 10400 before "宇").
    //   "亜"(1100) + unknown("い")(+9600) = 10700 (10800 EOS / 11400 before "宇").
    // The old 2-state DP collapsed PlainLen1 & PlainLen2Plus into one node, kept 8600 (len=1),
    // paid the 4000 penalty on exit, and wrongly fell back to "亜い" / "亜い宇".
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "あ".into(),
                surface: "亜".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "う".into(),
                surface: "宇".into(),
                lid: 1,
                rid: 1,
                cost: 500,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };
    let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());

    let ai = engine.convert_sentence("あい");
    let ai_surface: String = ai.iter().map(|c| c.current_surface()).collect();
    assert_eq!(ai_surface, "アイ", "expected アイ, got {ai_surface}");

    let aiu = engine.convert_sentence("あいう");
    let aiu_surface: String = aiu.iter().map(|c| c.current_surface()).collect();
    assert_eq!(aiu_surface, "アイ宇", "expected アイ宇, got {aiu_surface}");
}
