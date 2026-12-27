use super::*;
use crate::writer::cjk_rules::grapheme_boundaries;
use std::borrow::Cow;

#[test]
fn empty_and_plain_projection_are_zero_copy_identity() {
    let empty = project_paragraph("");
    assert_eq!(empty.raw_text(), "");
    assert_eq!(empty.mode(), InlineProjectionMode::ExplicitRuby);
    assert!(empty.runs().is_empty());
    assert!(!empty.has_ruby());
    assert!(empty.is_plain_identity());
    assert!(matches!(empty.visible_base_text(), Cow::Borrowed("")));
    assert_eq!(empty.editable_caret_stops(), vec![0]);

    let text = "吾輩は猫である。";
    let projected = project_paragraph(text);
    assert_eq!(projected.raw_text(), text);
    assert_eq!(projected.runs().len(), 1);
    assert!(matches!(
        &projected.runs()[0],
        InlineRun::Plain { raw_range } if *raw_range == (0..text.len())
    ));
    assert!(!projected.has_ruby());
    assert!(projected.is_plain_identity());
    let visible = projected.visible_base_text();
    assert!(matches!(visible, Cow::Borrowed(_)));
    assert!(std::ptr::eq(visible.as_ptr(), text.as_ptr()));
    assert_eq!(projected.snap_raw_offset_to_editable(3), 3);
    assert_eq!(projected.snap_raw_offset_to_editable(999), text.len());

    // Explicit Plain opt-out ignores Ruby syntax completely and stays zero-copy.
    let ruby_raw = "前｜漢字《かんじ》後";
    let plain_ruby = project_paragraph_with_mode(ruby_raw, InlineProjectionMode::Plain);
    assert!(!plain_ruby.has_ruby());
    assert!(plain_ruby.is_plain_identity());
    let v = plain_ruby.visible_base_text();
    assert!(matches!(v, Cow::Borrowed(_)));
    assert!(std::ptr::eq(v.as_ptr(), ruby_raw.as_ptr()));

    // Production default parses explicit Ruby spans.
    let active_ruby = project_paragraph(ruby_raw);
    assert!(active_ruby.has_ruby());
    assert_eq!(active_ruby.visible_base_text().as_ref(), "前漢字後");
}

#[test]
fn explicit_ruby_fast_path_is_zero_copy_when_markers_missing() {
    for text in ["", "吾輩は猫である。", "《重要》", "｜たてぼうだけ"] {
        let p = project_paragraph_with_mode(text, InlineProjectionMode::ExplicitRuby);
        assert!(!p.has_ruby(), "text={text:?}");
        assert!(p.is_plain_identity(), "text={text:?}");
        let vis = p.visible_base_text();
        assert!(matches!(vis, Cow::Borrowed(_)), "text={text:?}");
        assert!(std::ptr::eq(vis.as_ptr(), text.as_ptr()));
    }
}

#[test]
fn explicit_ruby_strict_grammar_and_fallback_edge_cases() {
    let literal_cases = [
        "《重要》",
        "新世界《ニューワールド》",
        "漢字《かんじ》",
        "｜《るび》",
        "｜漢字《》",
        "｜漢字《かんじ",
        "｜漢字",
        "｜漢\n字《かんじ》",
        "｜漢字《かん\nじ》",
        "｜漢字《かん\rじ》",
        "｜漢》字《かんじ》",
        "｜A《x《y》",
    ];
    for raw in literal_cases {
        let p = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);
        assert!(!p.has_ruby(), "must fall back to Plain: {raw:?}");
        assert!(p.is_plain_identity(), "must be identity: {raw:?}");
        assert_eq!(p.visible_base_text().as_ref(), raw);
    }

    // Nested delimiter recovery: earlier malformed candidate does not swallow later valid Ruby.
    for (raw, expected_vis, expected_base, expected_reading) in [
        ("｜不是｜漢字《かんじ》", "｜不是漢字", "漢字", "かんじ"),
        ("｜A《x｜漢字《かんじ》", "｜A《x漢字", "漢字", "かんじ"),
        ("｜A《x《｜漢字《かんじ》", "｜A《x《漢字", "漢字", "かんじ"),
        ("｜《》｜漢字《かんじ》", "｜《》漢字", "漢字", "かんじ"),
        ("｜漢《》｜字《じ》", "｜漢《》字", "字", "じ"),
    ] {
        let p = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);
        assert!(p.has_ruby(), "expected valid Ruby inside {raw:?}");
        assert_eq!(p.visible_base_text().as_ref(), expected_vis, "raw={raw:?}");
        let ruby = p.runs().iter().find(|r| r.is_ruby()).unwrap();
        assert_eq!(ruby.base_text(raw), expected_base);
        assert_eq!(ruby.ruby_text(raw), Some(expected_reading));
    }

    // Round-trip invariant: runs cover 0..raw.len() contiguously and losslessly.
    let complex = "前｜不是｜漢字《かんじ》中｜A《x｜東京《とうきょう》後";
    let p = project_paragraph_with_mode(complex, InlineProjectionMode::ExplicitRuby);
    let rebuilt: String = p.runs().iter().map(|r| &complex[r.raw_range()]).collect();
    assert_eq!(rebuilt, complex);
    assert_eq!(p.visible_base_text().as_ref(), "前｜不是漢字中｜A《x東京後");

    // Large pathological input stays linear.
    let stress = format!("{}｜漢字《かんじ》", "｜a《b".repeat(5_000));
    let sp = project_paragraph_with_mode(&stress, InlineProjectionMode::ExplicitRuby);
    assert!(sp.has_ruby());
    assert_eq!(sp.runs().len(), 2);
}

#[test]
fn plain_visible_cluster_boundaries_match_cjk_rules() {
    let samples = [
        "",
        "abc",
        "か\u{3099}葛\u{E0100}👍\u{1F3FD}👨\u{200D}👩\u{200D}👧\u{200D}👦🇯🇵",
        "「あいう。」\r\n",
    ];
    for sample in samples {
        let projected = project_paragraph(sample);
        assert_eq!(
            projected.editable_caret_stops(),
            grapheme_boundaries(sample),
            "sample={sample:?}"
        );
    }
}

#[test]
fn format_ruby_span_and_strip_ruby_markup_validate_strictly() {
    assert_eq!(
        format_ruby_span("漢字", "かんじ"),
        Some("｜漢字《かんじ》".to_string())
    );
    for (b, r) in [
        ("", "かんじ"),
        ("漢字", ""),
        ("漢\n字", "かんじ"),
        ("漢字", "かん\rじ"),
        ("｜漢字", "かんじ"),
        ("漢字《", "かんじ"),
        ("漢字》", "かんじ"),
        ("漢字", "｜かんじ"),
        ("漢字", "かん《じ"),
        ("漢字", "かん》じ"),
    ] {
        assert_eq!(format_ruby_span(b, r), None, "base={b:?} reading={r:?}");
    }

    let plain = "普通テキスト";
    assert!(matches!(
        strip_ruby_markup(plain, InlineProjectionMode::ExplicitRuby),
        Cow::Borrowed("普通テキスト")
    ));
    let ruby = "前｜漢字《かんじ》後";
    assert!(matches!(
        strip_ruby_markup(ruby, InlineProjectionMode::Plain),
        Cow::Borrowed("前｜漢字《かんじ》後")
    ));
    assert_eq!(
        strip_ruby_markup(ruby, InlineProjectionMode::ExplicitRuby).as_ref(),
        "前漢字後"
    );
}

#[test]
fn external_boundary_stops_snap_idempotence_and_stepping_bijection() {
    let cases = [
        ("前｜漢字《かんじ》後", vec![0, 3, 9, 27, 30]),
        ("｜漢字《かんじ》", vec![0, 6, 24]),
        ("前｜漢字《かんじ》", vec![0, 3, 9, 27]),
        ("｜漢《かん》｜字《じ》", vec![0, 18, 33]),
        ("｜漢《かん》後", vec![0, 18, 21]),
    ];
    for (raw, expected_stops) in cases {
        let p = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);
        let stops = p.editable_caret_stops();
        assert_eq!(stops, expected_stops, "raw={raw:?}");
        assert_eq!(
            stops.len(),
            p.visible_clusters().len() + 1,
            "bijection violated for {raw:?}"
        );

        // Snap is idempotent across every byte offset and always lands in `stops`.
        for byte in 0..=raw.len() {
            let s = p.snap_raw_offset_to_editable(byte);
            assert!(stops.contains(&s), "raw={raw:?} byte={byte} snapped={s}");
            assert_eq!(p.snap_raw_offset_to_editable(s), s);
        }

        // Forward and backward stepping traverse `stops` identically.
        let mut cur = stops[0];
        let mut fwd = vec![cur];
        while let Some(next) = p.step_editable_cluster(cur, 1) {
            fwd.push(next);
            cur = next;
        }
        assert_eq!(fwd, stops, "forward raw={raw:?}");
        assert_eq!(p.step_editable_cluster(*stops.last().unwrap(), 1), None);

        let mut cur = *stops.last().unwrap();
        let mut bwd = vec![cur];
        while let Some(prev) = p.step_editable_cluster(cur, -1) {
            bwd.push(prev);
            cur = prev;
        }
        bwd.reverse();
        assert_eq!(bwd, stops, "backward raw={raw:?}");
        assert_eq!(p.step_editable_cluster(stops[0], -1), None);
    }

    // Specific leading-Ruby check: snap(0) == 0, snap(3) == 0, snap(6) == 6, snap(9) == 24.
    let leading =
        project_paragraph_with_mode("｜漢字《かんじ》", InlineProjectionMode::ExplicitRuby);
    assert_eq!(leading.snap_raw_offset_to_editable(0), 0);
    assert_eq!(leading.snap_raw_offset_to_editable(3), 0);
    assert_eq!(leading.snap_raw_offset_to_editable(6), 6);
    assert_eq!(leading.snap_raw_offset_to_editable(9), 24);
    assert_eq!(leading.snap_raw_offset_to_editable(12), 24);
    assert_eq!(leading.snap_raw_offset_to_editable(24), 24);

    // Adjacent Rubies: `｜漢《かん》｜字《じ》` has exact external stops [0, 18, 33].
    let adj =
        project_paragraph_with_mode("｜漢《かん》｜字《じ》", InlineProjectionMode::ExplicitRuby);
    assert_eq!(adj.snap_raw_offset_to_editable(0), 0);
    assert_eq!(adj.snap_raw_offset_to_editable(3), 0);
    assert_eq!(adj.snap_raw_offset_to_editable(6), 18);
    assert_eq!(adj.snap_raw_offset_to_editable(18), 18);
    assert_eq!(adj.snap_raw_offset_to_editable(21), 18);
    assert_eq!(adj.snap_raw_offset_to_editable(24), 33);
}

#[test]
fn visible_segments_and_clusters_skip_ruby_markup_and_preserve_raw_ranges() {
    let raw = "前｜漢字《かんじ》後";
    let projected = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);
    let segs: Vec<_> = projected.visible_segments().collect();
    assert_eq!(
        segs,
        vec![
            VisibleSegment {
                raw_start: 0,
                raw_end: 3,
                text: "前"
            },
            VisibleSegment {
                raw_start: 6,
                raw_end: 12,
                text: "漢字"
            },
            VisibleSegment {
                raw_start: 27,
                raw_end: 30,
                text: "後"
            },
        ]
    );
    let clusters = projected.visible_clusters();
    assert_eq!(
        clusters,
        vec![
            VisibleCluster {
                raw_start: 0,
                raw_end: 3,
                text: "前"
            },
            VisibleCluster {
                raw_start: 6,
                raw_end: 9,
                text: "漢"
            },
            VisibleCluster {
                raw_start: 9,
                raw_end: 12,
                text: "字"
            },
            VisibleCluster {
                raw_start: 27,
                raw_end: 30,
                text: "後"
            },
        ]
    );
}

fn apply_plan(raw: &str, plan: &PlannedParagraphEdit) -> String {
    let mut out = raw.to_string();
    out.replace_range(plan.raw_span.clone(), &plan.replacement);
    out
}

#[test]
fn rewrite_edit_planner_handles_partial_cross_boundary_and_delimiter_insertion() {
    let raw = "前｜漢字《かんじ》後";
    let p = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);

    // Cross-boundary deletion `0..9` ("前漢") preserves unselected "字".
    let del_left = plan_deletion(&p, 0..9);
    assert_eq!(del_left.raw_span, 0..27);
    assert_eq!(del_left.replacement, "字");
    assert_eq!(del_left.post_cursor, 0);
    assert_eq!(apply_plan(raw, &del_left), "字後");

    // Cross-boundary replacement `0..9` with "X" preserves "字".
    let rep_left = plan_replacement(&p, 0..9, "X");
    assert_eq!(rep_left.raw_span, 0..27);
    assert_eq!(rep_left.replacement, "X字");
    assert_eq!(rep_left.post_cursor, 1);
    assert_eq!(apply_plan(raw, &rep_left), "X字後");

    // Cross-boundary deletion `9..30` ("字後") preserves "漢" with cursor right after "漢".
    let del_right = plan_deletion(&p, 9..30);
    assert_eq!(del_right.raw_span, 3..30);
    assert_eq!(del_right.replacement, "漢");
    assert_eq!(del_right.post_cursor, 6);
    assert_eq!(apply_plan(raw, &del_right), "前漢");

    // Cross-boundary replacement `9..30` with "Y" preserves "漢".
    let rep_right = plan_replacement(&p, 9..30, "Y");
    assert_eq!(rep_right.raw_span, 3..30);
    assert_eq!(rep_right.replacement, "漢Y");
    assert_eq!(rep_right.post_cursor, 7);
    assert_eq!(apply_plan(raw, &rep_right), "前漢Y");

    // Partial deletion inside base leaves valid Ruby wrapper.
    let bs_last = plan_backspace(&p, 27).unwrap();
    assert_eq!(bs_last.raw_span, 9..12);
    assert_eq!(bs_last.replacement, "");
    assert_eq!(bs_last.post_cursor, 24);
    assert_eq!(apply_plan(raw, &bs_last), "前｜漢《かんじ》後");

    let fd_first = plan_forward_delete(&p, 3).unwrap();
    assert_eq!(fd_first.raw_span, 6..9);
    assert_eq!(fd_first.replacement, "");
    assert_eq!(fd_first.post_cursor, 3);
    assert_eq!(apply_plan(raw, &fd_first), "前｜字《かんじ》後");

    // Deleting the sole remaining base char removes the entire Ruby run.
    let single =
        project_paragraph_with_mode("前｜漢《かん》後", InlineProjectionMode::ExplicitRuby);
    let bs_only = plan_backspace(&single, 21).unwrap();
    assert_eq!(bs_only.raw_span, 3..21);
    assert_eq!(bs_only.replacement, "");
    assert_eq!(bs_only.post_cursor, 3);
    assert_eq!(apply_plan("前｜漢《かん》後", &bs_only), "前後");

    // Inserting newline or delimiter strictly inside base unwraps atomically.
    for (ins, expected) in [
        ("\n", "前漢\n字後"),
        ("｜", "前漢｜字後"),
        ("《", "前漢《字後"),
        ("》", "前漢》字後"),
    ] {
        let pl = plan_insert(&p, 9, ins);
        assert_eq!(pl.raw_span, 3..27, "ins={ins:?}");
        assert_eq!(apply_plan(raw, &pl), expected, "ins={ins:?}");
        assert_eq!(pl.post_cursor, 3 + "漢".len() + ins.len());
    }

    // Inserting at external boundary `3` inserts outside `｜`.
    let ins_ext = plan_insert(&p, 3, "X");
    assert_eq!(ins_ext.raw_span, 3..3);
    assert_eq!(apply_plan(raw, &ins_ext), "前X｜漢字《かんじ》後");

    // Spanning two partial Rubies (`字東` is 6..30) preserves both unselected base ends.
    let two = "｜漢字《かんじ》｜東京《とうきょう》";
    let tp = project_paragraph_with_mode(two, InlineProjectionMode::ExplicitRuby);
    let span = plan_replacement(&tp, 6..30, "X");
    assert_eq!(apply_plan(two, &span), "漢X京");
    assert_eq!(span.post_cursor, "漢".len() + 1);
}

#[test]
fn sanitize_clipboard_slice_preserves_complete_and_strips_partial_ruby() {
    let raw = "前｜漢字《かんじ》後";
    let m = InlineProjectionMode::ExplicitRuby;
    assert_eq!(sanitize_clipboard_slice(raw, 0..raw.len(), m), raw);
    assert_eq!(sanitize_clipboard_slice(raw, 3..27, m), "｜漢字《かんじ》");
    assert_eq!(sanitize_clipboard_slice(raw, 0..9, m), "前漢");
    assert_eq!(sanitize_clipboard_slice(raw, 9..30, m), "字後");
    assert_eq!(sanitize_clipboard_slice(raw, 6..12, m), "漢字");
    assert_eq!(sanitize_clipboard_slice(raw, 3..6, m), "");
    assert_eq!(sanitize_clipboard_slice(raw, 12..27, m), "");
}

#[test]
fn extract_lookup_target_covers_selection_ruby_and_plain_words() {
    let raw = "あいう｜漢字《かんじ》えお。";
    let p = project_paragraph_with_mode(raw, InlineProjectionMode::ExplicitRuby);

    // Selection over full Ruby (`漢字` is 12..18) returns base, existing reading, and full raw range.
    let sel_ruby = extract_lookup_target(&p, 0, Some(12..18)).unwrap();
    assert_eq!(sel_ruby.visible_text, "漢字");
    assert_eq!(sel_ruby.existing_ruby.as_deref(), Some("かんじ"));
    assert_eq!(sel_ruby.raw_range, 9..33);
    assert!(sel_ruby.from_selection);

    // Selection partially overlapping Ruby strips markup in visible_text.
    let sel_partial = extract_lookup_target(&p, 0, Some(3..15)).unwrap();
    assert_eq!(sel_partial.visible_text, "いう漢");
    assert_eq!(sel_partial.existing_ruby, None);
    assert!(sel_partial.from_selection);

    // Caret touching or inside Ruby resolves the Ruby span.
    for cur in [9, 15, 33] {
        let t = extract_lookup_target(&p, cur, None).unwrap();
        assert_eq!(t.visible_text, "漢字", "cur={cur}");
        assert_eq!(t.existing_ruby.as_deref(), Some("かんじ"), "cur={cur}");
        assert_eq!(t.raw_range, 9..33, "cur={cur}");
        assert!(!t.from_selection);
    }

    // Plain word run before Ruby stops cleanly at Ruby boundary.
    let plain_pre = extract_lookup_target(&p, 3, None).unwrap();
    assert_eq!(plain_pre.visible_text, "あいう");
    assert_eq!(plain_pre.existing_ruby, None);
    assert_eq!(plain_pre.raw_range, 0..9);

    // Punctuation-only position returns None.
    let punct = project_paragraph_with_mode("。、", InlineProjectionMode::ExplicitRuby);
    assert_eq!(extract_lookup_target(&punct, 3, None), None);
}

#[test]
fn adjacent_plain_runs_count_as_plain_identity() {
    let raw = "あいうえ";
    let split = "あい".len();
    let projected = ProjectedParagraph::from_runs(
        raw,
        InlineProjectionMode::Plain,
        vec![
            InlineRun::Plain {
                raw_range: 0..split,
            },
            InlineRun::Plain {
                raw_range: split..raw.len(),
            },
        ],
    );
    assert!(!projected.has_ruby());
    assert!(projected.is_plain_identity());
    assert!(matches!(projected.visible_base_text(), Cow::Borrowed(_)));
}

#[test]
#[should_panic(expected = "inline run")]
fn from_runs_rejects_malformed_ranges_in_debug_and_release() {
    let raw = "あいう";
    let _ = ProjectedParagraph::from_runs(
        raw,
        InlineProjectionMode::Plain,
        vec![InlineRun::Plain { raw_range: 0..1 }],
    );
}

#[test]
fn ruby_skip_tracker_matches_explicit_ruby_projection_across_chunk_sizes() {
    let bodies = [
        "吾輩は猫である。",
        "plain ASCII text",
        "前｜漢字《かんじ》後",
        "前｜漢字《かんじ》中｜東京《とうきょう》後",
        "｜《るび》",
        "｜漢《》",
        "｜base《reading",
        "｜A｜B《あ》後",
        "｜A《x《y》後",
        "｜A》B《あ》後",
        "｜A《x｜B《あ》後",
        "｜A《》｜B《あ》",
        "｜A《｜B《あ》",
        "｜漢《かん》｜字《じ》",
        "｜漢《》｜字《じ》",
        "｜漢《｜字《じ》",
        "｜漢\n字《かんじ》",
        "｜漢\r字《かんじ》",
        "｜漢字《かん\nじ》後",
        "｜漢《かん》\r\n｜字《じ》",
        "🚀｜漢字《かんじ》✨abc｜東京《とうきょう》🎉",
    ];
    fn assert_copy<T: Copy>() {}
    assert_copy::<RubySkipTracker>();

    for body in bodies {
        let projected = project_paragraph_with_mode(body, InlineProjectionMode::ExplicitRuby);
        let expected_visible = projected.visible_base_text().len();
        for chunk_size in [1usize, 2, 3, 5, 7] {
            let mut tracker = RubySkipTracker::new();
            for chunk in body.as_bytes().chunks(chunk_size) {
                for &byte in chunk {
                    tracker.feed_byte(byte);
                }
            }
            // `finish_para` computes `body.len() - hidden_bytes`.
            let visible_body_bytes = tracker.finish_para(body.len());
            assert_eq!(
                visible_body_bytes, expected_visible,
                "body={body:?} chunk_size={chunk_size}"
            );
        }
    }
}

#[test]
fn ruby_skip_tracker_finish_para_resets_state_between_paragraphs() {
    let mut tracker = RubySkipTracker::new();
    let next_paragraphs = [
        "《あ》｜漢字《かんじ》",
        "あ》｜漢字《かんじ》",
        "あ《い》｜漢字《かんじ》",
    ];
    let first_paragraphs = [
        ("｜未完", "｜未完".len()),
        ("｜base《未完", "｜base《未完".len()),
        ("｜漢《かん》", "漢".len()),
    ];
    for (first, expected_first_visible) in first_paragraphs {
        for &byte in first.as_bytes() {
            tracker.feed_byte(byte);
        }
        assert_eq!(
            tracker.finish_para(first.len()),
            expected_first_visible,
            "first paragraph={first:?}"
        );
        for next in next_paragraphs {
            let expected_next =
                project_paragraph_with_mode(next, InlineProjectionMode::ExplicitRuby)
                    .visible_base_text()
                    .len();
            for &byte in next.as_bytes() {
                tracker.feed_byte(byte);
            }
            assert_eq!(
                tracker.finish_para(next.len()),
                expected_next,
                "state leaked from {first:?} into {next:?}"
            );
        }
    }
}

#[test]
fn classify_cluster_and_lookup_target_include_iteration_marks_and_cjk_compat() {
    for sample in ["々", "〆", "〇", "\u{FA10}"] {
        assert_eq!(
            classify_cluster(sample),
            WordCharClass::Kanji,
            "expected Kanji for {sample:?}"
        );
    }

    for (word, mark_offset) in [
        ("人々", "人".len()),
        ("時々", "時".len()),
        ("〆切", 0),
        ("二〇二六", "二".len()),
    ] {
        let p = project_paragraph(word);
        let at_start = extract_lookup_target(&p, 0, None).expect("target at start");
        assert_eq!(at_start.visible_text, word, "start cursor on {word}");
        assert_eq!(at_start.raw_range, 0..word.len());

        let at_mark = extract_lookup_target(&p, mark_offset, None).expect("target at mark");
        assert_eq!(at_mark.visible_text, word, "mark cursor on {word}");
        assert_eq!(at_mark.raw_range, 0..word.len());
    }
}
