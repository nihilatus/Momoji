use super::*;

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
    assert!(prefs.native_mode);
    assert_eq!(prefs.keyboard_layout, PhysicalKeyboardLayout::Us);
    assert_eq!(prefs.space_width_mode, SpaceWidthMode::GenkoFullWidth);
    assert_eq!(prefs.vertical_arrow_mode, VerticalImeArrowMode::StandardIme);
    assert_eq!(prefs.mode_badge(), "あ");

    prefs.native_mode = false;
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
    assert!(!prefs.native_mode);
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
    assert!(prefs.native_mode);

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
    assert!(!prefs.native_mode);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::ZenkakuHankaku),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.native_mode);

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

#[test]
fn learning_enabled_gates_user_store_recording() {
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
    assert!(ime.learning_enabled());

    ime.set_learning_enabled(false);
    assert!(!ime.learning_enabled());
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
        KeyCode::Enter,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert!(!ime.kkc_engine.user_store.is_learning_dirty());
    assert!(!ime.kkc_engine.user_store.is_learned("きょう", "今日"));

    ime.set_learning_enabled(true);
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
        KeyCode::Enter,
    ] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert!(ime.kkc_engine.user_store.is_learning_dirty());
    assert!(ime.kkc_engine.user_store.is_learned("きょう", "今日"));
}

#[test]
fn discard_composition_clears_all_non_idle_phases_without_learning() {
    let dict = MockDict {
        entries: vec![DictToken {
            yomi: "かんじ".into(),
            surface: "漢字".into(),
            lid: 1,
            rid: 1,
            cost: 1000,
            role: PosRole::Content,
            comment: None,
        }],
    };
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(dict),
        UserDictionaryStore::in_memory(),
    ));
    let mut prefs = ImePrefs::default();
    assert!(!ime.discard_composition());

    // PreEdit -> Idle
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
    assert!(ime.discard_composition());
    assert_eq!(ime.phase(), ImePhase::Idle);
    assert!(!ime.discard_composition());

    // InlineConvert -> Idle
    for key in [
        KeyCode::K,
        KeyCode::A,
        KeyCode::N,
        KeyCode::J,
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
    assert_eq!(ime.phase(), ImePhase::InlineConvert);
    assert!(ime.discard_composition());
    assert_eq!(ime.phase(), ImePhase::Idle);

    // CandidateBar -> Idle without mutating user_store
    for key in [
        KeyCode::K,
        KeyCode::A,
        KeyCode::N,
        KeyCode::J,
        KeyCode::I,
        KeyCode::Space,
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
    assert_eq!(ime.phase(), ImePhase::CandidateBar);
    assert!(ime.discard_composition());
    assert_eq!(ime.phase(), ImePhase::Idle);
    assert!(!ime.kkc_engine.user_store.is_learning_dirty());
}

#[test]
fn idle_muhenkan_and_henkan_conditionally_switch_native_mode() {
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs::default();
    assert!(prefs.native_mode);

    // Idle [あ] + Muhenkan -> switches to [A]
    let out = ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Muhenkan),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(
        out,
        ImeKeyOutcome::Consumed {
            commit_text: String::new(),
            delete_before_chars: 0,
        }
    );
    assert!(!prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::Idle);

    // Repeated Muhenkan while already [A] -> NotHandled (no redundant refresh)
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Muhenkan),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::NotHandled
    );
    assert!(!prefs.native_mode);

    // Idle [A] + Henkan -> switches back to [あ]
    let out = ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Henkan),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(
        out,
        ImeKeyOutcome::Consumed {
            commit_text: String::new(),
            delete_before_chars: 0,
        }
    );
    assert!(prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::Idle);

    // Repeated Henkan while already [あ] -> NotHandled
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Henkan),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::NotHandled
    );
    assert!(prefs.native_mode);

    // Shift rollover still switches cleanly
    let out = ime.handle_key(
        HardwareKeyStroke::with_mods(KeyCode::Muhenkan, true, false, false),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(matches!(out, ImeKeyOutcome::Consumed { .. }));
    assert!(!prefs.native_mode);
    let out = ime.handle_key(
        HardwareKeyStroke::with_mods(KeyCode::Henkan, true, false, false),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(matches!(out, ImeKeyOutcome::Consumed { .. }));
    assert!(prefs.native_mode);

    // Ctrl/Alt chords never switch mode
    for key in [KeyCode::Muhenkan, KeyCode::Henkan] {
        for (ctrl, alt) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                ime.handle_key(
                    HardwareKeyStroke::with_mods(key, false, ctrl, alt),
                    &mut prefs,
                    WritingDirection::Horizontal,
                    "",
                    None,
                ),
                ImeKeyOutcome::NotHandled
            );
            assert!(prefs.native_mode);
        }
    }
    prefs.native_mode = false;
    for key in [KeyCode::Muhenkan, KeyCode::Henkan] {
        for (ctrl, alt) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                ime.handle_key(
                    HardwareKeyStroke::with_mods(key, false, ctrl, alt),
                    &mut prefs,
                    WritingDirection::Horizontal,
                    "",
                    None,
                ),
                ImeKeyOutcome::NotHandled
            );
            assert!(!prefs.native_mode);
        }
    }

    // Full typing sequence: [あ] "ka"+Enter -> Muhenkan -> "abc" -> Henkan -> "ka" PreEdit
    prefs.native_mode = true;
    for key in [KeyCode::K, KeyCode::A] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Enter),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed {
            commit_text: "か".into(),
            delete_before_chars: 0,
        }
    );
    assert!(matches!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Muhenkan),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed { .. }
    ));
    for (key, expected) in [(KeyCode::A, "a"), (KeyCode::B, "b"), (KeyCode::C, "c")] {
        assert_eq!(
            ime.handle_key(
                HardwareKeyStroke::simple(key),
                &mut prefs,
                WritingDirection::Horizontal,
                "",
                None,
            ),
            ImeKeyOutcome::Consumed {
                commit_text: expected.into(),
                delete_before_chars: 0,
            }
        );
    }
    assert!(matches!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Henkan),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::Consumed { .. }
    ));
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
    assert_eq!(ime.render_state().inline_text, "か");
}

#[test]
fn composing_muhenkan_and_henkan_preserve_kana_cycle_and_conversion() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "かんじ".into(),
                surface: "漢字".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "かんじ".into(),
                surface: "感じ".into(),
                lid: 1,
                rid: 1,
                cost: 1200,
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

    // PreEdit "か" -> Muhenkan cycles katakana -> half katakana -> hiragana -> katakana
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
    for expected in ["カ", "ｶ", "か", "カ"] {
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::Muhenkan),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
        assert!(prefs.native_mode);
        assert_eq!(ime.phase(), ImePhase::InlineConvert);
        assert_eq!(ime.render_state().inline_text, expected);
    }
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Escape),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Escape),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert_eq!(ime.phase(), ImePhase::Idle);

    // PreEdit "かんじ" -> Henkan starts InlineConvert -> Henkan opens CandidateBar & steps
    // -> Shift+Henkan steps back -> Muhenkan cycles kana while keeping native_mode == true
    for key in [KeyCode::K, KeyCode::A, KeyCode::N, KeyCode::J, KeyCode::I] {
        ime.handle_key(
            HardwareKeyStroke::simple(key),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        );
    }
    assert_eq!(ime.phase(), ImePhase::PreEdit);
    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Henkan),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::InlineConvert);
    assert_eq!(ime.render_state().inline_text, "漢字");

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Henkan),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::CandidateBar);
    assert_eq!(ime.render_state().inline_text, "感じ");

    ime.handle_key(
        HardwareKeyStroke::with_mods(KeyCode::Henkan, true, false, false),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::CandidateBar);
    assert_eq!(ime.render_state().inline_text, "漢字");

    ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Muhenkan),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(prefs.native_mode);
    assert_eq!(ime.phase(), ImePhase::CandidateBar);
    assert_eq!(ime.render_state().inline_text, "かんじ");
}

#[test]
fn katakana_hiragana_no_longer_toggles_native_mode_while_kana_still_does() {
    let mut ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let mut prefs = ImePrefs {
        native_mode: false,
        ..ImePrefs::default()
    };

    assert_eq!(
        ime.handle_key(
            HardwareKeyStroke::simple(KeyCode::KatakanaHiragana),
            &mut prefs,
            WritingDirection::Horizontal,
            "",
            None,
        ),
        ImeKeyOutcome::NotHandled
    );
    assert!(!prefs.native_mode);

    let kana_out = ime.handle_key(
        HardwareKeyStroke::simple(KeyCode::Kana),
        &mut prefs,
        WritingDirection::Horizontal,
        "",
        None,
    );
    assert!(matches!(kana_out, ImeKeyOutcome::Consumed { .. }));
    assert!(prefs.native_mode);
}

#[test]
fn committed_conversion_tracking_covers_commit_truncate_and_discard() {
    let dict = MockDict {
        entries: vec![
            DictToken {
                yomi: "かんじ".into(),
                surface: "漢字".into(),
                lid: 1,
                rid: 1,
                cost: 1000,
                role: PosRole::Content,
                comment: None,
            },
            DictToken {
                yomi: "かんじ".into(),
                surface: "感じ".into(),
                lid: 1,
                rid: 1,
                cost: 1200,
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
    let feed = |ime: &mut JapaneseImeController, prefs: &mut ImePrefs, keys: &[KeyCode]| {
        let mut last = ImeKeyOutcome::NotHandled;
        for &key in keys {
            last = ime.handle_key(
                HardwareKeyStroke::simple(key),
                prefs,
                WritingDirection::Horizontal,
                "",
                None,
            );
        }
        last
    };

    // 1. Enter commit records exact conversion and take clears it.
    let out = feed(
        &mut ime,
        &mut prefs,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Enter,
        ],
    );
    assert_eq!(
        out,
        ImeKeyOutcome::Consumed {
            commit_text: "漢字".into(),
            delete_before_chars: 0
        }
    );
    let conv = ime.take_last_committed_conversion().expect("enter commit");
    assert_eq!(conv.surface, "漢字");
    assert_eq!(conv.clauses.len(), 1);
    assert_eq!(conv.clauses[0].yomi, "かんじ");
    assert!(ime.take_last_committed_conversion().is_none());

    // 2. pick_candidate_by_index records chosen candidate.
    feed(
        &mut ime,
        &mut prefs,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Space,
        ],
    );
    let picked = ime.pick_candidate_by_index(1).expect("pick candidate");
    let conv = ime
        .take_last_committed_conversion()
        .expect("picked conversion");
    assert_eq!(conv.surface, picked);
    assert_eq!(conv.clauses[0].yomi, "かんじ");

    // 3. flush_and_commit_all during conversion records conversion.
    feed(
        &mut ime,
        &mut prefs,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
        ],
    );
    let flushed = ime.flush_and_commit_all();
    assert_eq!(flushed, "漢字");
    let conv = ime
        .take_last_committed_conversion()
        .expect("flushed conversion");
    assert_eq!(conv.surface, "漢字");

    // 4. Next-char auto-commit preserves exact prefix conversion.
    let out = feed(
        &mut ime,
        &mut prefs,
        &[
            KeyCode::K,
            KeyCode::A,
            KeyCode::N,
            KeyCode::J,
            KeyCode::I,
            KeyCode::Space,
            KeyCode::Period,
        ],
    );
    match out {
        ImeKeyOutcome::Consumed { commit_text, .. } => {
            assert_eq!(commit_text, "漢字。");
            let conv = ime.take_last_committed_conversion().expect("auto commit");
            assert_eq!(conv.surface, "漢字");
            assert!(commit_text.starts_with(&conv.surface));
        }
        other => panic!("expected Consumed, got {other:?}"),
    }

    // 5. Next-char replacement truncating auto-committed punctuation keeps prefix or clears.
    let mut conv_opt = Some(CommittedConversion {
        surface: "漢字、".into(),
        clauses: vec![CommittedClause {
            surface: "漢字、".into(),
            yomi: "かんじ、".into(),
            morphemes: vec![
                CommittedMorpheme {
                    surface: "漢字".into(),
                    yomi: "かんじ".into(),
                },
                CommittedMorpheme {
                    surface: "、".into(),
                    yomi: "、".into(),
                },
            ],
        }],
    });
    crate::ime::controller::convert_truncate_for_test(&mut conv_opt, "漢字".len());
    let truncated = conv_opt.expect("aligned morpheme truncation");
    assert_eq!(truncated.surface, "漢字");
    assert_eq!(truncated.clauses[0].yomi, "かんじ");

    let mut conv_mid = Some(truncated.clone());
    crate::ime::controller::convert_truncate_for_test(&mut conv_mid, 3);
    assert!(conv_mid.is_none());

    // 6. PreEdit Enter commit and discard_composition produce None.
    feed(
        &mut ime,
        &mut prefs,
        &[KeyCode::K, KeyCode::A, KeyCode::Enter],
    );
    assert!(ime.take_last_committed_conversion().is_none());

    feed(
        &mut ime,
        &mut prefs,
        &[KeyCode::K, KeyCode::A, KeyCode::Space],
    );
    assert!(ime.discard_composition());
    assert!(ime.take_last_committed_conversion().is_none());
}

#[test]
fn ime_engine_key_classification_matches_japanese_shortcuts() {
    use crate::kernel::ImeEngine;

    let ime = JapaneseImeController::new(ViterbiKkcEngine::empty());
    let prefs = ImePrefs::default();
    let ctrl = |key| HardwareKeyStroke::with_mods(key, false, true, false);
    let alt = |key| HardwareKeyStroke::with_mods(key, false, false, true);
    let shift = |key| HardwareKeyStroke::with_mods(key, true, false, false);

    // Unconditional mode toggles / direct switches.
    for stroke in [
        ctrl(KeyCode::Space),
        ctrl(KeyCode::Semicolon),
        alt(KeyCode::Grave),
        HardwareKeyStroke::simple(KeyCode::ZenkakuHankaku),
        HardwareKeyStroke::simple(KeyCode::Eisu),
        HardwareKeyStroke::simple(KeyCode::Kana),
    ] {
        assert!(ime.is_mode_toggle_key(stroke), "{stroke:?}");
        assert!(ime.is_ime_control_key(stroke, prefs), "{stroke:?}");
    }

    // Conversion transliteration and dual-use Henkan/Muhenkan keys.
    for stroke in [
        HardwareKeyStroke::simple(KeyCode::Muhenkan),
        shift(KeyCode::Muhenkan),
        HardwareKeyStroke::simple(KeyCode::Henkan),
        shift(KeyCode::Henkan),
        HardwareKeyStroke::simple(KeyCode::F6),
        HardwareKeyStroke::simple(KeyCode::F7),
        HardwareKeyStroke::simple(KeyCode::F8),
        HardwareKeyStroke::simple(KeyCode::F9),
        HardwareKeyStroke::simple(KeyCode::F10),
        ctrl(KeyCode::U),
        ctrl(KeyCode::I),
        ctrl(KeyCode::K),
        ctrl(KeyCode::P),
    ] {
        assert!(!ime.is_mode_toggle_key(stroke), "{stroke:?}");
        assert!(ime.is_ime_control_key(stroke, prefs), "{stroke:?}");
    }

    // Modified Henkan/Muhenkan and unrelated keys stay outside IME control.
    for stroke in [
        ctrl(KeyCode::Muhenkan),
        alt(KeyCode::Muhenkan),
        ctrl(KeyCode::Henkan),
        alt(KeyCode::Henkan),
        ctrl(KeyCode::A),
        HardwareKeyStroke::simple(KeyCode::A),
        HardwareKeyStroke::simple(KeyCode::KatakanaHiragana),
    ] {
        assert!(!ime.is_mode_toggle_key(stroke), "{stroke:?}");
        assert!(!ime.is_ime_control_key(stroke, prefs), "{stroke:?}");
    }
}
