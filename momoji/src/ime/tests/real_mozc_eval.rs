use super::*;

#[test]
fn real_mozc_mmap_integration() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
    let clauses = engine.convert_sentence("きょうはいいてんきですね");
    let converted: String = clauses.iter().map(|c| c.current_surface()).collect();
    assert!(
        converted.contains("今日") && converted.contains("天気"),
        "unexpected Mozc conversion: {}",
        converted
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
                assert!(candidate.reading == clause.yomi);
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
