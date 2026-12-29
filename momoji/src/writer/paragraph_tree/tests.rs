use super::*;
use crate::writer::cjk_rules::measure_text;
use std::borrow::Cow;
use std::ops::Range;

fn heading_of(body: &str) -> u8 {
    detect_heading_level(body)
}

fn assert_tree_matches(tree: &ParagraphTree, reference: &str) {
    assert_eq!(tree.to_string_full(), reference);
    assert_eq!(tree.text_metrics(), measure_text(reference));
    assert_eq!(tree.byte_len(), reference.len());
    assert_eq!(
        tree.para_count(),
        reference.bytes().filter(|&b| b == b'\n').count() + 1,
        "para_count must be LF count + 1: ref={reference:?}"
    );
    // Independently recount headings by splitting on '\n' only.
    let mut headings = 0usize;
    for raw in reference.split_inclusive('\n') {
        let body = raw
            .strip_suffix("\r\n")
            .unwrap_or(raw.strip_suffix('\n').unwrap_or(raw));
        if heading_of(body) > 0 {
            headings += 1;
        }
    }
    if reference.is_empty() || reference.ends_with('\n') {
        // terminal empty paragraph has no heading
    }
    assert_eq!(tree.summary().heading_count, headings, "ref={reference:?}");
    // Per-paragraph hash + body consistency.
    let mut offset = 0usize;
    for idx in 0..tree.para_count() {
        let (start, meta) = tree.paragraph_meta(TreeParaIdx(idx));
        if idx + 1 < tree.para_count() {
            assert!(meta.nl_len >= 1, "non-final para {idx} must end with LF");
        }
        assert_eq!(start, offset, "para {idx}");
        let body = tree.paragraph_body(TreeParaIdx(idx));
        assert_eq!(body.len() + meta.nl_len as usize, meta.byte_len as usize);
        assert_eq!(meta.content_hash, fnv1a64(body.as_bytes()), "para {idx}");
        offset += meta.byte_len as usize;
    }
    assert_eq!(offset, reference.len());
}

#[test]
fn empty_single_trailing_lone_cr_and_crlf_cases() {
    for text in [
        "",
        "a",
        "a\n",
        "a\n\n",
        "\n",
        "\n\n",
        "\r\n",
        "a\r\nb\r\n",
        "a\rb",
        "a\rb\nc\r",
        "\r",
        "# Title\nbody\n## Sub\n####### not heading\n#no-space\n",
        "###### six\n#\n",
    ] {
        let tree = ParagraphTree::from_str(text);
        assert_tree_matches(&tree, text);
    }
    let tree = ParagraphTree::from_str("");
    assert_eq!(tree.para_count(), 1);
    let tree = ParagraphTree::from_str("a\n");
    assert_eq!(tree.para_count(), 2);
    let tree = ParagraphTree::from_str("# T\nx");
    assert_eq!(tree.summary().heading_count, 1);
}

#[test]
fn many_paragraphs_and_oversized_single_paragraph() {
    let mut text = String::new();
    for i in 0..600 {
        text.push_str(&format!("para {i} あいうえお\n"));
    }
    let tree = ParagraphTree::from_str(&text);
    assert_tree_matches(&tree, &text);
    assert!(tree.as_contiguous_str().is_none());

    let big = "あ".repeat(20_000);
    let tree = ParagraphTree::from_str(&big);
    assert_tree_matches(&tree, &big);
    assert_eq!(tree.para_count(), 1);
}

#[test]
fn slice_cow_borrows_within_single_leaf() {
    let tree = ParagraphTree::from_str("あいうえお\nかきくけこ");
    match tree.slice_cow(0.."あい".len()) {
        Cow::Borrowed(s) => assert_eq!(s, "あい"),
        Cow::Owned(_) => panic!("single-leaf slice must borrow"),
    }
    let big = (0..600).map(|i| format!("行{i}\n")).collect::<String>();
    let tree = ParagraphTree::from_str(&big);
    let mut start = big.len() / 2;
    while !big.is_char_boundary(start) {
        start += 1;
    }
    let mut end = start + 3;
    while !big.is_char_boundary(end) {
        end += 1;
    }
    let range = start..end;
    assert_eq!(tree.slice_cow(range.clone()).as_ref(), &big[range]);
}

#[test]
fn scripted_edits_match_reference_string() {
    let mut reference = String::new();
    let dakuten = "\u{3099}";
    let ivs = "\u{E0100}";
    let zwj = "\u{200D}";
    for i in 0..120 {
        match i % 4 {
            0 => reference.push_str(&format!("# 見出し{i}\n")),
            1 => reference.push_str(&format!("本文{i} か{dakuten} 葛{ivs}\r\n")),
            2 => reference.push_str(&format!("孤立CR{i}\r本文\n")),
            _ => reference.push_str(&format!("🇯🇵絵文字{i}👨{zwj}👩\n")),
        }
    }
    let mut tree = ParagraphTree::from_str(&reference);
    assert_tree_matches(&tree, &reference);

    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    let replacements = ["挿入", "\n", "\r\n", "", "X", "🇯🇵", "\r", "段落\n追加\n"];
    for step in 0..220 {
        let boundaries: Vec<usize> = reference
            .char_indices()
            .map(|(i, _)| i)
            .chain([reference.len()])
            .collect();
        let a = boundaries[next() % boundaries.len()];
        let b = boundaries[next() % boundaries.len()];
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let replacement = replacements[step % replacements.len()];
        reference.replace_range(start..end, replacement);
        tree.replace_byte_range(start, end, replacement);
        assert_tree_matches(&tree, &reference);
        // Slice from a leaf-local range must equal the reference slice.
        if !reference.is_empty() {
            let boundaries: Vec<usize> = reference
                .char_indices()
                .map(|(i, _)| i)
                .chain([reference.len()])
                .collect();
            let s = boundaries[next() % boundaries.len()];
            let e = boundaries[next() % boundaries.len()];
            let (s, e) = if s <= e { (s, e) } else { (e, s) };
            assert_eq!(
                tree.slice_cow(s..e).as_ref(),
                &reference[s..e],
                "step {step}"
            );
        }
    }
}

#[test]
fn targeted_boundary_edits() {
    let cases: &[(&str, usize, usize, &str)] = &[
        ("a\r\nb", 2, 2, "X"),  // between \r and \n
        ("a\r\nb", 2, 3, ""),   // delete \n after \r
        ("a\r\nb", 1, 2, ""),   // delete \r
        ("a\rb", 2, 2, "\n"),   // lone \r + inserted \n
        ("ab", 1, 1, "\r\n"),   // insert crlf mid-paragraph
        ("a\nb", 0, 2, ""),     // delete first paragraph incl \n
        ("a\nb", 2, 2, "c\n"),  // insert at second paragraph start
        ("a\n", 2, 2, "b"),     // append after trailing newline
        ("a\nb\n", 0, 4, ""),   // delete everything
        ("", 0, 0, "x\r\ny"),   // insert into empty doc
        ("x\r\ny", 0, 4, "\n"), // replace all with single newline
    ];
    for &(initial, start, end, replacement) in cases {
        let mut reference = initial.to_string();
        let mut tree = ParagraphTree::from_str(initial);
        reference.replace_range(start..end, replacement);
        tree.replace_byte_range(start, end, replacement);
        assert_tree_matches(&tree, &reference);
    }
}

#[test]
fn leaf_start_middle_end_and_cross_leaf_edits_match_reference() {
    fn apply(
        tree: &mut ParagraphTree,
        reference: &mut String,
        first_para: usize,
        last_para: usize,
        replacement: &str,
    ) {
        let (start, _) = tree.paragraph_meta(TreeParaIdx(first_para));
        let (last_start, last_meta) = tree.paragraph_meta(TreeParaIdx(last_para));
        let end = last_start + last_meta.byte_len as usize;
        reference.replace_range(start..end, replacement);
        tree.replace_byte_range(start, end, replacement);
        assert_tree_matches(tree, reference);
    }

    // 200 lines + the terminal empty paragraph: spans multiple leaves
    // (64 paras/leaf) and multiple internal nodes.
    let mut reference: String = (0..200).map(|i| format!("行{i}\n")).collect();
    let mut tree = ParagraphTree::from_str(&reference);
    assert_tree_matches(&tree, &reference);
    assert!(tree.as_contiguous_str().is_none());

    // Leaf-start replacement (first paragraph, grows by one paragraph).
    apply(&mut tree, &mut reference, 0, 0, "先頭置換\n追加行\n");
    // Middle replacement inside a later leaf.
    apply(&mut tree, &mut reference, 100, 100, "中央置換\n");
    // Last content paragraph replacement (drops its trailing newline).
    let last_content = tree.para_count() - 2;
    apply(
        &mut tree,
        &mut reference,
        last_content,
        last_content,
        "末尾置換",
    );
    // Cross-leaf deletion spanning several leaves.
    apply(&mut tree, &mut reference, 60, 130, "");
    // Delete almost everything: the surviving head/tail fragments sit
    // in formerly separate leaves and must coalesce correctly.
    let total = tree.para_count();
    apply(&mut tree, &mut reference, 5, total - 6, "");
    assert_eq!(tree.para_count(), 10);
    // Leaf-end append after the merge.
    let last = tree.para_count() - 1;
    apply(&mut tree, &mut reference, last, last, "終");
}

#[test]
fn long_document_from_str_roundtrip_ten_thousand_paragraphs() {
    let mut text = String::new();
    for i in 0..10_000 {
        text.push_str(&format!("段落{i} 本文です\n"));
    }
    let tree = ParagraphTree::from_str(&text);
    assert_eq!(tree.para_count(), 10_001);
    assert!(tree.as_contiguous_str().is_none());
    assert_tree_matches(&tree, &text);
}

#[test]
fn editing_second_last_line_of_lf_terminated_doc_keeps_two_paragraphs() {
    // Regression: the terminal empty paragraph shares its byte-end with
    // the previous paragraph; document-end detection must key off the
    // paragraph index, or every keystroke synthesizes another empty para.
    let mut tree = ParagraphTree::from_str("a\n");
    let mut reference = String::from("a\n");
    for _ in 0..5 {
        tree.replace_byte_range(0, 0, "x");
        reference.insert(0, 'x');
        assert_eq!(tree.para_count(), 2);
        assert_tree_matches(&tree, &reference);
    }
    tree.replace_byte_range(5, 6, "b"); // rewrite the 'a' itself
    reference.replace_range(5..6, "b");
    assert_eq!(tree.para_count(), 2);
    assert_tree_matches(&tree, &reference);
}

#[test]
fn leaf_containing_at_eof_in_tall_tree_reports_last_leaf_start() {
    let text = (0..3_000).map(|i| format!("行{i}\n")).collect::<String>();
    let tree = ParagraphTree::from_str(&text);
    // Height >= 3: root -> internal -> leaf (more than 32 leaves).
    let TreeNode::Internal(root) = &*tree.root else {
        panic!("expected internal root");
    };
    assert!(matches!(&*root.children[0], TreeNode::Internal(_)));
    let (leaf_start, leaf_text) = tree.leaf_containing(tree.byte_len());
    assert_eq!(leaf_start + leaf_text.len(), tree.byte_len());
    assert_tree_matches(&tree, &text);
}

#[test]
fn replace_byte_range_snaps_mid_char_offsets_without_duplicating() {
    let mut tree = ParagraphTree::from_str("あいう");
    // Both offsets land inside 'あ' (bytes 0..3) and floor to 0.
    tree.replace_byte_range(1, 2, "X");
    assert_tree_matches(&tree, "Xあいう");
}

#[test]
fn snapshot_is_cow_isolated_and_streams() {
    let mut tree = ParagraphTree::from_str("第一段\n第二段\r\n第三段");
    let snap = tree.snapshot();
    tree.replace_byte_range(0, 3, "置換");
    assert_eq!(tree.to_string_full(), "置換一段\n第二段\r\n第三段");
    let mut bytes = Vec::new();
    snap.write_to(&mut bytes).unwrap();
    assert_eq!(bytes, "第一段\n第二段\r\n第三段".as_bytes());
    assert_eq!(snap.byte_len(), "第一段\n第二段\r\n第三段".len());
    let joined: String = snap.chunks().collect();
    assert_eq!(joined, "第一段\n第二段\r\n第三段");

    let big = (0..500).map(|i| format!("行{i}\n")).collect::<String>();
    let mut tree = ParagraphTree::from_str(&big);
    let snap = tree.snapshot();
    tree.replace_byte_range(0, 0, "先頭\n");
    tree.replace_byte_range(tree.byte_len(), tree.byte_len(), "末尾");
    let mut bytes = Vec::new();
    snap.write_to(&mut bytes).unwrap();
    assert_eq!(bytes, big.as_bytes());
}

#[test]
fn first_title_preview_skips_blank_leading_paragraphs() {
    let tree = ParagraphTree::from_str("\n\n  # 初めの題\n本文");
    assert_eq!(tree.snapshot().first_title_preview("doc.txt"), "初めの題");
    let tree = ParagraphTree::from_str("");
    assert_eq!(tree.snapshot().first_title_preview("doc.txt"), "doc");
    let tree = ParagraphTree::from_str("   \n\t\n二行目タイトルです");
    assert_eq!(
        tree.snapshot().first_title_preview("doc.md"),
        "二行目タイトルです"
    );
    let ruby_tree = ParagraphTree::from_str("# ｜章題《しょうだい》\n本文");
    assert_eq!(ruby_tree.snapshot().first_title_preview("doc.md"), "章題");
    assert_eq!(ruby_tree.collect_outline()[0].title, "章題");
}

#[test]
fn paragraph_tree_metrics_config_plain_mode_and_custom_cols_preserve_doc_hash() {
    use crate::writer::cjk_rules::{TextMetricsConfig, TYPESET_PROFILE_ZH_TW};
    use crate::writer::inline_text::InlineProjectionMode;

    let sample = format!("# ｜甲《乙》\n{}\n", "あ".repeat(22));
    let mut tree = ParagraphTree::from_str(&sample);
    let ja_hash = tree.doc_hash();
    let ja_metrics = tree.text_metrics();
    assert_eq!(ja_metrics.genko_lines, 3);
    assert_eq!(ja_metrics.genko_cells, 60);
    assert_eq!(tree.snapshot().first_title_preview("doc.md"), "甲");
    assert_eq!(tree.collect_outline()[0].title, "甲");

    // Plain mode keeps Ruby-like punctuation literally without changing DocHash.
    assert!(tree.set_metrics_config(TYPESET_PROFILE_ZH_TW.metrics_config()));
    assert_eq!(tree.doc_hash(), ja_hash);
    assert_eq!(tree.snapshot().first_title_preview("doc.md"), "｜甲《乙》");
    assert_eq!(tree.collect_outline()[0].title, "｜甲《乙》");
    assert_eq!(
        tree.text_metrics().visible_grapheme_count,
        "# ｜甲《乙》".chars().count() + 22
    );

    // Custom genko_cols = 25 fits the 22-char line on 1 row / 25 cells.
    let custom = TextMetricsConfig {
        projection_mode: InlineProjectionMode::Plain,
        genko_cols: 25,
    };
    let direct = ParagraphTree::from_str_with_metrics(&sample, custom);
    assert!(tree.set_metrics_config(custom));
    assert!(!tree.set_metrics_config(custom));
    assert_eq!(tree.doc_hash(), ja_hash);
    assert_eq!(tree.text_metrics(), direct.text_metrics());
    assert_eq!(tree.text_metrics().genko_lines, 2);
    assert_eq!(tree.text_metrics().genko_cells, 50);
    assert_eq!(tree.collect_outline()[0].section_genko_cells, 50);
}

#[test]
fn snapshot_is_send_and_sync_for_background_worker() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DocumentSnapshot>();
    assert_send_sync::<ParagraphTree>();
}

#[test]
fn summary_range_paras_matches_measure_text_of_slice() {
    // Multi-leaf / multi-level tree (3,000 paragraphs).
    let mut text = String::new();
    for i in 0..3_000 {
        match i % 7 {
            0 => text.push_str(&format!("# 章{i}\n")),
            1 => text.push_str(&format!("本文{i} あいうえお\r\n")),
            2 => text.push_str(&format!("孤立CR{i}\r本文\n")),
            _ => text.push_str(&format!("行{i}\n")),
        }
    }
    // Leave the document unterminated (no trailing '\n').
    text.pop();
    let tree = ParagraphTree::from_str(&text);
    assert!(tree.as_contiguous_str().is_none());
    let total = tree.para_count();

    let slice_metrics = |range: Range<usize>| -> crate::writer::cjk_rules::TextMetrics {
        let start = if range.start == 0 {
            0
        } else {
            tree.paragraph_meta(TreeParaIdx(range.start)).0
        };
        let end = if range.end >= total {
            tree.byte_len()
        } else {
            tree.paragraph_meta(TreeParaIdx(range.end)).0
        };
        measure_text(&text[start..end])
    };

    for range in [
        0..total,
        0..1,
        0..2,
        1..2,
        5..5,
        63..65,
        64..128,
        100..2_900,
        total - 1..total,
        total - 10..total,
        2_999..3_000,
        0..0,
    ] {
        let summary = tree.summary_range_paras(TreeParaIdx(range.start)..TreeParaIdx(range.end));
        let expected = slice_metrics(range.clone());
        assert_eq!(summary.bytes, expected.utf8_bytes, "bytes {range:?}");
        assert_eq!(
            summary.grapheme_count, expected.grapheme_count,
            "graphemes {range:?}"
        );
        assert_eq!(
            summary.visible_grapheme_count, expected.visible_grapheme_count,
            "visible {range:?}"
        );
        assert_eq!(
            summary.genko_cells, expected.genko_cells,
            "genko cells {range:?}"
        );
        assert_eq!(
            summary.genko_lines, expected.genko_lines,
            "genko lines {range:?}"
        );
        assert_eq!(
            summary.para_count,
            range.end - range.start,
            "paras {range:?}"
        );
    }

    // Out-of-range clamping.
    assert_eq!(
        tree.summary_range_paras(TreeParaIdx(0)..TreeParaIdx(usize::MAX)),
        tree.summary_range_paras(TreeParaIdx(0)..TreeParaIdx(total))
    );
    assert_eq!(
        tree.summary_range_paras(TreeParaIdx(total + 5)..TreeParaIdx(total + 9)),
        TreeSummary::default()
    );

    // The same ranges on a '\n'-terminated document (terminal empty
    // paragraph included) must agree as well.
    let text2 = format!("{text}\n");
    let tree2 = ParagraphTree::from_str(&text2);
    let total2 = tree2.para_count();
    for range in [0..total2, total2 - 2..total2, 10..11] {
        let summary = tree2.summary_range_paras(TreeParaIdx(range.start)..TreeParaIdx(range.end));
        let start = if range.start == 0 {
            0
        } else {
            tree2.paragraph_meta(TreeParaIdx(range.start)).0
        };
        let end = if range.end >= total2 {
            tree2.byte_len()
        } else {
            tree2.paragraph_meta(TreeParaIdx(range.end)).0
        };
        let expected = measure_text(&text2[start..end]);
        assert_eq!(summary.genko_cells, expected.genko_cells, "term {range:?}");
        assert_eq!(
            summary.visible_grapheme_count, expected.visible_grapheme_count,
            "term visible {range:?}"
        );
        assert_eq!(summary.bytes, expected.utf8_bytes, "term bytes {range:?}");
    }
}

#[test]
fn collect_outline_nested_sections_titles_and_stats() {
    let text = "前置き本文\n\
                    # 第一章\n\
                    本文一\n\
                    ## 1-1\n\
                    本文1-1\n\
                    ## 1-2\n\
                    本文1-2\n\
                    # 第二章\n\
                    本文二\n\
                    ### 3-1 深い見出し\n\
                    ## 2-1\n\
                    本文2-1";
    let tree = ParagraphTree::from_str(text);
    let outline = tree.collect_outline();
    let got: Vec<(TreeParaIdx, u8, &str, TreeParaIdx)> = outline
        .iter()
        .map(|e| (e.para_idx, e.level, e.title.as_str(), e.section_end_para))
        .collect();
    assert_eq!(
        got,
        vec![
            (TreeParaIdx(1), 1, "第一章", TreeParaIdx(7)),
            (TreeParaIdx(3), 2, "1-1", TreeParaIdx(5)),
            (TreeParaIdx(5), 2, "1-2", TreeParaIdx(7)),
            (TreeParaIdx(7), 1, "第二章", TreeParaIdx(12)),
            (TreeParaIdx(9), 3, "3-1 深い見出し", TreeParaIdx(10)),
            (TreeParaIdx(10), 2, "2-1", TreeParaIdx(12)),
        ]
    );
    // start_byte bridges to the actual heading paragraph.
    for entry in &outline {
        assert_eq!(entry.start_byte, tree.paragraph_meta(entry.para_idx).0);
        let body = tree.paragraph_body(entry.para_idx);
        assert_eq!(detect_heading_level(body), entry.level);
    }
    // Section stats equal measure_text of the section slice.
    for entry in &outline {
        let start = entry.start_byte;
        let end = if entry.section_end_para.get() >= tree.para_count() {
            tree.byte_len()
        } else {
            tree.paragraph_meta(entry.section_end_para).0
        };
        let m = measure_text(&text[start..end]);
        assert_eq!(entry.section_chars, m.visible_grapheme_count, "{entry:?}");
        assert_eq!(entry.section_genko_cells, m.genko_cells, "{entry:?}");
    }

    // Bare headings stay empty in `writer`; display layers apply the localized untitled label.
    let tree = ParagraphTree::from_str("#\n## \n###\u{3000}表題\n####\tタイトル\n");
    let outline = tree.collect_outline();
    let titles: Vec<&str> = outline.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, vec!["", "", "表題", "タイトル"]);

    // No headings at all.
    assert!(ParagraphTree::from_str("本文のみ\n第二行")
        .collect_outline()
        .is_empty());
    assert!(ParagraphTree::from_str("").collect_outline().is_empty());
    // '#'-glued and 7-hash lines are not headings.
    assert!(ParagraphTree::from_str("#空白なし\n####### 深い\n本文")
        .collect_outline()
        .is_empty());
}

#[test]
fn collect_outline_titles_use_independent_64_char_limit() {
    // Outline titles must not share the 15-char draft-preview cap;
    // titles up to OUTLINE_TITLE_MAX_CHARS survive intact for wide
    // panels.
    let medium = "あ".repeat(40);
    let long = "い".repeat(80);
    let text = format!("# {medium}\n本文\n# {long}\n本文");
    let tree = ParagraphTree::from_str(&text);
    let outline = tree.collect_outline();
    assert_eq!(outline.len(), 2);
    assert_eq!(outline[0].title, medium);
    assert_eq!(outline[0].title.chars().count(), 40);
    assert_eq!(outline[1].title.chars().count(), OUTLINE_TITLE_MAX_CHARS);
    assert!(outline[1].title.ends_with('…'));
    assert_eq!(
        outline[1]
            .title
            .chars()
            .take(OUTLINE_TITLE_MAX_CHARS - 1)
            .collect::<String>(),
        "い".repeat(OUTLINE_TITLE_MAX_CHARS - 1)
    );
    // The draft-preview truncation keeps its own 15-char limit.
    assert_eq!(truncate_title(&medium).chars().count(), TITLE_MAX_CHARS);
}

#[test]
fn collect_outline_million_char_document_is_fast() {
    use std::time::Instant;
    // ~1M characters, 20,000 paragraphs, ~80 headings.
    let mut text = String::new();
    let mut headings = 0usize;
    for i in 0..20_000 {
        if i % 250 == 0 {
            text.push_str(&format!("# 第{i}章\n"));
            headings += 1;
        } else {
            text.push_str(&format!(
                "本文{i} {}\n",
                "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ".repeat(2)
            ));
        }
    }
    assert!(
        text.chars().count() >= 900_000,
        "chars={}",
        text.chars().count()
    );
    let tree = ParagraphTree::from_str(&text);
    let started = Instant::now();
    let outline = tree.collect_outline();
    let elapsed = started.elapsed();
    assert_eq!(outline.len(), headings);
    assert_eq!(outline.len(), 80);
    // Pruned traversal must stay far below any full-document scan.
    assert!(
        elapsed < std::time::Duration::from_millis(200),
        "collect_outline took {elapsed:?}"
    );
    assert_eq!(outline[0].para_idx, TreeParaIdx(0));
    assert_eq!(outline[1].para_idx, TreeParaIdx(250));
    assert_eq!(outline[79].section_end_para, TreeParaIdx(tree.para_count()));
}

struct ChunkedReader<'a> {
    data: &'a [u8],
    chunk: usize,
    pos: usize,
}

impl io::Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = &self.data[self.pos..];
        let n = remaining.len().min(self.chunk).min(buf.len());
        buf[..n].copy_from_slice(&remaining[..n]);
        self.pos += n;
        Ok(n)
    }
}

#[test]
fn from_reader_normalized_matches_from_str_for_tiny_chunks() {
    use crate::writer::drafts::normalize_line_endings;

    let mut many = String::new();
    for i in 0..200 {
        match i % 4 {
            0 => many.push_str(&format!("# 見出し{i}\r\n")),
            1 => many.push_str(&format!("本文{i} か\u{3099} 葛\u{E0100}\n")),
            2 => many.push_str(&format!("孤立CR{i}\r本文{i}\r")),
            _ => many.push_str(&format!("行{i} 👨\u{200D}👩\n")),
        }
    }
    let cases: Vec<String> = vec![
        String::new(),
        "a".to_string(),
        "a\n".to_string(),
        "\n".to_string(),
        "\n\n".to_string(),
        "a\r\nb\r\n".to_string(),
        "a\rb\nc\r".to_string(),
        "\r".to_string(),
        "\r\n\r\n".to_string(),
        "葛\u{E0100}か\u{3099}🇯🇵\r\n次\u{3099}\r三\n".to_string(),
        "# 題\n本文".to_string(),
        many,
    ];
    for raw in &cases {
        let normalized = normalize_line_endings(raw).into_owned();
        let expected = ParagraphTree::from_str(&normalized);
        for chunk in [1usize, 2, 3, 7] {
            let reader = ChunkedReader {
                data: raw.as_bytes(),
                chunk,
                pos: 0,
            };
            let tree = ParagraphTree::from_reader_normalized(reader)
                .unwrap_or_else(|err| panic!("chunk={chunk} raw={raw:?}: {err}"));
            assert_eq!(
                tree.to_string_full(),
                normalized,
                "chunk={chunk} raw={raw:?}"
            );
            assert_eq!(
                tree.summary(),
                expected.summary(),
                "chunk={chunk} raw={raw:?}"
            );
            assert_eq!(tree.para_count(), expected.para_count());
            assert_eq!(tree.byte_len(), expected.byte_len());
            for idx in 0..expected.para_count() {
                assert_eq!(
                    tree.paragraph_meta(TreeParaIdx(idx)),
                    expected.paragraph_meta(TreeParaIdx(idx)),
                    "chunk={chunk} raw={raw:?} para={idx}"
                );
                assert_eq!(
                    tree.paragraph_body(TreeParaIdx(idx)),
                    expected.paragraph_body(TreeParaIdx(idx))
                );
            }
        }
    }
}

#[test]
fn from_reader_normalized_large_japanese_text_matches_from_str() {
    use crate::writer::drafts::normalize_line_endings;

    // >150 KiB of 3-byte UTF-8 with every line-ending style mixed in;
    // the default 64 KiB stream buffer must carry sequences split
    // across chunk boundaries without a per-chunk temporary copy.
    let mut raw = String::new();
    for i in 0..5 {
        raw.push_str(&"あ".repeat(10_000));
        match i % 3 {
            0 => raw.push_str("\r\n"),
            1 => raw.push('\r'),
            _ => raw.push('\n'),
        }
    }
    raw.push_str(&"あ".repeat(1_234));
    assert!(raw.len() > 150 * 1024);

    let normalized = normalize_line_endings(&raw).into_owned();
    let expected = ParagraphTree::from_str(&normalized);
    let tree = ParagraphTree::from_reader_normalized(io::Cursor::new(raw.as_bytes())).unwrap();
    assert_eq!(tree.to_string_full(), normalized);
    assert_eq!(tree.summary(), expected.summary());
    assert_eq!(tree.doc_hash(), expected.doc_hash());
    let (stream_len, stream_hash) =
        hash_normalized_reader(io::Cursor::new(raw.as_bytes())).unwrap();
    assert_eq!(stream_len as usize, normalized.len());
    assert_eq!(stream_hash, expected.doc_hash());
}

#[test]
fn from_reader_normalized_rejects_invalid_and_truncated_utf8() {
    let invalid_cases: Vec<Vec<u8>> = vec![
        vec![0xFF],
        b"a\xFFb".to_vec(),
        vec![0xE3, 0x81],       // truncated 'あ' at EOF
        vec![0xE3, 0x81, 0x41], // invalid continuation byte
        "あ".as_bytes()[..2].to_vec(),
    ];
    for data in &invalid_cases {
        for chunk in [1usize, 2, 3, 7] {
            let reader = ChunkedReader {
                data,
                chunk,
                pos: 0,
            };
            let err =
                ParagraphTree::from_reader_normalized(reader).expect_err("invalid UTF-8 must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "data={data:?}");
        }
    }
    // A valid prefix ending mid-sequence is truncated, not valid.
    let mut truncated = "あい".as_bytes().to_vec();
    truncated.truncate(4);
    let err = ParagraphTree::from_reader_normalized(io::Cursor::new(truncated))
        .expect_err("truncated trailing sequence must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn doc_hash_is_invariant_to_tree_structure_and_matches_streaming_reader() {
    use crate::writer::drafts::normalize_line_endings;

    let mut raw = String::new();
    for i in 0..120 {
        match i % 3 {
            0 => raw.push_str(&format!("# 見出し{i}\r\n")),
            1 => raw.push_str(&format!("本文{i} か\u{3099} 葛\u{E0100}\n")),
            _ => raw.push_str(&format!("孤立CR{i}\r行{i}\r\n")),
        }
    }
    raw.push_str("末尾の段落です");
    let normalized = normalize_line_endings(&raw).into_owned();
    let from_str = ParagraphTree::from_str(&normalized);
    let from_reader =
        ParagraphTree::from_reader_normalized(io::Cursor::new(raw.as_bytes())).unwrap();
    let (stream_len, stream_hash) =
        hash_normalized_reader(io::Cursor::new(raw.as_bytes())).unwrap();
    assert_eq!(from_reader.to_string_full(), normalized);
    assert_eq!(from_reader.doc_hash(), from_str.doc_hash());
    assert_eq!(stream_len, normalized.len() as u64);
    assert_eq!(stream_hash, from_str.doc_hash());
    assert_eq!(stream_hash, from_reader.doc_hash());
    for chunk in [1usize, 3, 7] {
        let reader = ChunkedReader {
            data: raw.as_bytes(),
            chunk,
            pos: 0,
        };
        let tree = ParagraphTree::from_reader_normalized(reader).unwrap();
        assert_eq!(tree.doc_hash(), from_str.doc_hash(), "chunk={chunk}");
    }

    // Built by sequential appends (repeated leaf splits/merges
    // along the way) must land on the identical hash.
    let mut built = ParagraphTree::from_str("");
    for segment in normalized.split_inclusive('\n') {
        let at = built.byte_len();
        built.replace_byte_range(at, at, segment);
    }
    assert_eq!(built.to_string_full(), normalized);
    assert_eq!(built.doc_hash(), from_str.doc_hash());

    // Net-zero edits (insert then delete, replace with same text)
    // restore the hash exactly.
    let mut edited = from_str.clone();
    edited.replace_byte_range(0, 0, "X");
    edited.replace_byte_range(0, 1, "");
    assert_eq!(edited.to_string_full(), normalized);
    assert_eq!(edited.doc_hash(), from_str.doc_hash());

    // Any one-character or newline change flips the 128-bit hash.
    let mut changed = from_str.clone();
    let first_len = normalized.chars().next().unwrap().len_utf8();
    changed.replace_byte_range(0, first_len, "違");
    assert_ne!(changed.doc_hash(), from_str.doc_hash());
    let nl_pos = normalized.find('\n').unwrap();
    let mut changed_nl = from_str.clone();
    changed_nl.replace_byte_range(nl_pos, nl_pos, "\n");
    assert_ne!(changed_nl.doc_hash(), from_str.doc_hash());
    // Empty document hashes to the identity.
    assert_eq!(ParagraphTree::from_str("").doc_hash(), DocHash::default());
    assert_eq!(
        hash_normalized_reader(io::Cursor::new(&[] as &[u8]))
            .unwrap()
            .1,
        DocHash::default()
    );
}

#[test]
fn snapshot_diff_handles_single_edit_multi_site_edit_utf8_boundaries_and_tree_growth() {
    fn apply_ops(text: &str, ops: &[ByteReplaceOp]) -> String {
        let mut result = text.to_string();
        for op in ops {
            let inserted = std::str::from_utf8(&op.inserted).unwrap();
            let start = op.start_byte as usize;
            result.replace_range(start..start + op.old_len as usize, inserted);
        }
        result
    }
    fn assert_applies(old_text: &str, new_tree: &ParagraphTree, ops: &[ByteReplaceOp]) {
        let applied = apply_ops(old_text, ops);
        assert_eq!(applied, new_tree.to_string_full());
        assert_eq!(
            ParagraphTree::from_str(&applied).doc_hash(),
            new_tree.doc_hash()
        );
        for op in ops {
            assert!(std::str::from_utf8(&op.inserted).is_ok());
        }
    }

    // Single edit sharing a two-byte UTF-8 prefix: あ (E3 81 82)
    // -> い (E3 81 84) must retreat to the char boundary, never
    // cut the character in half.
    let old_text = "あいうえお\nかきくけこ\n";
    let old_tree = ParagraphTree::from_str(old_text);
    let mut new_tree = old_tree.clone();
    new_tree.replace_byte_range(0, "あ".len(), "い");
    let diff = old_tree.snapshot().diff_to(&new_tree.snapshot(), 1 << 20);
    let SnapshotDiff::Ops(ops) = &diff else {
        panic!("expected Ops, got {diff:?}");
    };
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].start_byte, 0);
    assert_eq!(ops[0].old_len, "あ".len() as u64);
    assert_eq!(ops[0].inserted, "い".as_bytes());
    assert_applies(old_text, &new_tree, ops);

    // Zero inserted-byte budget immediately yields TooLarge.
    assert_eq!(
        old_tree.snapshot().diff_to(&new_tree.snapshot(), 0),
        SnapshotDiff::TooLarge
    );

    // Multi-site edit across a large multi-leaf document: exactly
    // two tiny ops (first + last paragraph), not a full copy.
    let big_text: String = (0..240).map(|i| format!("第{i}段落です\n")).collect();
    let old_tree = ParagraphTree::from_str(&big_text);
    let mut new_tree = old_tree.clone();
    let char_len = "第".len();
    new_tree.replace_byte_range(0, char_len, "始");
    let last_content_para = TreeParaIdx(new_tree.para_count() - 2);
    let (last_start, _) = new_tree.paragraph_meta(last_content_para);
    new_tree.replace_byte_range(last_start, last_start + char_len, "終");
    let diff = old_tree.snapshot().diff_to(&new_tree.snapshot(), 1 << 20);
    let SnapshotDiff::Ops(ops) = &diff else {
        panic!("expected Ops, got {diff:?}");
    };
    assert_eq!(ops.len(), 2, "ops={ops:?}");
    assert!(ops.iter().all(|op| op.inserted.len() == char_len));
    assert_applies(&big_text, &new_tree, ops);

    // Growth: appending hundreds of paragraphs raises tree height.
    let small_text = "一行目\n二行目\n";
    let old_tree = ParagraphTree::from_str(small_text);
    let mut new_tree = old_tree.clone();
    let appended: String = (0..500).map(|i| format!("追加{i}行です\n")).collect();
    let at = new_tree.byte_len();
    new_tree.replace_byte_range(at, at, &appended);
    let diff = old_tree.snapshot().diff_to(&new_tree.snapshot(), 1 << 22);
    let SnapshotDiff::Ops(ops) = &diff else {
        panic!("expected Ops, got {diff:?}");
    };
    assert_applies(small_text, &new_tree, ops);

    // Shrinkage: deleting a middle span merges leaves back down.
    let old_tree = ParagraphTree::from_str(&big_text);
    let mut new_tree = old_tree.clone();
    let (del_start, _) = new_tree.paragraph_meta(TreeParaIdx(60));
    let (del_end, _) = new_tree.paragraph_meta(TreeParaIdx(180));
    new_tree.replace_byte_range(del_start, del_end, "");
    let diff = old_tree.snapshot().diff_to(&new_tree.snapshot(), 1 << 20);
    let SnapshotDiff::Ops(ops) = &diff else {
        panic!("expected Ops, got {diff:?}");
    };
    assert_applies(&big_text, &new_tree, ops);

    // Undo back to the original content (fresh Arc nodes, same
    // text) diffs as Identical.
    let mut undone = old_tree.clone();
    undone.replace_byte_range(0, 0, "X");
    undone.replace_byte_range(0, 1, "");
    assert_eq!(undone.to_string_full(), big_text);
    assert_eq!(
        old_tree.snapshot().diff_to(&undone.snapshot(), 1 << 20),
        SnapshotDiff::Identical
    );
    // Same-Arc snapshots are trivially identical.
    let snap = old_tree.snapshot();
    assert_eq!(snap.diff_to(&snap, 0), SnapshotDiff::Identical);
}

#[test]
fn delete_all_shrinks_back_to_single_leaf() {
    let mut text = String::new();
    for i in 0..500 {
        text.push_str(&format!("行{i}\n"));
    }
    let mut tree = ParagraphTree::from_str(&text);
    assert!(tree.as_contiguous_str().is_none());
    let len = tree.byte_len();
    tree.replace_byte_range(0, len, "");
    assert_eq!(tree.byte_len(), 0);
    assert_eq!(tree.para_count(), 1);
    assert_eq!(tree.as_contiguous_str(), Some(""));
}

use super::stream::NormalizedUtf8Stream;
use std::io::Read as _;

#[test]
fn normalized_stream_tiny_buffers_match_reads_and_paragraphs() {
    let cases: [(&[u8], &str); 6] = [
        (b"", ""),
        (b"\r\n", "\n"),
        ("a\r\nbe\r\u{301}c\r".as_bytes(), "a\nbe\n\u{301}c\n"),
        (
            "\u{65e5}\u{672c}\u{8a9e}\r\n\u{1f600}\r\n".as_bytes(),
            "\u{65e5}\u{672c}\u{8a9e}\n\u{1f600}\n",
        ),
        (
            "x\u{1f600}y\r\n\u{1f600}\r".as_bytes(),
            "x\u{1f600}y\n\u{1f600}\n",
        ),
        (b"no newline at all", "no newline at all"),
    ];
    for (raw, expected) in cases {
        for cap in [1usize, 2, 3] {
            let mut stream =
                NormalizedUtf8Stream::with_buf_capacity(io::Cursor::new(raw.to_vec()), cap);
            let mut out = Vec::new();
            stream.read_to_end(&mut out).unwrap();
            assert_eq!(out, expected.as_bytes(), "cap={cap} raw={raw:?}");
        }
        let mut paras: Vec<(String, u8)> = Vec::new();
        stream_normalized_paragraphs(io::Cursor::new(raw.to_vec()), |para, nl_len| {
            paras.push((para.to_string(), nl_len));
            Ok(())
        })
        .unwrap();
        let joined: String = paras.iter().map(|(para, _)| para.as_str()).collect();
        assert_eq!(joined, expected, "raw={raw:?}");
        assert_eq!(paras.last().map(|(_, nl)| *nl), Some(0), "raw={raw:?}");
    }
}
