use super::*;
use crate::writer::paragraph_tree::ParagraphTree;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

fn tree(text: &str) -> ParagraphTree {
    ParagraphTree::from_str(text)
}

fn assert_tiles(hunks: &[DiffHunk], left_total: usize, right_total: usize) {
    let mut left_cursor = TreeParaIdx(0);
    let mut right_cursor = TreeParaIdx(0);
    for hunk in hunks {
        assert_eq!(hunk.left_paras.start, left_cursor, "left gap at {hunk:?}");
        assert_eq!(
            hunk.right_paras.start, right_cursor,
            "right gap at {hunk:?}"
        );
        assert!(hunk.left_paras.end >= hunk.left_paras.start);
        assert!(hunk.right_paras.end >= hunk.right_paras.start);
        assert!(
            !(hunk.left_paras.is_empty() && hunk.right_paras.is_empty()),
            "empty hunk {hunk:?}"
        );
        match hunk.kind {
            DiffKind::Equal => assert_eq!(
                hunk.left_paras.end.offset_from(hunk.left_paras.start),
                hunk.right_paras.end.offset_from(hunk.right_paras.start),
                "equal hunk must be 1:1 {hunk:?}"
            ),
            DiffKind::Inserted => assert!(hunk.left_paras.is_empty(), "{hunk:?}"),
            DiffKind::Deleted => assert!(hunk.right_paras.is_empty(), "{hunk:?}"),
            DiffKind::Modified => {
                assert!(
                    !hunk.left_paras.is_empty() && !hunk.right_paras.is_empty(),
                    "{hunk:?}"
                )
            }
        }
        left_cursor = hunk.left_paras.end;
        right_cursor = hunk.right_paras.end;
    }
    assert_eq!(
        left_cursor.get(),
        left_total,
        "left units not fully covered"
    );
    assert_eq!(
        right_cursor.get(),
        right_total,
        "right units not fully covered"
    );
}

fn kinds(hunks: &[DiffHunk]) -> Vec<DiffKind> {
    hunks.iter().map(|h| h.kind).collect()
}

#[test]
fn patience_diff_handles_insert_delete_modify_and_empty_docs() {
    // Identical documents.
    let hunks = diff_paragraph_trees(&tree("一\n二\n三"), &tree("一\n二\n三"));
    assert_tiles(&hunks, 3, 3);
    assert_eq!(kinds(&hunks), vec![DiffKind::Equal]);

    // Empty vs empty (each tree has one empty paragraph).
    let hunks = diff_paragraph_trees(&tree(""), &tree(""));
    assert_tiles(&hunks, 1, 1);
    assert_eq!(kinds(&hunks), vec![DiffKind::Equal]);

    // Empty vs non-empty.
    let hunks = diff_paragraph_trees(&tree(""), &tree("本文"));
    assert_tiles(&hunks, 1, 1);
    assert_eq!(kinds(&hunks), vec![DiffKind::Modified]);

    // Completely different, same paragraph count: prefix/suffix strip
    // leaves the whole range; it must still tile both sides.
    let hunks = diff_paragraph_trees(&tree("甲\n乙\n丙"), &tree("子\n丑\n寅"));
    assert_tiles(&hunks, 3, 3);
    assert!(kinds(&hunks).iter().all(|k| *k != DiffKind::Equal));

    // Middle insert / delete / modify in one document pair. The
    // 丁 -> 挿入 substitution sits between the 丙 and 結 anchors with
    // no equal paragraph between the deletion and the insertion, so
    // the bounded LCS reports it as one Modified run (adjacent
    // delete+insert is indistinguishable from a substitution).
    let left = tree("序\n甲\n乙\n丙\n丁\n結");
    let right = tree("序\n甲\n乙改\n丙\n挿入\n結");
    let hunks = diff_paragraph_trees(&left, &right);
    assert_tiles(&hunks, 6, 6);
    assert_eq!(
        kinds(&hunks),
        vec![
            DiffKind::Equal,    // 序, 甲
            DiffKind::Modified, // 乙 -> 乙改
            DiffKind::Equal,    // 丙
            DiffKind::Modified, // 丁 -> 挿入
            DiffKind::Equal,    // 結
        ]
    );
    assert_eq!(
        diff_kind_at(&hunks, true, TreeParaIdx(2)),
        Some(DiffKind::Modified)
    );
    assert_eq!(
        diff_kind_at(&hunks, false, TreeParaIdx(4)),
        Some(DiffKind::Modified)
    );
    assert_eq!(
        diff_kind_at(&hunks, true, TreeParaIdx(4)),
        Some(DiffKind::Modified)
    );
    assert_eq!(
        diff_kind_at(&hunks, false, TreeParaIdx(0)),
        Some(DiffKind::Equal)
    );

    // Mapping: equal offsets and changed anchors.
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(0)),
        TreeParaIdx(0)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(3)),
        TreeParaIdx(3)
    ); // 丙
    assert_eq!(
        map_para_across_diff(&hunks, false, TreeParaIdx(4)),
        TreeParaIdx(4)
    ); // 挿入 -> 丁 slot
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(4)),
        TreeParaIdx(4)
    ); // 丁 -> 挿入 slot
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(5)),
        TreeParaIdx(5)
    ); // 結
    assert_eq!(
        map_para_across_diff(&hunks, false, TreeParaIdx(5)),
        TreeParaIdx(5)
    );

    // Navigation helpers.
    assert_eq!(next_diff_hunk(&hunks, true, TreeParaIdx(0)), Some(1)); // Modified 乙
    assert_eq!(next_diff_hunk(&hunks, true, TreeParaIdx(2)), Some(1)); // at its start
    assert_eq!(next_diff_hunk(&hunks, true, TreeParaIdx(3)), Some(3)); // Modified 丁/挿入
    assert_eq!(next_diff_hunk(&hunks, true, TreeParaIdx(5)), None);
    assert_eq!(prev_diff_hunk(&hunks, true, TreeParaIdx(5)), Some(3));
    assert_eq!(prev_diff_hunk(&hunks, true, TreeParaIdx(2)), None);

    // Pure insertion and pure deletion, isolated by equal anchors.
    let hunks = diff_paragraph_trees(&tree("一\n二\n三"), &tree("一\n二\n挿入\n三"));
    assert_tiles(&hunks, 3, 4);
    assert_eq!(
        kinds(&hunks),
        vec![DiffKind::Equal, DiffKind::Inserted, DiffKind::Equal]
    );
    assert_eq!(
        diff_kind_at(&hunks, false, TreeParaIdx(2)),
        Some(DiffKind::Inserted)
    );
    assert_eq!(
        map_para_across_diff(&hunks, false, TreeParaIdx(2)),
        TreeParaIdx(2)
    ); // insertion anchor
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(2)),
        TreeParaIdx(3)
    ); // 三 after insert

    let hunks = diff_paragraph_trees(&tree("一\n二\n三\n四"), &tree("一\n二\n四"));
    assert_tiles(&hunks, 4, 3);
    assert_eq!(
        kinds(&hunks),
        vec![DiffKind::Equal, DiffKind::Deleted, DiffKind::Equal]
    );
    assert_eq!(
        diff_kind_at(&hunks, true, TreeParaIdx(2)),
        Some(DiffKind::Deleted)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(2)),
        TreeParaIdx(2)
    ); // deletion anchor
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(3)),
        TreeParaIdx(2)
    ); // 四

    // Repeated empty lines (non-unique bodies exercise the LCS fallback).
    let hunks = diff_paragraph_trees(&tree("甲\n\n\n乙"), &tree("甲\n\n乙"));
    assert_tiles(&hunks, 4, 3);
    assert!(kinds(&hunks).contains(&DiffKind::Deleted));
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(3)),
        TreeParaIdx(2)
    ); // 乙

    // Trailing-newline difference: the terminal empty paragraph.
    let hunks = diff_paragraph_trees(&tree("甲\n"), &tree("甲"));
    assert_tiles(&hunks, 2, 1);
    assert_eq!(kinds(&hunks), vec![DiffKind::Equal, DiffKind::Deleted]);
    let hunks = diff_paragraph_trees(&tree("甲"), &tree("甲\n"));
    assert_tiles(&hunks, 1, 2);
    assert_eq!(kinds(&hunks), vec![DiffKind::Equal, DiffKind::Inserted]);

    // Reordered unique paragraphs: patience anchors keep the longest
    // increasing run; the moved paragraph shows as delete+insert.
    let hunks = diff_paragraph_trees(&tree("一\n二\n三\n四"), &tree("一\n三\n二\n四"));
    assert_tiles(&hunks, 4, 4);
    assert!(kinds(&hunks).contains(&DiffKind::Deleted));
    assert!(kinds(&hunks).contains(&DiffKind::Inserted));
}

#[test]
fn inline_diff_handles_cjk_graphemes_and_caps_mega_paragraph() {
    // NFD kana, IVS, ZWJ emoji and flag clusters must never be split:
    // every returned boundary must be a grapheme boundary of its body.
    let left_nfd = "か\u{3099}";
    let left = format!("前{left_nfd}葛\u{E0100}👨\u{200D}👩🇯🇵後");
    let right = format!("前{left_nfd}葛\u{E0100}👨\u{200D}👩🇯🇵X後");
    let (left_ranges, right_ranges) = diff_paragraph_inline(&left, &right);
    assert!(left_ranges.is_empty(), "left ranges {left_ranges:?}");
    assert_eq!(right_ranges.len(), 1);
    let range = &right_ranges[0];
    assert_eq!(&right[range.clone()], "X");
    for (body, ranges) in [(&left, &left_ranges), (&right, &right_ranges)] {
        let boundaries: Vec<usize> = body
            .grapheme_indices(true)
            .map(|(idx, _)| idx)
            .chain([body.len()])
            .collect();
        for range in ranges.iter() {
            assert!(boundaries.contains(&range.start), "start splits cluster");
            assert!(boundaries.contains(&range.end), "end splits cluster");
        }
    }

    // Pure insertion inside a cluster sequence keeps neighbours intact.
    let (l, r) = diff_paragraph_inline("あか\u{3099}う", "あか\u{3099}挿う");
    assert!(l.is_empty());
    assert_eq!(r.len(), 1);
    assert_eq!(&"あか\u{3099}挿う"[r[0].clone()], "挿");

    // Identical bodies: no ranges.
    let (l, r) = diff_paragraph_inline("同じ本文です", "同じ本文です");
    assert!(l.is_empty() && r.is_empty());

    // > MAX_INLINE_DIFF_CLUSTERS remaining clusters: whole remainder,
    // no LCS, and the call returns immediately (no hang).
    let big_left = "あ".repeat(2_000);
    let big_right = format!("{}XXXXX", "い".repeat(2_000));
    let started = Instant::now();
    let (l, r) = diff_paragraph_inline(&big_left, &big_right);
    assert!(started.elapsed() < std::time::Duration::from_millis(200));
    assert_eq!(l, vec![0..big_left.len()]);
    assert_eq!(r, vec![0..big_right.len()]);

    // A mega paragraph whose change is small (common prefix strips the
    // bulk first) still diffs precisely.
    let mut left_mega = "あ".repeat(2_000);
    left_mega.push('終');
    let mut right_mega = "あ".repeat(2_000);
    right_mega.push_str("変終");
    let (l, r) = diff_paragraph_inline(&left_mega, &right_mega);
    assert!(l.is_empty());
    assert_eq!(r.len(), 1);
    assert_eq!(&right_mega[r[0].clone()], "変");
}

#[test]
fn inline_diff_cache_hits_evicts_lru_and_diffs_beyond_old_cluster_cap() {
    use std::cell::Cell;

    let mut cache = InlineDiffCache::new();
    let key = |n: u64| (n, n + 100, 3, n + 200, n + 300, 3);
    let compute_calls = Cell::new(0usize);

    let first = cache.get_or_compute(key(1), || {
        compute_calls.set(compute_calls.get() + 1);
        diff_paragraph_inline("あいう", "あいXう")
    });
    assert_eq!(first, diff_paragraph_inline("あいう", "あいXう"));
    assert_eq!(compute_calls.get(), 1);

    // A hit returns the same ranges without running the closure.
    let hit = cache.get_or_compute(key(1), || {
        compute_calls.set(99);
        (Vec::new(), Vec::new())
    });
    assert_eq!(hit, first);
    assert_eq!(compute_calls.get(), 1);

    // Fill to capacity (key(1) was just touched, so key(2) is LRU),
    // then one more insert must evict key(2) only.
    for n in 2..=super::MAX_INLINE_DIFF_CACHE_ENTRIES as u64 {
        cache.get_or_compute(key(n), || (Vec::new(), Vec::new()));
    }
    assert_eq!(cache.len(), super::MAX_INLINE_DIFF_CACHE_ENTRIES);
    // Touching key(1) makes it most-recently-used again, so the next
    // insert evicts key(2) instead.
    let k1_retouched = Cell::new(false);
    cache.get_or_compute(key(1), || {
        k1_retouched.set(true);
        (Vec::new(), Vec::new())
    });
    assert!(!k1_retouched.get());
    cache.get_or_compute(key(65), || (Vec::new(), Vec::new()));
    assert_eq!(cache.len(), super::MAX_INLINE_DIFF_CACHE_ENTRIES);

    let k1_recomputed = Cell::new(false);
    let k1_hit = cache.get_or_compute(key(1), || {
        k1_recomputed.set(true);
        (Vec::new(), Vec::new())
    });
    assert_eq!(k1_hit, first);
    assert!(!k1_recomputed.get(), "recently touched key(1) must survive");

    let k2_recomputed = Cell::new(false);
    cache.get_or_compute(key(2), || {
        k2_recomputed.set(true);
        (Vec::new(), Vec::new())
    });
    assert!(k2_recomputed.get(), "LRU key(2) must have been evicted");

    cache.clear();
    assert!(cache.is_empty());

    // Two edits separated by 700 unchanged clusters: after
    // prefix/suffix stripping 702 clusters remain, which fell back
    // to whole-paragraph marking under the old 512 cap but stays
    // fine-grained under the 1,024 cap.
    let middle = "あ".repeat(700);
    let left = format!("x{middle}x");
    let right = format!("y{middle}y");
    let (l, r) = diff_paragraph_inline(&left, &right);
    let tail = 1 + middle.len();
    assert_eq!(l, vec![0..1, tail..tail + 1]);
    assert_eq!(r, vec![0..1, tail..tail + 1]);
}

#[test]
fn diff_million_char_scale_performance_sanity() {
    let mut left_paras: Vec<String> = Vec::with_capacity(20_000);
    for i in 0..20_000 {
        left_paras.push(format!(
            "本文{i} {}",
            "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ".repeat(2)
        ));
    }
    let mut right_paras = left_paras.clone();
    right_paras[100] = "本文100 改稿済みの段落です".to_string();
    right_paras.insert(5_000, "挿入された段落".to_string());
    right_paras.remove(10_000); // original 9999 (shifted by the insert)
    right_paras[15_000] = "本文15000 改稿済みの段落です".to_string();
    // Insert+delete above cancel out for later originals. The modify
    // target stays clear of the appended tail so each of the six edits
    // remains its own hunk.
    right_paras[18_000] = "本文18000 改稿済みの段落です".to_string();
    right_paras.push("末尾に追加された段落".to_string());

    let left_text = left_paras.join("\n");
    let right_text = right_paras.join("\n");
    assert!(
        left_text.chars().count() >= 1_000_000,
        "chars={}",
        left_text.chars().count()
    );
    let left = tree(&left_text);
    let right = tree(&right_text);
    assert_eq!(left.para_count(), 20_000);
    assert_eq!(right.para_count(), 20_001);

    let started = Instant::now();
    let hunks = diff_paragraph_trees(&left, &right);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(200),
        "20k-paragraph diff took {elapsed:?}"
    );
    eprintln!("20,000-paragraph diff elapsed: {elapsed:?}");
    assert_tiles(&hunks, 20_000, 20_001);
    let diff_count = hunks.iter().filter(|h| h.kind != DiffKind::Equal).count();
    assert_eq!(diff_count, 6, "hunks: {:?}", kinds(&hunks));

    // Spot mappings across every edit kind.
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(100)),
        TreeParaIdx(100)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(5_000)),
        TreeParaIdx(5_001)
    );
    assert_eq!(
        map_para_across_diff(&hunks, false, TreeParaIdx(5_000)),
        TreeParaIdx(5_000)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(9_999)),
        TreeParaIdx(10_000)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(15_000)),
        TreeParaIdx(15_000)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(18_000)),
        TreeParaIdx(18_000)
    );
    assert_eq!(
        map_para_across_diff(&hunks, true, TreeParaIdx(19_999)),
        TreeParaIdx(19_999)
    );
    assert_eq!(
        map_para_across_diff(&hunks, false, TreeParaIdx(20_000)),
        TreeParaIdx(19_999)
    );
    assert_eq!(
        diff_kind_at(&hunks, true, TreeParaIdx(100)),
        Some(DiffKind::Modified)
    );
    assert_eq!(
        diff_kind_at(&hunks, false, TreeParaIdx(5_000)),
        Some(DiffKind::Inserted)
    );
    assert_eq!(
        diff_kind_at(&hunks, true, TreeParaIdx(9_999)),
        Some(DiffKind::Deleted)
    );
}

#[test]
fn inline_diff_returns_explicit_stats_and_respects_projected_ruby_runs() {
    use crate::writer::inline_text::{InlineProjectionMode, InlineRun, ProjectedParagraph};

    let ((l, r), stats) = diff_paragraph_inline_with_stats("あいう", "あいXう");
    assert!(l.is_empty());
    assert_eq!(r, vec!["あい".len().."あいX".len()]);
    assert_eq!(stats.left_clusters, 3);
    assert_eq!(stats.right_clusters, 4);
    assert_eq!(stats.left_rem, 0);
    assert_eq!(stats.right_rem, 1);
    assert!(!stats.degraded);

    let mut cache = InlineDiffCache::new();
    let cached = cache.get_or_compute_with_stats((1, 2, 3, 4, 5, 6), || {
        let (ranges, s) = diff_paragraph_inline_with_stats("あいう", "あいXう");
        (ranges, Some(s))
    });
    assert_eq!(cached, (l, r));

    // Same visible base text with different Ruby reading -> inline diff highlights base span on both sides.
    let left_raw = "｜漢字《かんじ》後";
    let right_raw = "｜漢字《かな》後";
    fn build_proj<'a>(raw: &'a str, reading: &str) -> ProjectedParagraph<'a> {
        let base_start = "｜".len();
        let base_end = base_start + "漢字".len();
        let ruby_start = base_end + "《".len();
        let ruby_end = ruby_start + reading.len();
        let raw_end = ruby_end + "》".len();
        ProjectedParagraph::from_runs(
            raw,
            InlineProjectionMode::Plain,
            vec![
                InlineRun::Ruby {
                    raw_range: 0..raw_end,
                    base_range: base_start..base_end,
                    ruby_range: ruby_start..ruby_end,
                },
                InlineRun::Plain {
                    raw_range: raw_end..raw.len(),
                },
            ],
        )
    }
    let (lp, rp) = diff_projected_paragraph_inline(
        &build_proj(left_raw, "かんじ"),
        &build_proj(right_raw, "かな"),
    );
    assert_eq!(lp.len(), 1);
    assert_eq!(rp.len(), 1);
    assert_eq!(&left_raw[lp[0].clone()], "漢字");
    assert_eq!(&right_raw[rp[0].clone()], "漢字");

    // Changed character across a Ruby boundary produces separate raw ranges
    // without highlighting the Ruby markup/reading bytes.
    let left_changed = "｜漢《かん》後";
    let right_changed = "｜新《しん》改";
    fn build_single<'a>(raw: &'a str, base: &str, reading: &str) -> ProjectedParagraph<'a> {
        let base_start = "｜".len();
        let base_end = base_start + base.len();
        let ruby_start = base_end + "《".len();
        let ruby_end = ruby_start + reading.len();
        let raw_end = ruby_end + "》".len();
        ProjectedParagraph::from_runs(
            raw,
            InlineProjectionMode::Plain,
            vec![
                InlineRun::Ruby {
                    raw_range: 0..raw_end,
                    base_range: base_start..base_end,
                    ruby_range: ruby_start..ruby_end,
                },
                InlineRun::Plain {
                    raw_range: raw_end..raw.len(),
                },
            ],
        )
    }
    let (lp, rp) = diff_projected_paragraph_inline(
        &build_single(left_changed, "漢", "かん"),
        &build_single(right_changed, "新", "しん"),
    );
    assert_eq!(lp.len(), 2);
    assert_eq!(rp.len(), 2);
    assert_eq!(&left_changed[lp[0].clone()], "漢");
    assert_eq!(&left_changed[lp[1].clone()], "後");
    assert_eq!(&right_changed[rp[0].clone()], "新");
    assert_eq!(&right_changed[rp[1].clone()], "改");

    // Degraded diff (> MAX_INLINE_DIFF_CLUSTERS) still excludes Ruby markup bytes.
    let tail_len = MAX_INLINE_DIFF_CLUSTERS + 10;
    let left_tail: String = std::iter::repeat_n('あ', tail_len).collect();
    let right_tail: String = std::iter::repeat_n('い', tail_len).collect();
    let left_deg = format!("｜漢《かん》{left_tail}");
    let right_deg = format!("｜新《しん》{right_tail}");
    let ((ld, rd), stats) = diff_projected_paragraph_inline_with_stats(
        &build_single(&left_deg, "漢", "かん"),
        &build_single(&right_deg, "新", "しん"),
    );
    assert!(stats.degraded);
    assert_eq!(ld.len(), 2);
    assert_eq!(rd.len(), 2);
    assert_eq!(&left_deg[ld[0].clone()], "漢");
    assert_eq!(&left_deg[ld[1].clone()], left_tail.as_str());
    assert_eq!(&right_deg[rd[0].clone()], "新");
    assert_eq!(&right_deg[rd[1].clone()], right_tail.as_str());
}

#[test]
fn tier2_inline_diff_detects_added_removed_and_changed_ruby() {
    // Added ruby on identical base text.
    let plain = "前漢字後";
    let with_ruby = "前｜漢字《かんじ》後";
    let (l, r) = diff_paragraph_inline(plain, with_ruby);
    assert_eq!(l.len(), 1);
    assert_eq!(r.len(), 1);
    assert_eq!(&plain[l[0].clone()], "漢字");
    assert_eq!(&with_ruby[r[0].clone()], "漢字");

    // Removed ruby on identical base text.
    let (l, r) = diff_paragraph_inline(with_ruby, plain);
    assert_eq!(l.len(), 1);
    assert_eq!(r.len(), 1);
    assert_eq!(&with_ruby[l[0].clone()], "漢字");
    assert_eq!(&plain[r[0].clone()], "漢字");

    // Changed reading on identical base text.
    let other_ruby = "前｜漢字《おと》後";
    let (l, r) = diff_paragraph_inline(with_ruby, other_ruby);
    assert_eq!(l.len(), 1);
    assert_eq!(r.len(), 1);
    assert_eq!(&with_ruby[l[0].clone()], "漢字");
    assert_eq!(&other_ruby[r[0].clone()], "漢字");

    // Unchanged ruby produces empty diff.
    let (l, r) = diff_paragraph_inline(with_ruby, with_ruby);
    assert!(l.is_empty() && r.is_empty());
}
