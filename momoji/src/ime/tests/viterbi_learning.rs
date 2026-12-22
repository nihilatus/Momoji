use super::*;

#[test]
fn two_stage_viterbi_conversion_and_learning() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "きょう".into(),
                surface: "今日".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "きょう".into(),
                surface: "京".into(),
                lid: 1,
                rid: 1,
                cost: 2000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "は".into(),
                surface: "は".into(),
                lid: 2,
                rid: 2,
                cost: 500,
                role: PosRole::Functional,
                comment: None,
            },
        ],
    };
    let mut user_store = UserDictionaryStore::in_memory();
    user_store.import_user_tsv("あおい\t葵\t人名\t主人公・姉\n", true);
    assert_eq!(user_store.user_word_count(), 1);

    let engine = ViterbiKkcEngine::new(Box::new(dict), user_store);
    let mut ime = JapaneseImeController::new(engine);
    let mut prefs = ImePrefs::default();

    for key in [
        KeyCode::K,
        KeyCode::Y,
        KeyCode::O,
        KeyCode::U,
        KeyCode::H,
        KeyCode::A,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::VerticalRl,
            "",
            None,
        );
    }
    assert_eq!(ime.phase(), ImePhase::PreEdit);
    assert_eq!(ime.render_state().inline_text, "きょうは");

    // First Space -> inline convert (candidate bar still hidden)
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    let st1 = ime.render_state();
    assert_eq!(st1.phase, ImePhase::InlineConvert);
    assert_eq!(st1.inline_text, "今日は");
    assert!(!st1.show_candidate_bar());

    // Second Space -> candidate bar opens and steps to candidate #2
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    let st2 = ime.render_state();
    assert_eq!(st2.phase, ImePhase::CandidateBar);
    assert!(st2.show_candidate_bar());

    // Enter commits and learns
    let out = ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    assert!(matches!(out, ImeKeyOutcome::Consumed { commit_text, .. } if !commit_text.is_empty()));
    assert_eq!(ime.phase(), ImePhase::Idle);
}

#[test]
fn stem_learning_transfers_across_particles_and_learned_kana_floats_first() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "あおい".into(),
                surface: "青い".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "あおい".into(),
                surface: "葵".into(),
                lid: 1,
                rid: 1,
                cost: 2200,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "が".into(),
                surface: "が".into(),
                lid: 2,
                rid: 2,
                cost: 300,
                role: PosRole::Functional,
                comment: None,
            },
            DictToken {
                yomi: "を".into(),
                surface: "を".into(),
                lid: 2,
                rid: 2,
                cost: 300,
                role: PosRole::Functional,
                comment: None,
            },
        ],
    };
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(dict),
        UserDictionaryStore::in_memory(),
    ));
    let mut prefs = ImePrefs::default();

    // Type あおいが and select 葵が, then commit with Enter.
    for key in [KeyCode::A, KeyCode::O, KeyCode::I, KeyCode::G, KeyCode::A] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    let aoi_ga_idx = ime
        .render_state()
        .active_candidates
        .iter()
        .position(|c| c.surface == "葵が")
        .expect("葵が must be in candidates");
    ime.focus_candidate_by_index(aoi_ga_idx);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(ime.kkc_engine.user_store.is_learned("あおい", "葵"));

    // Next time with a DIFFERENT particle あおいを, 葵を must win at index 0.
    for key in [KeyCode::A, KeyCode::O, KeyCode::I, KeyCode::W, KeyCode::O] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "葵を");
    assert_eq!(
        ime.render_state().active_candidates[0].surface,
        "葵を",
        "stem learning must boost 葵 under を"
    );
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Escape),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );

    // Learned katakana override floats to rank #1 rather than staying stuck at the tail.
    ime.kkc_engine
        .user_store
        .record_selection("あおい", "アオイ");
    let clauses = ime.kkc_engine.convert_sentence("あおい");
    assert_eq!(clauses[0].candidates[0].surface, "アオイ");
    assert!(clauses[0].candidates[0].is_learned);
}

#[test]
fn context_bigram_disambiguates_same_reading_by_previous_clause() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "おんがく".into(),
                surface: "音楽".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "はなし".into(),
                surface: "話".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "を".into(),
                surface: "を".into(),
                lid: 2,
                rid: 2,
                cost: 200,
                role: PosRole::Functional,
                comment: None,
            },
            DictToken {
                yomi: "きく".into(),
                surface: "聞く".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "きく".into(),
                surface: "聴く".into(),
                lid: 1,
                rid: 1,
                cost: 1800,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };
    let mut engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    engine
        .user_store
        .record_bigram_selection("音楽を", "きく", "聴く");
    engine
        .user_store
        .record_bigram_selection("話を", "きく", "聞く");

    let music = engine.convert_sentence("おんがくをきく");
    assert_eq!(music.len(), 2);
    assert_eq!(music[0].current_surface(), "音楽を");
    assert_eq!(music[1].current_surface(), "聴く");

    let talk = engine.convert_sentence("はなしをきく");
    assert_eq!(talk.len(), 2);
    assert_eq!(talk[0].current_surface(), "話を");
    assert_eq!(talk[1].current_surface(), "聞く");
}

#[test]
fn multi_morpheme_learning_and_bigram_boosts_are_not_counted_twice() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "まえ".into(),
                surface: "前".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "あを".into(),
                surface: "八回".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "あ".into(),
                surface: "語".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "を".into(),
                surface: "を".into(),
                lid: 2,
                rid: 2,
                cost: 100,
                role: PosRole::Functional,
                comment: None,
            },
        ],
    };
    let mut engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    for _ in 0..8 {
        engine.user_store.record_selection("あを", "八回");
        engine
            .user_store
            .record_bigram_selection("前", "あを", "八回");
    }
    // Committing the two-morpheme candidate records both its whole clause and stem.
    // That single selection must not overpower the eight-hit one-morpheme candidate.
    engine.user_store.record_selection("あを", "語を");
    engine.user_store.record_selection("あ", "語");
    engine
        .user_store
        .record_bigram_selection("前", "あを", "語を");
    engine.user_store.record_bigram_selection("前", "あ", "語");

    let clauses = engine.convert_sentence("まえあを");
    assert_eq!(clauses.len(), 2);
    let candidates = &clauses[1].candidates;
    assert_eq!(
        candidates[0].surface,
        "八回",
        "one two-morpheme selection must not beat eight one-morpheme selections: {:?}",
        candidates.iter().map(|c| &c.surface).collect::<Vec<_>>()
    );
    let multi_index = candidates
        .iter()
        .position(|c| c.surface == "語を")
        .expect("two-morpheme candidate");
    let multi_meta = &clauses[1].candidate_meta[multi_index];
    assert_eq!(multi_meta.morphemes.len(), 2);
    assert_eq!(multi_meta.last_rid, Some(2));
    assert_eq!(clauses[1].candidate_meta[0].last_rid, Some(1));
}

#[test]
fn commit_learning_does_not_link_bigram_across_punctuation() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "あ".into(),
                surface: "甲".into(),
                lid: 1,
                rid: 1,
                cost: 100,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "。".into(),
                surface: "。".into(),
                lid: 2,
                rid: 2,
                cost: 100,
                role: PosRole::Functional,
                comment: None,
            },
            DictToken {
                yomi: "い".into(),
                surface: "乙".into(),
                lid: 1,
                rid: 1,
                cost: 100,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(dict),
        UserDictionaryStore::in_memory(),
    ));
    let mut prefs = ImePrefs::default();
    for key in [KeyCode::A, KeyCode::Period, KeyCode::I] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(!ime
        .kkc_engine
        .user_store
        .is_bigram_learned("甲。", "い", "乙"));
}

#[test]
fn user_dict_minus_1200_beats_cheaper_system_word_without_learning() {
    let dict = MockDict {
        entries: vec![DictToken {
            yomi: "あおい".into(),
            surface: "青い".into(),
            lid: 1,
            rid: 1,
            cost: 2000,
            role: PosRole::Content,
            comment: None,
        }],
    };
    let mut user_store = UserDictionaryStore::in_memory();
    user_store.import_user_tsv("あおい\t葵\t人名\t主人公\n", true);
    let engine = ViterbiKkcEngine::new(Box::new(dict), user_store);

    let clauses = engine.convert_sentence("あおい");
    assert_eq!(clauses.len(), 1);
    assert_eq!(clauses[0].candidates[0].surface, "葵");
    assert!(!clauses[0].candidates[0].is_learned);
}

#[test]
fn learned_functional_particles_do_not_split_single_morpheme_words() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "みた".into(),
                surface: "見た".into(),
                lid: 1,
                rid: 1,
                cost: 2000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "み".into(),
                surface: "見".into(),
                lid: 1,
                rid: 1,
                cost: 1800,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "た".into(),
                surface: "た".into(),
                lid: 2,
                rid: 2,
                cost: 500,
                role: PosRole::Functional,
                comment: None,
            },
            DictToken {
                yomi: "または".into(),
                surface: "または".into(),
                lid: 1,
                rid: 1,
                cost: 2000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "また".into(),
                surface: "また".into(),
                lid: 1,
                rid: 1,
                cost: 1800,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "は".into(),
                surface: "は".into(),
                lid: 2,
                rid: 2,
                cost: 500,
                role: PosRole::Functional,
                comment: None,
            },
        ],
    };
    let mut engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    for _ in 0..8 {
        engine.user_store.record_selection("は", "は");
        engine.user_store.record_selection("た", "た");
    }

    let mita = engine.convert_sentence("みた");
    assert_eq!(mita.len(), 1);
    assert_eq!(mita[0].current_surface(), "見た");
    assert_eq!(mita[0].current_meta().expect("meta").morphemes.len(), 1);

    let mataha = engine.convert_sentence("または");
    assert_eq!(mataha.len(), 1);
    assert_eq!(mataha[0].current_surface(), "または");
    assert_eq!(mataha[0].current_meta().expect("meta").morphemes.len(), 1);

    if let Some(mut real_engine) = real_mozc_engine_or_skip() {
        let base_mita = real_engine.convert_sentence("みた");
        let base_mita_surf = base_mita[0].current_surface().to_string();
        let base_mita_len = base_mita[0].current_meta().expect("meta").morphemes.len();
        let base_mataha = real_engine.convert_sentence("または");
        let base_mataha_surf = base_mataha[0].current_surface().to_string();
        let base_mataha_len = base_mataha[0].current_meta().expect("meta").morphemes.len();

        for _ in 0..8 {
            real_engine.user_store.record_selection("は", "は");
            real_engine.user_store.record_selection("た", "た");
        }
        let real_mita = real_engine.convert_sentence("みた");
        assert_eq!(real_mita[0].current_surface(), base_mita_surf);
        assert_eq!(
            real_mita[0].current_meta().expect("meta").morphemes.len(),
            base_mita_len
        );
        let real_mataha = real_engine.convert_sentence("または");
        assert_eq!(real_mataha[0].current_surface(), base_mataha_surf);
        assert_eq!(
            real_mataha[0].current_meta().expect("meta").morphemes.len(),
            base_mataha_len
        );
    }
}

#[test]
fn stale_one_hit_oov_does_not_beat_eight_hit_formal_word_under_negative_conn() {
    struct NegConnDict {
        entries: Vec<DictToken>,
    }
    impl KkcDictionary for NegConnDict {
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
        fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
            -1000
        }
        fn pos_role(&self, _lid: usize) -> PosRole {
            PosRole::Content
        }
    }

    let dict_entries = vec![
        DictToken {
            yomi: "ひめごと".into(),
            surface: "安物".into(),
            lid: 1,
            rid: 1,
            cost: 1000, // Stage 2 score = -1000
            role: PosRole::Content,
            comment: None,
        },
        DictToken {
            yomi: "ひめごと".into(),
            surface: "秘事".into(),
            lid: 1,
            rid: 1,
            cost: 5500, // Stage 2 score = 3500
            role: PosRole::Content,
            comment: None,
        },
    ];

    let mut engine = ViterbiKkcEngine::new(
        Box::new(NegConnDict {
            entries: dict_entries,
        }),
        UserDictionaryStore::in_memory(),
    );
    // 1-hit learned OOV while formal word is unlearned must still rank #1.
    engine.user_store.record_selection("ひめごと", "秘めごと");
    let unlearned_formal = engine.convert_sentence("ひめごと");
    assert_eq!(unlearned_formal[0].candidates[0].surface, "秘めごと");

    // Advance sequence counter past the recency window (20) so the 1-hit OOV is stale.
    for i in 0..25 {
        engine
            .user_store
            .record_selection(&format!("だみー{i}"), "仮");
    }
    // Learn the formal dictionary word 8 times.
    for _ in 0..8 {
        engine.user_store.record_selection("ひめごと", "秘事");
    }
    let warm_formal = engine.convert_sentence("ひめごと");
    assert_eq!(warm_formal[0].candidates[0].surface, "秘事");
}
