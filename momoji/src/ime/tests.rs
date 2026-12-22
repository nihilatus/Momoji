use super::*;
use crate::ime::mozc_dict::{DictToken, PosRole};

struct MockDict {
    entries: Vec<DictToken>,
}

fn real_mozc_engine_or_skip() -> Option<ViterbiKkcEngine> {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return None;
    }
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    Some(ViterbiKkcEngine::new(
        Box::new(dict),
        UserDictionaryStore::in_memory(),
    ))
}

impl KkcDictionary for MockDict {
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
        100
    }
    fn pos_role(&self, lid: usize) -> PosRole {
        if lid == 2 {
            PosRole::Functional
        } else {
            PosRole::Content
        }
    }
}

#[test]
fn preedit_backspace_keeps_romaji_aligned_for_latin_cycle() {
    let cases = [
        (
            vec![KeyCode::K, KeyCode::A, KeyCode::K, KeyCode::A],
            HardwareKeyStroke::simple(KeyCode::F9),
        ),
        (
            vec![KeyCode::K, KeyCode::A, KeyCode::K, KeyCode::A],
            HardwareKeyStroke::with_mods(KeyCode::P, false, true, false),
        ),
        (
            vec![KeyCode::K, KeyCode::A, KeyCode::K, KeyCode::Y, KeyCode::A],
            HardwareKeyStroke::simple(KeyCode::F9),
        ),
        (
            vec![KeyCode::K, KeyCode::A, KeyCode::K],
            HardwareKeyStroke::simple(KeyCode::F9),
        ),
    ];

    for (keys, transliteration_key) in cases {
        let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
        let mut prefs = ImePrefs::default();
        for key in keys {
            ime.handle_key(
                HardwareKeyStroke::simple(key),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
        }
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Backspace),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert_eq!(ime.render_state().inline_text, "か");

        ime.handle_key(
            transliteration_key,
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert_eq!(ime.render_state().inline_text, "ka");
    }
}

#[test]
fn preedit_backspace_preserves_sokuon_before_the_last_syllable() {
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs::default();
    for key in [KeyCode::K, KeyCode::K, KeyCode::A] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Backspace),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );

    assert_eq!(ime.render_state().inline_text, "っ");
}

#[test]
fn preedit_backspace_replays_sokuon_and_n_without_detaching_raw_romaji() {
    for keys in [
        vec![KeyCode::A, KeyCode::K, KeyCode::K, KeyCode::A],
        vec![KeyCode::A, KeyCode::N, KeyCode::K, KeyCode::A],
    ] {
        let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
        let mut prefs = ImePrefs::default();
        for key in keys {
            ime.handle_key(
                HardwareKeyStroke::simple(key),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
        }
        for _ in 0..2 {
            ime.handle_key(
                HardwareKeyStroke::simple(KeyCode::Backspace),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
        }
        assert_eq!(ime.render_state().inline_text, "あ");
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F9),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert_eq!(ime.render_state().inline_text, "a");
    }
}

#[test]
fn romaji_and_novel_shortcuts_work() {
    let mut out = String::new();
    let mut pending = String::new();
    for ch in "matcha".chars() {
        let r = romaji::feed(&pending, ch, &out);
        out.push_str(&r.committed_kana);
        pending = r.new_pending;
    }
    assert_eq!(out, "まっちゃ");
    assert!(pending.is_empty());

    // -- -> ――
    let r1 = romaji::feed("", '-', "");
    assert_eq!(r1.committed_kana, "ー");
    let r2 = romaji::feed("", '-', "ー");
    assert_eq!(r2.replace_prev_chars, 1);
    assert_eq!(r2.committed_kana, "――");

    // ... -> ……
    let r3 = romaji::feed("", '.', "。。");
    assert_eq!(r3.replace_prev_chars, 2);
    assert_eq!(r3.committed_kana, "……");

    // << >> -> 《》
    let r4 = romaji::feed("", '<', "＜");
    assert_eq!(r4.replace_prev_chars, 1);
    assert_eq!(r4.committed_kana, "《");
}

#[test]
fn homophone_notes_match_exact_and_conjugated_stems() {
    assert_eq!(
        homophone_notes::lookup("ほしょう", "保障", None).as_deref(),
        Some("権利・生活・安全を守る")
    );
    assert_eq!(
        homophone_notes::lookup("はかった", "測った", None).as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    assert_eq!(
        homophone_notes::lookup("あおい", "葵", Some("主人公・姉")).as_deref(),
        Some("主人公・姉")
    );
}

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
fn next_character_autocommit_replaces_converted_suffix() {
    let cases = [
        (
            "コーヒー",
            HardwareKeyStroke::simple(KeyCode::Minus),
            "私は",
            "コーヒーー",
            0,
        ),
        (
            "。。",
            HardwareKeyStroke::simple(KeyCode::Period),
            "私は",
            "……",
            0,
        ),
        (
            "…",
            HardwareKeyStroke::simple(KeyCode::Period),
            "私は",
            "……",
            0,
        ),
        (
            "＜",
            HardwareKeyStroke::with_mods(KeyCode::Comma, true, false, false),
            "私は",
            "《",
            0,
        ),
        (
            "＞",
            HardwareKeyStroke::with_mods(KeyCode::Period, true, false, false),
            "私は",
            "》",
            0,
        ),
        (
            "。",
            HardwareKeyStroke::simple(KeyCode::Period),
            "私は。",
            "……",
            1,
        ),
    ];

    for (surface, trigger, preceding_text, expected_commit, expected_delete) in cases {
        let dict = MockDict {
            entries: vec![DictToken {
                yomi: "こおひい".into(),
                surface: surface.into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            }],
        };
        let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
        let mut ime = JapaneseImeController::new(engine);
        let mut prefs = ImePrefs::default();

        for key in [
            KeyCode::K,
            KeyCode::O,
            KeyCode::O,
            KeyCode::H,
            KeyCode::I,
            KeyCode::I,
        ] {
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

        let outcome = ime.handle_key(
            trigger,
            &mut prefs,
            WritingDirection::Horizontal,
            preceding_text,
            None,
        );
        assert_eq!(
            outcome,
            ImeKeyOutcome::Consumed {
                commit_text: expected_commit.into(),
                delete_before_chars: expected_delete,
            },
            "converted suffix should be replaced inside the auto-committed text: {surface}"
        );
        if surface == "コーヒー" {
            let second_dash = ime.handle_key(
                trigger,
                &mut prefs,
                WritingDirection::Horizontal,
                expected_commit,
                None,
            );
            assert_eq!(
                second_dash,
                ImeKeyOutcome::Consumed {
                    commit_text: "――".into(),
                    delete_before_chars: 1,
                }
            );
        }
    }
}

#[test]
fn ime_prefs_defaults_and_mode_badge() {
    let mut prefs = ImePrefs::default();
    assert!(prefs.japanese_mode);
    assert_eq!(prefs.keyboard_layout, PhysicalKeyboardLayout::Us);
    assert_eq!(prefs.space_width_mode, SpaceWidthMode::GenkoFullWidth);
    assert_eq!(prefs.vertical_arrow_mode, VerticalImeArrowMode::StandardIme);
    assert_eq!(prefs.mode_badge(), "あ");

    prefs.japanese_mode = false;
    assert_eq!(prefs.mode_badge(), "A");
}

#[test]
fn handle_key_mutates_prefs_and_applies_external_pref_changes() {
    let make_dict = || MockDict {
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
                yomi: "てんき".into(),
                surface: "天気".into(),
                lid: 1,
                rid: 1,
                cost: 500,
                role: PosRole::Content,
                comment: None,
            },
        ],
    };

    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(make_dict()),
        UserDictionaryStore::in_memory(),
    ));
    let mut prefs = ImePrefs::default();

    // Pre-edit "か", then Ctrl+Space switches to English and flushes pre-edit
    for key in [KeyCode::K, KeyCode::A] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert_eq!(ime.phase(), ImePhase::PreEdit);
    let toggled_off = ime.handle_key(
        HardwareKeyStroke::with_mods(KeyCode::Space, false, true, false),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(
        toggled_off,
        ImeKeyOutcome::Consumed {
            commit_text: "か".into(),
            delete_before_chars: 0,
        }
    );
    assert!(!prefs.japanese_mode);
    assert_eq!(ime.phase(), ImePhase::Idle);

    // Keyboard layout changes take effect immediately without syncing to controller
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::LeftBracket),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed {
            commit_text: "[".into(),
            delete_before_chars: 0,
        }
    );
    prefs.keyboard_layout = PhysicalKeyboardLayout::Jis;
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::LeftBracket),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed {
            commit_text: "@".into(),
            delete_before_chars: 0,
        }
    );

    // Kana key restores Japanese mode, Eisu sets English mode, ZenkakuHankaku toggles
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Kana),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.japanese_mode);

    // Space width preference takes effect immediately
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Space),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed {
            commit_text: "\u{3000}".into(),
            delete_before_chars: 0,
        }
    );
    prefs.space_width_mode = SpaceWidthMode::MarkdownHalfWidth;
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Space),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed {
            commit_text: " ".into(),
            delete_before_chars: 0,
        }
    );

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Eisu),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(!prefs.japanese_mode);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::ZenkakuHankaku),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.japanese_mode);

    // Vertical arrow mode takes effect immediately during VerticalRl conversion
    for key in [
        KeyCode::K,
        KeyCode::Y,
        KeyCode::O,
        KeyCode::U,
        KeyCode::T,
        KeyCode::E,
        KeyCode::N,
        KeyCode::K,
        KeyCode::I,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::VerticalRl,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    assert_eq!(ime.phase(), ImePhase::InlineConvert);
    assert_eq!(ime.render_state().clause_spans.len(), 2);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Down),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    let st_std = ime.render_state();
    assert_eq!(st_std.phase, ImePhase::CandidateBar);
    assert!(st_std.clause_spans[0].is_focused);

    // Commit and test VisualDirection on a fresh 2-clause conversion
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    prefs.vertical_arrow_mode = VerticalImeArrowMode::VisualDirection;
    for key in [
        KeyCode::K,
        KeyCode::Y,
        KeyCode::O,
        KeyCode::U,
        KeyCode::T,
        KeyCode::E,
        KeyCode::N,
        KeyCode::K,
        KeyCode::I,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::VerticalRl,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Space),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    assert_eq!(ime.render_state().clause_spans.len(), 2);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Down),
        &mut prefs,
        WritingDirection::VerticalRl,
        "",
        None,
    );
    let st_vis = ime.render_state();
    assert_eq!(st_vis.phase, ImePhase::InlineConvert);
    assert!(!st_vis.clause_spans[0].is_focused);
    assert!(st_vis.clause_spans[1].is_focused);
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
fn conversion_f7_preserves_trailing_particle_then_converts_full_clause() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "めぎど".into(),
                surface: "目義度".into(),
                lid: 1,
                rid: 1,
                cost: 1500,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "ふれあ".into(),
                surface: "触れあ".into(),
                lid: 1,
                rid: 1,
                cost: 1500,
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
                yomi: "の".into(),
                surface: "の".into(),
                lid: 2,
                rid: 2,
                cost: 200,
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

    for key in [
        KeyCode::M,
        KeyCode::E,
        KeyCode::G,
        KeyCode::I,
        KeyCode::D,
        KeyCode::O,
        KeyCode::F,
        KeyCode::U,
        KeyCode::R,
        KeyCode::E,
        KeyCode::A,
        KeyCode::W,
        KeyCode::O,
    ] {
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
    // Extend clause 0 until it covers めぎどふれあを
    while ime.render_state().clause_spans.len() > 1 {
        ime.handle_key(
            HardwareKeyStroke::with_mods(KeyCode::Right, true, false, false),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    // 1st F7 -> stem only katakana, preserving trailing を
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F7),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "メギドフレアを");

    // 2nd F7 -> full clause katakana including ヲ
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F7),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "メギドフレアヲ");

    // 3rd F7 -> cycles back to stem-only katakana, commit and verify stem is learned!
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F7),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "メギドフレアを");
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(ime
        .kkc_engine
        .user_store
        .is_learned("めぎどふれあ", "メギドフレア"));

    let next_clauses = ime.kkc_engine.convert_sentence("めぎどふれあの");
    assert_eq!(next_clauses.len(), 1);
    assert_eq!(next_clauses[0].current_surface(), "メギドフレアの");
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
fn real_mozc_mmap_integration() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if dict_path.is_file() && conn_path.is_file() {
        let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
        let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
        let clauses = engine.convert_sentence("きょうはいいてんきですね");
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert!(
            converted.contains("今日") && converted.contains("天気"),
            "unexpected Mozc conversion: {}",
            converted
        );
    } else if require_real_assets {
        panic!(
                "required real assets are missing: {} and/or {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                dict_path.display(),
                conn_path.display()
            );
    }
}

#[test]
fn real_mozc_checkpoint_a_learning_transfer_and_long_conjugation() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return;
    }

    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());

    // Simulate committing あおいが as 葵が (whole clause + stem learning).
    let init = engine.convert_sentence("あおいが");
    let mut ime = JapaneseImeController::new(engine);
    let mut prefs = ImePrefs::default();
    assert!(!init.is_empty());
    ime.kkc_engine
        .user_store
        .record_selection("あおいが", "葵が");
    ime.kkc_engine.user_store.record_selection("あおい", "葵");

    // 1. あおいをはかられてしまった
    let clauses_a1 = ime
        .kkc_engine
        .convert_sentence("あおいをはかられてしまった");
    assert_eq!(
        clauses_a1[0].current_surface(),
        "葵を",
        "expected learned 葵 to transfer to particle を, got {:?}",
        clauses_a1
            .iter()
            .map(|c| c.current_surface())
            .collect::<Vec<_>>()
    );
    let verb_clause = clauses_a1
        .iter()
        .find(|c| c.yomi.starts_with("はから"))
        .expect("verb clause starting with はから");
    let verb_surfaces: Vec<&str> = verb_clause
        .candidates
        .iter()
        .map(|c| c.surface.as_str())
        .collect();
    let stem_hits = ["測ら", "量ら", "計ら", "図ら"]
        .iter()
        .filter(|stem| verb_surfaces.iter().any(|s| s.starts_with(**stem)))
        .count();
    assert!(
        stem_hits >= 2,
        "expected >=2 homophone stems for {}, got {:?}",
        verb_clause.yomi,
        verb_surfaces
    );

    // 2. Long tail > 6 chars: はからせられてしまった
    let clauses_a2 = ime.kkc_engine.convert_sentence("はからせられてしまった");
    let a2_surfaces: Vec<&str> = clauses_a2
        .iter()
        .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
        .collect();
    let a2_hits = ["測ら", "量ら", "計ら", "図ら"]
        .iter()
        .filter(|stem| a2_surfaces.iter().any(|s| s.starts_with(**stem)))
        .count();
    assert!(
        a2_hits >= 2,
        "expected >=2 homophone stems for はからせられてしまった, got {:?}",
        a2_surfaces
    );

    // 3. あおいがささやいていたのではないか (tail 9 chars)
    let clauses_a3 = ime
        .kkc_engine
        .convert_sentence("あおいがささやいていたのではないか");
    assert_eq!(clauses_a3[0].current_surface(), "葵が");
    let a3_merged: String = clauses_a3.iter().map(|c| c.current_surface()).collect();
    let a3_has_sasayaki = a3_merged.contains("囁いていた")
        || clauses_a3
            .iter()
            .any(|c| c.candidates.iter().any(|k| k.surface.contains("囁い")));
    assert!(
        a3_has_sasayaki,
        "expected 囁い in あおいがささやいていたのではないか, got {:?}",
        clauses_a3
            .iter()
            .map(|c| (
                c.yomi.as_str(),
                c.candidates
                    .iter()
                    .take(5)
                    .map(|k| k.surface.as_str())
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>()
    );

    // 4. Compound verb: かれはききなおした
    let clauses_a4 = ime.kkc_engine.convert_sentence("かれはききなおした");
    let kiki_clause = clauses_a4
        .iter()
        .find(|c| c.yomi.starts_with("きき"))
        .expect("kiki clause");
    let kiki_surfaces: Vec<&str> = kiki_clause
        .candidates
        .iter()
        .map(|c| c.surface.as_str())
        .collect();
    assert!(
        kiki_surfaces.iter().any(|s| s.contains("聞き直")),
        "expected 聞き直 in {:?}",
        kiki_surfaces
    );
    assert!(
        kiki_surfaces
            .iter()
            .any(|s| s.contains("聴き直") || s.contains("訊き直")),
        "expected 聴き直 or 訊き直 in {:?}",
        kiki_surfaces
    );
    let _ = &mut prefs;
}

#[test]
fn real_mozc_checkpoint_b_katakana_oov_and_secondary_learning() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return;
    }

    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    let engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    let mut ime = JapaneseImeController::new(engine);
    let mut prefs = ImePrefs::default();

    // 1. Strong foreign cue OOV: かれはえーてるゔぁーすとをとなえた
    let strong_clauses = ime
        .kkc_engine
        .convert_sentence("かれはえーてるゔぁーすとをとなえた");
    assert!(
        strong_clauses
            .iter()
            .any(|c| c.current_surface() == "エーテルヴァーストを"),
        "expected single clause エーテルヴァーストを, got {:?}",
        strong_clauses
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );

    // 2. Plain OOV (no strong cues): かれはぞるばどすをとなえた
    let plain_clauses = ime
        .kkc_engine
        .convert_sentence("かれはぞるばどすをとなえた");
    assert!(
        plain_clauses.len() <= 4,
        "ぞるばどす should not shatter into many fragments, got {:?}",
        plain_clauses
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );
    ime.kkc_engine
        .user_store
        .record_selection("ぞるばどす", "ゾルバドス");
    let plain_second = ime.kkc_engine.convert_sentence("ぞるばどすのはつどう");
    assert_eq!(
        plain_second[0].current_surface(),
        "ゾルバドスの",
        "learned ゾルバドス should match in a single clause, got {:?}",
        plain_second
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );

    // 3. Compound/split spell: めぎどふれあを -> F7 preserves を -> commit learns stem
    for ch in "megidofureawotonaeta".chars() {
        let code = match ch {
            'a' => KeyCode::A,
            'd' => KeyCode::D,
            'e' => KeyCode::E,
            'f' => KeyCode::F,
            'g' => KeyCode::G,
            'i' => KeyCode::I,
            'm' => KeyCode::M,
            'n' => KeyCode::N,
            'o' => KeyCode::O,
            'r' => KeyCode::R,
            't' => KeyCode::T,
            'u' => KeyCode::U,
            'w' => KeyCode::W,
            _ => unreachable!(),
        };
        ime.handle_key(
            HardwareKeyStroke::simple(code),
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
    while ime.render_state().clause_spans.len() > 2 {
        ime.handle_key(
            HardwareKeyStroke::with_mods(KeyCode::Right, true, false, false),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    let before_f7 = ime.render_state().inline_text;
    if before_f7.starts_with("メギドフレアを") {
        // Stem is already Katakana: 1st F7 toggles to full clause (including ヲ), 2nd F7 back to stem+を.
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F7),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert!(
            ime.render_state().inline_text.starts_with("メギドフレアヲ"),
            "expected F7 toggle to full clause from {before_f7}, got {}",
            ime.render_state().inline_text
        );
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F7),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert!(
            ime.render_state().inline_text.starts_with("メギドフレアを"),
            "expected 2nd F7 to restore stem+を (before={before_f7}), got {} (spans={:?})",
            ime.render_state().inline_text,
            ime.render_state().clause_spans
        );
    } else {
        // 1st F7 -> メギドフレアを
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F7),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert!(
            ime.render_state().inline_text.starts_with("メギドフレアを"),
            "expected 1st F7 to keep を (before={before_f7}), got {}",
            ime.render_state().inline_text
        );
        // 2nd F7 -> メギドフレアヲ
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F7),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert!(
            ime.render_state().inline_text.starts_with("メギドフレアヲ"),
            "expected 2nd F7 to convert full clause, got {}",
            ime.render_state().inline_text
        );
        // 3rd F7 -> back to メギドフレアを
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F7),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Enter),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(ime
        .kkc_engine
        .user_store
        .is_learned("めぎどふれあ", "メギドフレア"));
    let second_spell = ime.kkc_engine.convert_sentence("めぎどふれあのはつどう");
    assert_eq!(
        second_spell[0].current_surface(),
        "メギドフレアの",
        "learned メギドフレア should convert directly, got {:?}",
        second_spell
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );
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
fn static_fiction_tables_single_kanji_and_homophones() {
    assert!(single_kanji::lookup("りん").contains(&"凜"));
    assert!(single_kanji::lookup("ほむら").contains(&"焔"));
    assert!(single_kanji::lookup("おぼろ").contains(&"朧"));
    assert!(single_kanji::lookup("みお").contains(&"澪"));
    assert!(single_kanji::lookup("からす").contains(&"鴉"));
    assert!(!single_kanji::lookup("すい").contains(&"凪"));
    assert!(!single_kanji::lookup("せき").contains(&"刹"));

    // Expanded literary homophones
    assert!(homophone_notes::lookup("おもう", "想う", None).is_some());
    assert!(homophone_notes::lookup("きる", "斬る", None).is_some());
    assert!(homophone_notes::lookup("そうぞう", "創造", None).is_some());
    assert!(homophone_notes::lookup("どうき", "動悸", None).is_some());
    // Existing はかる entry remains unchanged for golden replay stability
    assert_eq!(
        homophone_notes::lookup("はかる", "測る", None).as_deref(),
        Some("長さ・高さ・深さ・面積")
    );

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
fn idle_number_keys_keep_direct_ascii_commit_behavior() {
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs::default();
    for (key, digit) in [(KeyCode::Num2, "2"), (KeyCode::Num0, "0")] {
        let outcome = ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert_eq!(
            outcome,
            ImeKeyOutcome::Consumed {
                commit_text: digit.into(),
                delete_before_chars: 0,
            }
        );
        assert_eq!(ime.phase(), ImePhase::Idle);
    }
}

#[test]
fn real_mozc_phase2_bigram_suffix_and_numbers() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return;
    }

    // 1. Context bigram disambiguation with real Mozc
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    let mut engine = ViterbiKkcEngine::new(Box::new(dict), UserDictionaryStore::in_memory());
    engine
        .user_store
        .record_bigram_selection("音楽を", "きく", "聴く");
    let music = engine.convert_sentence("おんがくをきく");
    assert_eq!(
        music.last().map(|c| c.current_surface()),
        Some("聴く"),
        "expected bigram-boosted 聴く after 音楽を, got {:?}",
        music
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );
    let talk = engine.convert_sentence("はなしをきく");
    assert_eq!(
        talk.last().map(|c| c.current_surface()),
        Some("聞く"),
        "expected 聞く after 話を (no bigram boost), got {:?}",
        talk.iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );

    // 2. Literary honorific suffix supplement (あおいでんか -> 葵殿下 single bunsetsu)
    engine
        .user_store
        .import_user_tsv("あおい\t葵\t人名\t主人公\n", true);
    let honorific = engine.convert_sentence("あおいでんか");
    assert_eq!(
        honorific.len(),
        1,
        "expected 葵殿下 as a single bunsetsu, got {:?}",
        honorific
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>()
    );
    assert_eq!(honorific[0].current_surface(), "葵殿下");

    // 3. NumberRewriter (kana numeral + mixed digit/prefix/counter)
    let year_kana = engine.convert_sentence("にせんにじゅうろく");
    let year_surfaces: Vec<&str> = year_kana
        .iter()
        .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
        .collect();
    for expected in ["2026", "２０２６", "二〇二六", "二千二十六"] {
        assert!(
            year_surfaces.contains(&expected),
            "missing {expected} in {year_surfaces:?}"
        );
    }

    let ch_clauses = engine.convert_sentence("だい2しょう");
    let ch_surfaces: Vec<&str> = ch_clauses
        .iter()
        .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
        .collect();
    assert!(
        ch_clauses.len() == 1 && ch_surfaces.contains(&"第二章") && ch_surfaces.contains(&"第2章"),
        "expected single clause だい2しょう with 第二章 & 第2章, got clauses={:?} cands={:?}",
        ch_clauses
            .iter()
            .map(|c| (c.yomi.as_str(), c.current_surface()))
            .collect::<Vec<_>>(),
        ch_surfaces
    );

    let year_digits = engine.convert_sentence("2026ねん");
    let yd_surfaces: Vec<&str> = year_digits
        .iter()
        .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
        .collect();
    assert!(
        yd_surfaces.contains(&"2026年") && yd_surfaces.contains(&"二〇二六年"),
        "expected 2026年 & 二〇二六年 in {yd_surfaces:?}"
    );
}

#[test]
fn real_mozc_katakana_oov_stops_at_grammar_boundaries() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    let check = |yomi: &str, expected: &[&str], forbidden: &[&str]| {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        for needle in expected {
            assert!(
                converted.contains(needle),
                "{yomi}: missing {needle} in {converted}; clauses={:?}",
                clauses
                    .iter()
                    .map(|c| {
                        (
                            c.yomi.as_str(),
                            c.candidates
                                .iter()
                                .take(8)
                                .map(|k| k.surface.as_str())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>()
            );
        }
        for needle in forbidden {
            assert!(
                !converted.contains(needle),
                "{yomi}: forbidden {needle} in {converted}"
            );
        }
    };

    check(
        "えーときょうはいいてんきですね",
        &["今日", "天気"],
        &["キョウハ", "テンキ"],
    );
    check("こーひーがのみたい", &["コーヒー"], &["コーヒーガノミタイ"]);
    let coffee = engine.convert_sentence("こーひーがのみたい");
    let coffee_text: String = coffee.iter().map(|c| c.current_surface()).collect();
    assert!(
        coffee_text.contains("飲みたい") || coffee_text.contains("飲み"),
        "coffee sentence lost its verb: {coffee_text}"
    );
    check(
        "かれはえーてるゔぁーすとがすきだ",
        &["エーテルヴァーストが", "好き"],
        &["エーテルヴァーストガスキダ"],
    );
    check("つかれた", &["疲れ"], &["アーツカレタ"]);
    let ah_tired = engine.convert_sentence("あーつかれた");
    let ah_tired_text: String = ah_tired.iter().map(|c| c.current_surface()).collect();
    assert_eq!(ah_tired.len(), 2, "unexpected split: {ah_tired_text}");
    assert_eq!(ah_tired[0].current_surface(), "あー");
    assert!(!ah_tired_text.contains("アーツカレタ"));
    assert!(!ah_tired_text.contains("アー"));
    assert!(
        ah_tired[1].candidates.iter().any(|k| k.surface == "疲れた"),
        "expected 疲れた in candidates for second clause: {:?}",
        ah_tired[1]
            .candidates
            .iter()
            .take(8)
            .map(|k| &k.surface)
            .collect::<Vec<_>>()
    );
    check("てぃーがのみたい", &["ティー", "飲みたい"], &["ティーガノ"]);
    check("えーとそれからどうなったの", &["えーと"], &["エート"]);
    check("えーとね", &["えーと"], &["エートネ"]);
    check("ねーまって", &["ねー", "待って"], &["ネーマ"]);
    check("へーそうなんだ", &["へー"], &["ヘーソウ"]);
    check("わーすごい", &["わー", "すごい"], &["ワースゴイ"]);
    check(
        "かれはえーてるゔぁーすとをとなえた",
        &["エーテルヴァーストを"],
        &[],
    );
}

#[test]
fn real_mozc_number_rewriter_does_not_hijack_fiction_words() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    for (yomi, expected, forbidden) in [
        ("しせんをそらした", "視線", "四千"),
        ("くせんした", "苦戦", "九千"),
        ("せんしがたたかう", "戦士", "千四"),
        ("せんごのせかい", "戦後", "千五"),
        ("じゅうしする", "重視", "十四"),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert!(converted.contains(expected), "{yomi}: got {converted}");
        assert!(!converted.contains(forbidden), "{yomi}: got {converted}");
    }
    let clauses = engine.convert_sentence("しじゅうわらっていた");
    let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
    assert!(
        !converted.contains("四十"),
        "始終 was hijacked: {converted}"
    );
    for (yomi, expected) in [
        ("さんびゃくろくじゅうごにち", "三百六十五日"),
        ("にせんごひゃくえん", "二千五百円"),
        ("せんきゅうひゃくきゅうじゅうきゅうねん", "千九百九十九年"),
        ("いちおくえん", "一億円"),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert_eq!(
            clauses.len(),
            1,
            "{yomi} should remain a single clause, got {:?}",
            clauses
                .iter()
                .map(|c| (c.yomi.as_str(), c.current_surface()))
                .collect::<Vec<_>>()
        );
        assert_eq!(converted, expected, "unexpected numeral for {yomi}");
    }
}

#[test]
fn real_mozc_single_kanji_survives_candidate_truncation() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    for (yomi, expected) in [
        ("こう", &["煌", "琥"][..]),
        ("そう", &["蒼"][..]),
        ("し", &["屍"][..]),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let candidates: Vec<&str> = clauses
            .iter()
            .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
            .collect();
        for kanji in expected {
            assert!(
                candidates.contains(kanji),
                "{yomi}: missing {kanji} in {candidates:?}"
            );
        }
    }
}

#[test]
fn real_mozc_suffix_supplement_prefers_grammar_over_similar_nouns() {
    let Some(mut engine) = real_mozc_engine_or_skip() else {
        return;
    };
    for (yomi, expected) in [
        ("ちずじょうのてん", "地図上の点"),
        ("げんじつじょう", "現実上"),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert_eq!(
            converted, expected,
            "unexpected honorific-suffix conversion for {yomi}"
        );
    }
    engine
        .user_store
        .import_user_tsv("あおい\t葵\t人名\t主人公\n", true);
    let clauses = engine.convert_sentence("あおいでんか");
    let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
    assert_eq!(converted, "葵殿下");
}

#[test]
fn real_mozc_eval_corpus_golden_sentences() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    let corpus = momoji_test_support::fixture_text("ime/eval_corpus.tsv");
    let mut case_count = 0usize;
    let mut gate_total = 0usize;
    let mut gate_passed = 0usize;
    let mut accuracy_total = 0usize;
    let mut accuracy_passed = 0usize;
    let mut ids = std::collections::HashSet::new();
    let mut gate_failures = Vec::new();
    let mut accuracy_failures = Vec::new();
    for (line_index, line) in corpus.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            columns.len(),
            6,
            "eval_corpus.tsv:{} must have six TSV columns",
            line_index + 1
        );
        let id = columns[0];
        let yomi = columns[1];
        let tier = columns[4];
        assert!(
            !id.is_empty() && !yomi.is_empty(),
            "empty id/yomi at line {}",
            line_index + 1
        );
        assert!(ids.insert(id), "duplicate eval id: {id}");
        case_count += 1;

        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        let mut row_errors = Vec::new();
        for expected in columns[2].split('|').filter(|s| !s.is_empty()) {
            if !converted.contains(expected) {
                row_errors.push(format!("missing {expected}"));
            }
        }
        for forbidden in columns[3].split('|').filter(|s| !s.is_empty()) {
            if converted.contains(forbidden) {
                row_errors.push(format!("forbidden {forbidden}"));
            }
        }
        match tier {
            "gate" => {
                gate_total += 1;
                if row_errors.is_empty() {
                    gate_passed += 1;
                } else {
                    gate_failures.push(format!(
                        "{id} ({yomi}): {}; got {converted}",
                        row_errors.join(", ")
                    ));
                }
            }
            "accuracy" => {
                accuracy_total += 1;
                if row_errors.is_empty() {
                    accuracy_passed += 1;
                } else {
                    accuracy_failures.push(format!(
                        "{id} ({yomi}): {}; got {converted}",
                        row_errors.join(", ")
                    ));
                }
            }
            other => panic!("unexpected tier {other:?} at line {}", line_index + 1),
        }
    }
    assert!(
        (80..=120).contains(&case_count),
        "eval corpus size: {case_count}"
    );
    assert!(gate_total >= 80, "gate corpus too small: {gate_total}");
    assert!(
        accuracy_total >= 12,
        "accuracy corpus too small: {accuracy_total}"
    );
    eprintln!(
        "[ime-eval] gate={gate_passed}/{gate_total} accuracy={accuracy_passed}/{accuracy_total} total={}/{}",
        gate_passed + accuracy_passed,
        case_count
    );
    if !accuracy_failures.is_empty() {
        eprintln!(
            "[ime-eval] tracked cold-start accuracy misses ({}):\n{}",
            accuracy_failures.len(),
            accuracy_failures.join("\n")
        );
    }
    assert!(
        gate_failures.is_empty(),
        "{}/{} gate eval cases failed:\n{}",
        gate_failures.len(),
        gate_total,
        gate_failures.join("\n")
    );
}

#[test]
fn real_mozc_warm_learning_preserves_grammar_and_candidate_meta() {
    let Some(mut engine) = real_mozc_engine_or_skip() else {
        return;
    };
    // Record competing homophones once each with wrong competitors AFTER right ones,
    // so recency (`last_seq`) alone would pick the wrong word if scores were flattened.
    let competing_homophones = [
        ("きく", "聞く"),
        ("きく", "聴く"),
        ("きく", "菊"),
        ("はし", "橋"),
        ("はし", "箸"),
        ("はかる", "測る"),
        ("はかる", "計る"),
        ("はかる", "量る"),
        ("あつい", "熱い"),
        ("あつい", "暑い"),
        ("あつい", "厚い"),
        ("きかい", "機会"),
        ("きかい", "機械"),
        ("かみ", "紙"),
        ("かみ", "髪"),
        ("かみ", "神"),
        ("いし", "意思"),
        ("いし", "意志"),
        ("かえる", "帰る"),
        ("かえる", "変える"),
        ("はやい", "早い"),
        ("はやい", "速い"),
        ("あたたかい", "暖かい"),
        ("あたたかい", "温かい"),
        ("かたい", "固い"),
        ("かたい", "硬い"),
        ("やさしい", "優しい"),
        ("やさしい", "易しい"),
        ("とける", "解ける"),
        ("とける", "溶ける"),
        ("みる", "見る"),
        ("みる", "観る"),
        ("あう", "会う"),
        ("あう", "合う"),
        ("つくる", "作る"),
        ("つくる", "造る"),
        ("きる", "着る"),
        ("きる", "切る"),
        ("かく", "書く"),
        ("かく", "描く"),
    ];
    for &(yomi, surface) in &competing_homophones {
        engine.user_store.record_selection(yomi, surface);
    }
    assert_eq!(engine.user_store.learned_count(), 40);
    for &(context, yomi, surface) in &[
        ("話を", "きく", "聞く"),
        ("音楽を", "きく", "聴く"),
        ("深さを", "はかる", "測る"),
        ("時間を", "はかる", "計る"),
        ("ご飯を", "はし", "箸"),
    ] {
        engine
            .user_store
            .record_bigram_selection(context, yomi, surface);
    }

    for (yomi, expected) in [
        ("あついおちゃ", "熱いお茶"),
        ("あついひざし", "暑い日差し"),
        ("あたたかいひざし", "暖かい日差し"),
        ("あたたかいみそしる", "温かい味噌汁"),
        ("かみひこうきをとばした", "紙飛行機を飛ばした"),
        ("かみさまにいのる", "神様に祈る"),
        ("かたいけついをいだく", "固い決意を抱く"),
        ("はなしをきく", "話を聞く"),
        ("おんがくをきく", "音楽を聴く"),
        ("みずのふかさをはかる", "水の深さを測る"),
        ("じかんをはかる", "時間を計る"),
        ("ごはんをはしでたべる", "ご飯を箸で食べる"),
        ("きかいをまつ", "機会を待つ"),
        ("こわれたきかいをなおす", "壊れた機械を直す"),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert_eq!(
            converted, expected,
            "warm-learning conversion failed for {yomi}"
        );
        assert!(clauses.iter().all(|c| c.current_meta().is_some()));
    }

    let bridge = engine.convert_sentence("はしをわたる");
    assert_eq!(bridge[0].current_surface(), "橋を");

    let chopsticks = engine.convert_sentence("ごはんをはしでたべる");
    let hashi_clause = chopsticks
        .iter()
        .find(|c| c.current_surface() == "箸で")
        .expect("箸で clause");
    let hashi_meta = hashi_clause.current_meta().expect("chopstick clause meta");
    assert!(hashi_meta.morphemes.len() >= 2);
    assert_ne!(hashi_meta.last_rid, Some(1851));

    let listen = engine.convert_sentence("はなしをきく");
    let listen_meta = listen
        .last()
        .and_then(|c| c.current_meta())
        .expect("listen meta");
    assert_ne!(listen_meta.last_rid, Some(1851));
    assert!(listen_meta.morphemes.iter().any(|m| m.surface == "聞く"));
}

#[test]
fn real_mozc_learned_kana_and_oov_single_kanji_preserve_meta_and_rank() {
    let Some(mut engine) = real_mozc_engine_or_skip() else {
        return;
    };
    // 1. Only katakana アオイ learned: must float to #1 while keeping real Mozc meta.
    engine.user_store.record_selection("あおい", "アオイ");
    let only_kata = engine.convert_sentence("あおい");
    assert_eq!(only_kata[0].candidates[0].surface, "アオイ");
    assert!(only_kata[0].candidates[0].is_learned);
    assert!(only_kata[0].current_meta().is_some());

    // 2. Both hiragana あおい and kanji 青い learned: must not flatten scores or
    // overwrite adjective CandidateMeta (`last_rid != 1851`).
    let Some(mut engine2) = real_mozc_engine_or_skip() else {
        return;
    };
    engine2.user_store.record_selection("あおい", "青い");
    engine2.user_store.record_selection("あおい", "あおい");
    let both = engine2.convert_sentence("あおい");
    let hira_idx = both[0]
        .candidates
        .iter()
        .position(|c| c.surface == "あおい")
        .expect("あおい candidate");
    let kanji_idx = both[0]
        .candidates
        .iter()
        .position(|c| c.surface == "青い")
        .expect("青い candidate");
    assert!(
        kanji_idx < hira_idx,
        "competing learned 青い (lower Mozc cost) must beat あおい despite older last_seq: {:?}",
        both[0]
            .candidates
            .iter()
            .take(5)
            .map(|c| &c.surface)
            .collect::<Vec<_>>()
    );
    assert_ne!(both[0].candidate_meta[hira_idx].last_rid, Some(1851));
    assert_ne!(both[0].candidate_meta[kanji_idx].last_rid, Some(1851));

    // 3. Truly OOV single_kanji learned (not in MockDict): Step 3 must float it to #1
    // instead of being blocked by a high-cost Step 2c entry.
    let mut oov_engine = ViterbiKkcEngine::new(
        Box::new(MockDict {
            entries: vec![DictToken {
                yomi: "こう".into(),
                surface: "公".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            }],
        }),
        UserDictionaryStore::in_memory(),
    );
    oov_engine.user_store.record_selection("こう", "煌");
    let oov = oov_engine.convert_sentence("こう");
    assert_eq!(oov[0].candidates[0].surface, "煌");
    assert!(oov[0].candidates[0].is_learned);
}

#[test]
fn real_mozc_conversion_and_resize_preserve_structural_invariants() {
    fn assert_invariants(clauses: &[viterbi::BunsetsuClause], original: &str) {
        assert!(!clauses.is_empty(), "no clauses for {original}");
        let joined_yomi: String = clauses.iter().map(|c| c.yomi.as_str()).collect();
        assert_eq!(joined_yomi, original, "reading was not conserved");
        for clause in clauses {
            assert_eq!(clause.candidates.len(), clause.candidate_meta.len());
            assert!(!clause.candidates.is_empty());
            let mut surfaces = std::collections::HashSet::new();
            for candidate in &clause.candidates {
                assert!(candidate.yomi == clause.yomi);
                assert!(
                    surfaces.insert(&candidate.surface),
                    "duplicate {} for {}",
                    candidate.surface,
                    clause.yomi
                );
            }
            assert!(
                surfaces.contains(&clause.yomi),
                "missing hiragana fallback for {}",
                clause.yomi
            );
            let katakana = viterbi::hiragana_to_katakana(&clause.yomi);
            assert!(
                surfaces.contains(&katakana),
                "missing katakana fallback for {}",
                clause.yomi
            );
        }
    }

    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    let inputs = vec![
        "きょうはいいてんきですね".to_string(),
        "かれはえーてるゔぁーすとがすきだ".to_string(),
        "にせんにじゅうろく".to_string(),
        "しせんをそらした".to_string(),
        "あめあがりのほそいみちをあるいているととおくでだれかがぼくのなまえをよんだ".to_string(),
        "こう".repeat(30),
    ];
    for input in inputs {
        let initial = engine.convert_sentence(&input);
        assert_invariants(&initial, &input);
        let mut resized = initial;
        for round in 0..4 {
            let clause_index = round % resized.len();
            let delta = if round % 2 == 0 { 1 } else { -1 };
            resized = engine.resize_clause(&resized, clause_index, delta);
            assert_invariants(&resized, &input);
        }
    }
}

#[test]
fn romaji_backspace_property_keeps_raw_and_display_buffers_aligned() {
    for input in [
        "akka", "anka", "attta", "annka", "annnka", "matcha", "kya", "nn", "dai2shou", "a---",
        "a...", "--", "...",
    ] {
        let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
        let mut prefs = ImePrefs::default();
        for ch in input.chars() {
            let key = match ch {
                'a' => KeyCode::A,
                'c' => KeyCode::C,
                'd' => KeyCode::D,
                'h' => KeyCode::H,
                'i' => KeyCode::I,
                'k' => KeyCode::K,
                'm' => KeyCode::M,
                'n' => KeyCode::N,
                'o' => KeyCode::O,
                's' => KeyCode::S,
                't' => KeyCode::T,
                'u' => KeyCode::U,
                'y' => KeyCode::Y,
                '2' => KeyCode::Num2,
                '-' => KeyCode::Minus,
                '.' => KeyCode::Period,
                _ => panic!("unsupported property input: {ch}"),
            };
            ime.handle_key(
                HardwareKeyStroke::simple(key),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
            assert!(
                ime.preedit_romaji_is_aligned_for_test(),
                "unaligned after {ch} in {input}"
            );
        }
        for step in 0..=input.len() {
            ime.handle_key(
                HardwareKeyStroke::simple(KeyCode::Backspace),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
            if input == "attta" {
                assert!(
                    !ime.render_state().inline_text.contains('t'),
                    "stranded ASCII 't' after backspace {step}: {:?}",
                    ime.render_state().inline_text
                );
            }
            assert!(
                ime.preedit_romaji_is_aligned_for_test(),
                "unaligned after backspace {step} in {input}"
            );
        }
        assert_eq!(ime.phase(), ImePhase::Idle, "did not drain {input}");
        assert!(ime.render_state().inline_text.is_empty());
    }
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

#[test]
fn real_mozc_kana_numeral_counters_expand_formats_and_keep_kanji_first() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };

    let year = engine.convert_sentence("にせんにじゅうろくねん");
    assert_eq!(year.len(), 1);
    assert_eq!(year[0].current_surface(), "二千二十六年");
    let year_cands: Vec<&str> = year[0]
        .candidates
        .iter()
        .map(|c| c.surface.as_str())
        .collect();
    for expected in ["二千二十六年", "2026年", "二〇二六年", "２０２６年"] {
        assert!(
            year_cands.contains(&expected),
            "missing {expected} in {year_cands:?}"
        );
    }

    for (yomi, expected_top, expected_arabic) in [
        ("じゅうにしょう", "十二章", "12章"),
        ("にじゅうしゅうねん", "二十周年", "20周年"),
        ("にじゅうくみ", "二十組", "20組"),
    ] {
        let clauses = engine.convert_sentence(yomi);
        let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
        assert_eq!(converted, expected_top, "{yomi}: got {converted}");
        let all_cands: Vec<&str> = clauses
            .iter()
            .flat_map(|c| c.candidates.iter().map(|k| k.surface.as_str()))
            .collect();
        assert!(
            all_cands.contains(&expected_top) && all_cands.contains(&expected_arabic),
            "{yomi}: expected {expected_top} & {expected_arabic} in {all_cands:?}"
        );
    }

    // Bare にじゅうしょう natively scores に重症 (7961) ahead of Mozc's own 二十章 (9091);
    // verify the counter guard allows both 二十/20 prefixes and 二十章/20章 Stage-2 paths.
    let sho_tokens = number_rewriter::kana_number_prefix_tokens("にじゅうしょう", 0, true);
    let sho_surfaces: Vec<&str> = sho_tokens.iter().map(|t| t.surface.as_str()).collect();
    assert!(
        sho_surfaces.contains(&"二十") && sho_surfaces.contains(&"20"),
        "expected 二十 & 20 for にじゅうしょう, got {sho_surfaces:?}"
    );
    let sho_paths = engine.clause_nbest_paths("にじゅうしょう", 0, 0, None);
    let sho_path_surfaces: Vec<&str> = sho_paths.iter().map(|p| p.0.as_str()).collect();
    assert!(
        sho_path_surfaces.contains(&"二十章") && sho_path_surfaces.contains(&"20章"),
        "expected 二十章 & 20章 in Stage-2 paths for にじゅうしょう, got {sho_path_surfaces:?}"
    );

    let sha_tokens = number_rewriter::kana_number_prefix_tokens("にじゅうしゃ", 0, true);
    let sha_surfaces: Vec<&str> = sha_tokens.iter().map(|t| t.surface.as_str()).collect();
    assert!(
        sha_surfaces.contains(&"二十") && sha_surfaces.contains(&"20"),
        "expected 二十 & 20 for にじゅうしゃ, got {sha_surfaces:?}"
    );
}

#[test]
fn escape_then_backspace_after_trailing_n_preserves_preceding_kana_and_romaji() {
    let type_keys = |ime: &mut JapaneseImeController, prefs: &mut ImePrefs, keys: &[KeyCode]| {
        for &key in keys {
            ime.handle_key(
                HardwareKeyStroke::simple(key),
                prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
        }
    };

    // 1. nihon -> Space -> Escape -> Backspace -> にほ -> F9 -> niho
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs::default();
    type_keys(
        &mut ime,
        &mut prefs,
        &[
            KeyCode::N,
            KeyCode::I,
            KeyCode::H,
            KeyCode::O,
            KeyCode::N,
            KeyCode::Space,
            KeyCode::Escape,
            KeyCode::Backspace,
        ],
    );
    assert_eq!(ime.phase(), ImePhase::PreEdit);
    assert_eq!(ime.render_state().inline_text, "にほ");
    assert!(ime.preedit_romaji_is_aligned_for_test());
    type_keys(&mut ime, &mut prefs, &[KeyCode::F9]);
    assert_eq!(ime.render_state().inline_text, "niho");

    // 2. kan -> Space -> Escape -> Backspace -> か (must not drop to Idle)
    let mut ime2 = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs2 = ImePrefs::default();
    type_keys(
        &mut ime2,
        &mut prefs2,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::Space,
            KeyCode::Escape,
            KeyCode::Backspace,
        ],
    );
    assert_eq!(ime2.phase(), ImePhase::PreEdit);
    assert_eq!(ime2.render_state().inline_text, "か");
    assert!(ime2.preedit_romaji_is_aligned_for_test());

    // 3. kan -> F7 -> Escape -> Backspace -> か (must not drop to Idle)
    let mut ime3 = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs3 = ImePrefs::default();
    type_keys(
        &mut ime3,
        &mut prefs3,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::F7,
            KeyCode::Escape,
            KeyCode::Backspace,
        ],
    );
    assert_eq!(ime3.phase(), ImePhase::PreEdit);
    assert_eq!(ime3.render_state().inline_text, "か");
    assert!(ime3.preedit_romaji_is_aligned_for_test());
}

#[test]
fn escape_then_backspace_after_dangling_consonant_pops_single_char_and_realigns() {
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs::default();
    for key in [
        KeyCode::K,
        KeyCode::A,
        KeyCode::K,
        KeyCode::Space,
        KeyCode::Escape,
        KeyCode::Backspace,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert_eq!(ime.phase(), ImePhase::PreEdit);
    assert_eq!(ime.render_state().inline_text, "か");
    assert!(ime.preedit_romaji_is_aligned_for_test());

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F9),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "ka");
}

#[test]
fn multi_clause_f9_latin_cycle_slices_focused_clause_romaji() {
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
                yomi: "てんき".into(),
                surface: "天気".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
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
    for key in [
        KeyCode::K,
        KeyCode::Y,
        KeyCode::O,
        KeyCode::U,
        KeyCode::T,
        KeyCode::E,
        KeyCode::N,
        KeyCode::K,
        KeyCode::I,
        KeyCode::Space,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert_eq!(ime.render_state().clause_spans.len(), 2);
    assert_eq!(ime.render_state().inline_text, "今日天気");

    for expected in ["kyou天気", "KYOU天気", "ｋｙｏｕ天気"] {
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::F9),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert_eq!(ime.render_state().inline_text, expected);
    }

    // Move focus to clause 1 and verify F9/F10 cycle only clause 1's romaji.
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Right),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F9),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "ｋｙｏｕtenki");

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::F10),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.render_state().inline_text, "ｋｙｏｕTENKI");
}
