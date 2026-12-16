pub mod controller;
pub mod homophone_notes;
pub mod key_layout;
pub mod mozc_dict;
pub mod romaji;
pub mod user_dict;
pub mod viterbi;

pub use controller::{
    ImeKeyOutcome, ImePhase, ImePrefs, ImeRenderState, JapaneseImeController, WritingDirection,
};
pub use key_layout::{
    HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
};
pub use mozc_dict::{EmptyKkcDictionary, KkcDictionary, MozcMmapDictionary};
pub use user_dict::{LearningSaveSnapshot, UserDictionaryStore};
pub use viterbi::{KkcCandidate, ViterbiKkcEngine};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::mozc_dict::{DictToken, PosRole};

    struct MockDict {
        entries: Vec<DictToken>,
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
        assert!(
            matches!(out, ImeKeyOutcome::Consumed { commit_text, .. } if !commit_text.is_empty())
        );
        assert_eq!(ime.phase(), ImePhase::Idle);
    }

    #[test]
    fn next_character_autocommit_replaces_converted_suffix() {
        let cases = [
            (
                "コーヒー",
                HardwareKeyStroke::simple(KeyCode::Minus),
                "私は",
                "コーヒ――",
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
    fn real_mozc_mmap_and_swash_font_integration() {
        let require_real_assets = crate::sys_util::env_flag_enabled("MOMOJI_REQUIRE_REAL_ASSETS");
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
                "MOMOJI_REQUIRE_REAL_ASSETS=1 requires {} and {}; run `cargo run --release -p xtask -- prepare-assets` first",
                dict_path.display(),
                conn_path.display()
            );
        }

        let fonts_dir = assets_root.join("fonts");
        let serif_path = fonts_dir.join("NotoSerifJP-VF.ttf");
        if serif_path.is_file() {
            let mut fonts = crate::render::SwashFontEngine::load_from_dir(&fonts_dir);
            let mut c_thin = crate::render::GrayCanvas::new(128, 128);
            let mut c_bold = crate::render::GrayCanvas::new(128, 128);
            fonts.draw_text(
                &mut c_thin,
                "漢",
                16.0,
                96.0,
                crate::config::WriterFontFamily::Mincho,
                64.0,
                -2,
                0x00,
                None,
            );
            fonts.draw_text(
                &mut c_bold,
                "漢",
                16.0,
                96.0,
                crate::config::WriterFontFamily::Mincho,
                64.0,
                4,
                0x00,
                None,
            );
            let ink_thin: u64 = c_thin.pixels.iter().map(|&p| (255 - p) as u64).sum();
            let ink_bold: u64 = c_bold.pixels.iter().map(|&p| (255 - p) as u64).sum();
            assert!(ink_thin > 0, "thin kanji glyph must render non-empty ink");
            assert!(
                ink_bold > ink_thin,
                "variable font weight +4 ({}) must be darker than -2 ({})",
                ink_bold,
                ink_thin
            );
        } else if require_real_assets {
            panic!(
                "MOMOJI_REQUIRE_REAL_ASSETS=1 requires {}; run `cargo run --release -p xtask -- prepare-assets` first",
                serif_path.display()
            );
        }
    }
}
