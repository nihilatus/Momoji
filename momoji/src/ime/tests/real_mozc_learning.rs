use super::*;

#[test]
fn real_mozc_checkpoint_a_learning_transfer_and_long_conjugation() {
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };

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
    let Some(engine) = real_mozc_engine_or_skip() else {
        return;
    };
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
fn real_mozc_phase2_bigram_suffix_and_numbers() {
    let Some(mut engine) = real_mozc_engine_or_skip() else {
        return;
    };

    // 1. Context bigram disambiguation with real Mozc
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
