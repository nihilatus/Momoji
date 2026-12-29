use super::*;

#[test]
fn truncate_graphemes_with_ellipsis_never_splits_clusters() {
    // NFD dakuten, IVS, and ZWJ emoji are single clusters each.
    let text = "か\u{3099}葛\u{E0100}👨\u{200D}👩あいう";
    assert_eq!(grapheme_count(text), 6);
    assert_eq!(
        truncate_graphemes_with_ellipsis(text, 6),
        text,
        "exactly at the limit stays intact"
    );
    assert_eq!(
        truncate_graphemes_with_ellipsis(text, 4),
        "か\u{3099}葛\u{E0100}👨\u{200D}👩…"
    );
    assert_eq!(truncate_graphemes_with_ellipsis(text, 1), "…");
    assert_eq!(truncate_graphemes_with_ellipsis("", 3), "");
    assert_eq!(truncate_graphemes_with_ellipsis("短い", 0), "…");
    assert_eq!(truncate_graphemes_with_ellipsis("短い", 5), "短い");
}

#[test]
fn grapheme_boundaries_handle_nfd_ivs_emoji_flags_and_crlf() {
    // NFD Japanese dakuten: か + U+3099
    let nfd = "か\u{3099}あ";
    assert_eq!(next_cluster_end(nfd, 0), 6);
    assert_eq!(snap_to_cluster_boundary(nfd, 3), 0);
    assert_eq!(prev_cluster_start(nfd, 6), 0);
    assert_eq!(prev_cluster_start(nfd, 9), 6);
    assert_eq!(grapheme_count(nfd), 2);

    // IVS kanji
    let ivs = "葛\u{E0100}飾";
    assert_eq!(next_cluster_end(ivs, 0), 7);
    assert_eq!(snap_to_cluster_boundary(ivs, 3), 0);
    assert_eq!(prev_cluster_start(ivs, 7), 0);
    assert_eq!(grapheme_count(ivs), 2);

    // Emoji skin tone modifier
    let skin = "👍\u{1F3FD}a";
    assert_eq!(next_cluster_end(skin, 0), 8);
    assert_eq!(snap_to_cluster_boundary(skin, 4), 0);
    assert_eq!(prev_cluster_start(skin, 8), 0);
    assert_eq!(grapheme_count(skin), 2);

    // ZWJ emoji sequence
    let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦!";
    let emoji_len = family.len() - 1;
    assert_eq!(next_cluster_end(family, 0), emoji_len);
    assert_eq!(snap_to_cluster_boundary(family, 4), 0);
    assert_eq!(prev_cluster_start(family, emoji_len), 0);
    assert_eq!(grapheme_count(family), 2);

    // Regional indicator flags
    let flags = "🇯🇵🇹🇼";
    assert_eq!(next_cluster_end(flags, 0), 8);
    assert_eq!(snap_to_cluster_boundary(flags, 4), 0);
    assert_eq!(snap_to_cluster_boundary(flags, 12), 8);
    assert_eq!(prev_cluster_start(flags, 16), 8);
    assert_eq!(grapheme_count(flags), 2);

    // CRLF stays atomic
    let crlf = "a\r\nb";
    assert_eq!(next_cluster_end(crlf, 1), 3);
    assert_eq!(snap_to_cluster_boundary(crlf, 2), 1);
    assert_eq!(prev_cluster_start(crlf, 3), 1);
    assert_eq!(grapheme_count(crlf), 3);
    assert_eq!(measure_text(crlf).visible_grapheme_count, 2);
}

#[test]
fn text_metrics_separates_bytes_graphemes_and_genko_cells() {
    let doc = "「はい」\nか\u{3099}2026年";
    let m = measure_text(doc);
    assert_eq!(m.utf8_bytes, doc.len());
    // 「 は い 」 \n が 2 0 2 6 年 => 11 graphemes (10 excluding newline)
    assert_eq!(m.grapheme_count, 11);
    assert_eq!(m.visible_grapheme_count, 10);
    // Line 1: 4 chars + newline => 20 cells; Line 2: が(1) + 2026(2) + 年(1) = 4 cells
    assert_eq!(m.genko_cells, 24);
    assert_eq!(m.genko_lines, 2);
    assert_eq!(measure_text(&"あ".repeat(400)).genko_cells, 400);
}

#[test]
fn char_roles_cover_kinsoku_hanging_small_kana_and_rotation() {
    let cases: &[(char, CharRoles)] = &[
        ('。', NO_LINE_START | HANGING_ALLOWED | UPPER_RIGHT_PUNCT),
        ('、', NO_LINE_START | HANGING_ALLOWED | UPPER_RIGHT_PUNCT),
        ('」', NO_LINE_START),
        ('！', NO_LINE_START),
        ('っ', NO_LINE_START | SMALL_KANA),
        ('ゃ', NO_LINE_START | SMALL_KANA),
        ('ヵ', NO_LINE_START | SMALL_KANA),
        ('「', NO_LINE_END),
        ('…', INSEPARABLE | ROTATE_VERTICAL),
        ('―', INSEPARABLE | ROTATE_VERTICAL),
        ('ー', NO_LINE_START | ROTATE_VERTICAL),
        ('A', ROTATE_VERTICAL),
        ('あ', CharRoles(0)),
    ];
    for &(ch, expected) in cases {
        assert_eq!(char_roles(ch), expected, "ch={ch:?}");
    }
    // Helper predicates delegate directly to char_roles.
    assert!(is_line_start_prohibited("。"));
    assert_eq!(
        is_line_start_prohibited("。"),
        char_roles('。').contains(NO_LINE_START)
    );
    assert!(!is_line_start_prohibited("あ"));
    assert!(!is_line_start_prohibited("あ゙"));
    let upper = map_for_vertical("。");
    assert!(upper.shift_upper_right && !upper.shift_small_kana);
    let small = map_for_vertical("ゃ");
    assert!(small.shift_small_kana && !small.shift_upper_right);
    let rotated = map_for_vertical("…");
    assert!(rotated.rotate90);
    // Metrics match centralized ruby-ready defaults.
    assert_eq!(DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio, 1.00);
    assert_eq!(RUBY_VERTICAL_CELL_STEP_RATIO, 1.00);
    assert_eq!(VERTICAL_FIRST_COL_RIGHT_INSET_RATIO, 1.10);
    assert_eq!(HORIZONTAL_FIRST_LINE_BASELINE_RATIO, 1.54);
    assert_eq!(DEFAULT_TYPESET_METRICS.vertical_col_step_ratio, 1.85);
    assert_eq!(DEFAULT_TYPESET_METRICS.horizontal_line_step_ratio, 1.90);
    assert_eq!(
        DEFAULT_TYPESET_METRICS.vertical_upper_right_shift,
        (0.60, -0.62)
    );
    assert_eq!(
        DEFAULT_TYPESET_METRICS.vertical_small_kana_shift,
        (0.14, -0.12)
    );
}

#[test]
fn jlreq_cl01_through_cl11_roles_and_inseparable_pairs() {
    for ch in ['（', '「', '『', '《', '【', '〈', '〔', '［', '｛', '〝'] {
        assert!(
            char_roles(ch).contains(NO_LINE_END),
            "cl-01 {ch:?} missing NO_LINE_END"
        );
    }
    for ch in ['）', '」', '』', '》', '】', '〉', '〕', '］', '｝', '〟'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START),
            "cl-02 {ch:?} missing NO_LINE_START"
        );
    }
    for ch in ['‐', '゠', '–', '〜', '～'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START | ROTATE_VERTICAL),
            "cl-03 {ch:?} missing NO_LINE_START|ROTATE_VERTICAL"
        );
    }
    for ch in ['！', '？', '‼', '⁉', '⁇', '⁈'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START),
            "cl-04 {ch:?} missing NO_LINE_START"
        );
    }
    for ch in ['・', '：', '；'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START),
            "cl-05 {ch:?} missing NO_LINE_START"
        );
    }
    assert!(
        !map_for_vertical("；").rotate90,
        "full-width ； must stay upright in vertical fallback"
    );
    assert_eq!(map_for_vertical("［").text, "﹇");
    assert_eq!(map_for_vertical("］").text, "﹈");
    for ch in ['。', '．', '、', '，'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START | HANGING_ALLOWED),
            "cl-06/07 {ch:?} missing NO_LINE_START|HANGING_ALLOWED"
        );
    }
    for ch in ['—', '―', '─', '…', '‥', '〳', '〴'] {
        let roles = char_roles(ch);
        assert!(
            roles.contains(INSEPARABLE),
            "cl-08 {ch:?} missing INSEPARABLE"
        );
        assert!(
            !roles.contains(NO_LINE_START),
            "cl-08 {ch:?} must not be NO_LINE_START"
        );
    }
    assert!(char_roles('〵').contains(NO_LINE_START | INSEPARABLE));
    for ch in ['々', '〻', 'ゝ', 'ゞ', 'ヽ', 'ヾ'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START),
            "cl-09 {ch:?} missing NO_LINE_START"
        );
    }
    assert!(char_roles('ー').contains(NO_LINE_START));
    for ch in ['ゕ', 'ゖ', 'っ', 'ゃ', 'ッ', 'ヵ', 'ヶ'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START | SMALL_KANA),
            "cl-11 {ch:?} missing NO_LINE_START|SMALL_KANA"
        );
    }

    assert!(is_inseparable_pair("…", "…"));
    assert!(is_inseparable_pair("―", "―"));
    assert!(is_inseparable_pair("─", "─"));
    assert!(is_inseparable_pair("〳", "〵"));
    assert!(is_inseparable_pair("〴", "〵"));
    assert!(!is_inseparable_pair("〳", "〳"));
    assert!(!is_inseparable_pair("〵", "〵"));
}

#[test]
fn detect_heading_level_covers_all_atx_boundaries() {
    for (body, expected) in [
        ("# 一章", 1u8),
        ("## 二章", 2),
        ("### 三章", 3),
        ("#### 四章", 4),
        ("##### 五章", 5),
        ("###### 六章", 6),
        // Seven or more '#' is not a heading.
        ("####### 七章", 0),
        ("########", 0),
        // '#' glued to text (no following whitespace) is not a heading.
        ("#章", 0),
        ("#空白なし", 0),
        ("##x", 0),
        // ASCII space, tab and full-width space (\u{3000}) all qualify.
        ("# ", 1),
        ("#\t本文", 1),
        ("#\u{3000}本文", 1),
        ("##\u{3000}", 2),
        // A lone '#' (possibly followed only by whitespace) is a heading.
        ("#", 1),
        ("######", 6),
        ("#####\t", 5),
        // Non-headings.
        ("", 0),
        ("見出し", 0),
        (" # 前空白", 0),
        ("\u{3000}# 全形空白前", 0),
        ("a# 中", 0),
        ("##\r", 0),
    ] {
        assert_eq!(detect_heading_level(body), expected, "body={body:?}");
    }
}

#[test]
fn compute_page_numbers_reports_last_page_for_carried_over_tail_window() {
    assert_eq!(compute_page_numbers(12, 14, 15), (2, 2));
    assert_eq!(compute_page_numbers(14, 14, 15), (2, 2));
    assert_eq!(compute_page_numbers(0, 14, 15), (1, 2));
    assert_eq!(compute_page_numbers(100, 2, 250), (51, 125));
    assert_eq!(compute_page_numbers(0, 14, 1), (1, 1));
    assert_eq!(compute_page_numbers(0, 14, 14), (1, 1));
}

#[test]
fn measure_projected_paragraph_matches_plain_and_excludes_ruby_markup() {
    use crate::writer::inline_text::{
        project_paragraph, InlineProjectionMode, InlineRun, ProjectedParagraph,
    };

    for (raw, nl_len) in [
        ("", 0),
        ("\n", 1),
        ("\r\n", 2),
        ("あいう", 0),
        ("あいう\n", 1),
        ("あいう\r\n", 2),
        ("a\r\n", 2),
        ("ab\r", 0),
        ("\r", 0),
        ("a1b2c\n", 1),
    ] {
        let body_len = raw.len() - nl_len as usize;
        let projected = project_paragraph(&raw[..body_len]);
        assert_eq!(
            measure_projected_paragraph(&projected, &raw[body_len..], nl_len),
            measure_single_paragraph(raw, nl_len),
            "raw={raw:?} nl_len={nl_len}"
        );
    }

    let raw = "前｜漢字《かんじ》後\n";
    let body = &raw[..raw.len() - 1];
    let pre_end = "前".len();
    let raw_start = pre_end;
    let base_start = raw_start + "｜".len();
    let base_end = base_start + "漢字".len();
    let ruby_start = base_end + "《".len();
    let ruby_end = ruby_start + "かんじ".len();
    let raw_end = ruby_end + "》".len();

    let projected = ProjectedParagraph::from_runs(
        body,
        InlineProjectionMode::Plain,
        vec![
            InlineRun::Plain {
                raw_range: 0..pre_end,
            },
            InlineRun::Ruby {
                raw_range: raw_start..raw_end,
                base_range: base_start..base_end,
                ruby_range: ruby_start..ruby_end,
            },
            InlineRun::Plain {
                raw_range: raw_end..body.len(),
            },
        ],
    );
    let m = measure_projected_paragraph(&projected, "\n", 1);
    assert_eq!(m.visible_grapheme_count, 4); // 前漢字後
    assert_eq!(m.grapheme_count, 5); // 前漢字後\n
    assert_eq!(m.line_cells, 4);
    assert_eq!(m.genko_cells, GENKO_COLS);
    assert_eq!(m.genko_lines, 1);

    // Raw byte length is never affected by inline_text projection.
    assert_eq!(measure_text(raw).utf8_bytes, raw.len());
}

#[test]
fn typeset_profile_zh_tw_centers_punctuation_disables_hanging_and_skips_ruby_parsing() {
    use crate::writer::inline_text::{
        project_paragraph_with_mode, InlineProjectionMode, InlineRun,
    };
    use crate::writer::WriterDocumentBuffer;

    let comma = map_for_vertical("、");
    let small_tsu = map_for_vertical("っ");
    assert_ne!(
        vertical_glyph_offset_for_profile(&comma, 40.0, &TYPESET_PROFILE_JA),
        (0.0, 0.0)
    );
    assert_ne!(
        vertical_glyph_offset_for_profile(&small_tsu, 40.0, &TYPESET_PROFILE_JA),
        (0.0, 0.0)
    );

    assert_eq!(
        vertical_glyph_offset_for_profile(&comma, 40.0, &TYPESET_PROFILE_ZH_TW),
        (0.0, 0.0)
    );
    assert_eq!(
        vertical_glyph_offset_for_profile(&small_tsu, 40.0, &TYPESET_PROFILE_ZH_TW),
        (0.0, 0.0)
    );
    // Even if non-zero shift ratios are configured, the booleans suppress shifting.
    let mut custom_no_shift = TYPESET_PROFILE_JA;
    custom_no_shift.apply_upper_right_punct_shift = false;
    custom_no_shift.apply_small_kana_shift = false;
    assert_eq!(
        vertical_glyph_offset_for_profile(&comma, 40.0, &custom_no_shift),
        (0.0, 0.0)
    );
    assert_eq!(
        vertical_glyph_offset_for_profile(&small_tsu, 40.0, &custom_no_shift),
        (0.0, 0.0)
    );

    assert_eq!(TYPESET_PROFILE_ZH_TW.policy.max_hanging_chars, 0);
    const {
        assert!(!TYPESET_PROFILE_ZH_TW.ruby_features_enabled);
        assert!(TYPESET_PROFILE_JA.ruby_features_enabled);
    }
    assert_eq!(
        TYPESET_PROFILE_ZH_TW.default_projection_mode,
        InlineProjectionMode::Plain
    );
    assert_eq!(TYPESET_PROFILE_ZH_TW.vertical_gsub_lang_tag, Some(*b"ZHT "));
    assert_eq!(TYPESET_PROFILE_JA.vertical_gsub_lang_tag, Some(*b"JAN "));
    assert_eq!(TYPESET_PROFILE_JA.policy.max_hanging_chars, 1);
    assert_eq!(
        TYPESET_PROFILE_JA.default_projection_mode,
        InlineProjectionMode::ExplicitRuby
    );

    // Traditional Chinese text containing both `｜` and `《書名號》` stays literal in Plain mode.
    let sample = "甲｜乙讀了《紅樓夢》";
    let zh_buf = WriterDocumentBuffer::new_with_profile(sample, TYPESET_PROFILE_ZH_TW);
    assert_eq!(zh_buf.projection_mode(), InlineProjectionMode::Plain);
    assert_eq!(zh_buf.typeset_profile(), TYPESET_PROFILE_ZH_TW);
    let projected = project_paragraph_with_mode(sample, zh_buf.projection_mode());
    assert!(projected.is_plain_identity());
    assert_eq!(projected.visible_base_text(), sample);
    assert!(projected
        .runs()
        .iter()
        .all(|run| matches!(run, InlineRun::Plain { .. })));

    let ja_buf = WriterDocumentBuffer::new(sample);
    assert_eq!(ja_buf.projection_mode(), InlineProjectionMode::ExplicitRuby);
    assert_eq!(ja_buf.typeset_profile(), TYPESET_PROFILE_JA);
}

#[test]
fn measure_text_with_config_respects_plain_mode_and_custom_genko_cols() {
    use crate::writer::inline_text::InlineProjectionMode;

    let ruby_text = "｜甲《乙》";
    let ja = measure_text_with_config(ruby_text, TYPESET_PROFILE_JA.metrics_config());
    assert_eq!(ja.visible_grapheme_count, 1);
    assert_eq!(ja.genko_cells, 1);

    let zh = measure_text_with_config(ruby_text, TYPESET_PROFILE_ZH_TW.metrics_config());
    assert_eq!(zh.visible_grapheme_count, 5);
    assert_eq!(zh.genko_cells, 5);
    assert_eq!(zh.utf8_bytes, ja.utf8_bytes);

    let line = format!("{}\n", "あ".repeat(22));
    let default_grid = measure_text_with_config(&line, TextMetricsConfig::DEFAULT);
    assert_eq!(default_grid.genko_lines, 2);
    assert_eq!(default_grid.genko_cells, 40);

    let wide = measure_text_with_config(
        &line,
        TextMetricsConfig {
            projection_mode: InlineProjectionMode::Plain,
            genko_cols: 25,
        },
    );
    assert_eq!(wide.genko_lines, 1);
    assert_eq!(wide.genko_cells, 25);

    assert_eq!(
        compute_genko_grid_with_mode(ruby_text, 20, true, InlineProjectionMode::Plain),
        (5, 1)
    );
    assert_eq!(
        compute_genko_grid_with_mode(ruby_text, 20, true, InlineProjectionMode::ExplicitRuby),
        (1, 1)
    );
}

#[test]
fn jlreq_missing_chars_nfd_iteration_and_vs_vertical_mapping() {
    for ch in [
        '〞', ']', '}', '”', '’', '〗', '〙', '〛', '｠', '｣', '｡', '､', '･', 'ｰ', ',', '.', ':',
        ';', '％', '%', '‰', '℃', '℉', '°', '′', '″', 'ｧ', 'ｨ', 'ｩ', 'ｪ', 'ｫ', 'ｯ', 'ｬ', 'ｭ', 'ｮ',
        '〵',
    ] {
        assert!(
            char_roles(ch).contains(NO_LINE_START),
            "missing NO_LINE_START for {ch:?}"
        );
    }
    for ch in [
        '(', '[', '{', '“', '‘', '〖', '〘', '〚', '｟', '｢', '￥', '¥', '＄', '$', '£', '€', '＃',
        '〒', '№',
    ] {
        assert!(
            char_roles(ch).contains(NO_LINE_END),
            "missing NO_LINE_END for {ch:?}"
        );
    }
    for ch in ['ㇰ', 'ㇿ'] {
        assert!(
            char_roles(ch).contains(NO_LINE_START | SMALL_KANA),
            "missing SMALL_KANA|NO_LINE_START for {ch:?}"
        );
    }
    assert!(char_roles('ｰ').contains(NO_LINE_START | ROTATE_VERTICAL));
    for arrow in ['←', '→', '↑', '↓'] {
        assert!(
            !char_roles(arrow).contains(ROTATE_VERTICAL),
            "arrow {arrow:?} must stay upright per UAX #50"
        );
    }

    // NFD iteration marks preserve NO_LINE_START; ordinary NFD kana stays empty.
    assert!(char_roles_for_cluster("ゝ\u{3099}").contains(NO_LINE_START));
    assert!(char_roles_for_cluster("ヽ\u{3099}").contains(NO_LINE_START));
    assert_eq!(char_roles_for_cluster("あ\u{3099}"), CharRoles(0));
    assert_eq!(char_roles_for_cluster("ゝ\u{3099}x"), CharRoles(0));

    // map_for_vertical preserves base roles on VS clusters without dropping VS via mapped_punct.
    let vs_rot = map_for_vertical("ー\u{FE00}");
    assert_eq!(vs_rot.text, "ー\u{FE00}");
    assert!(vs_rot.rotate90);
    let vs_punct = map_for_vertical("。\u{FE00}");
    assert_eq!(vs_punct.text, "。\u{FE00}");
    assert!(vs_punct.shift_upper_right);
    let vs_bracket = map_for_vertical("「\u{FE00}");
    assert_eq!(vs_bracket.text, "「\u{FE00}");
    assert!(!vs_bracket.rotate90);
    assert_eq!(map_for_vertical("「").text, "﹁");
    let non_vs = map_for_vertical("a\u{0301}");
    assert!(!non_vs.rotate90);
}
