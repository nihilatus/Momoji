use super::super::*;
use super::{move_cursor_horizontal, move_cursor_vertical_rl, valid_cursor_stops};
use crate::writer::cjk_rules::{
    grapheme_boundaries, next_cluster_end, TypesetPolicy, DEFAULT_TYPESET_POLICY,
};
use std::borrow::Cow;

fn reference_valid_cursor_stops(content: &str) -> Vec<usize> {
    let mut stops = Vec::with_capacity(content.chars().count() + 1);
    let mut pos = 0usize;
    stops.push(0);
    while pos < content.len() {
        let next = next_cluster_end(content, pos);
        stops.push(next);
        pos = next;
    }
    stops
}

// Reference whole-text placements are expanded test-side from
// the shared paragraph core (the same core `place_vertical` /
// `place_horizontal` adapt), so this checks the per-byte stop
// expansion rather than re-deriving the kinsoku algorithm.
fn reference_place_vertical(content: &str, rows_per_col: usize) -> VerticalPlacement {
    let layout =
        place_vertical_paragraph_with_policy(content, rows_per_col, &DEFAULT_TYPESET_POLICY);
    let total_cols = layout.visual_units as usize;
    let ParagraphPlaced::Vertical { placed, stops, .. } = layout.data else {
        unreachable!("vertical paragraph core produces vertical placement")
    };
    let len = content.len();
    let mut stop_cols = vec![0usize; len + 1];
    let mut stop_rows = vec![0usize; len + 1];
    for (idx, stop) in stops.iter().enumerate() {
        let start = stop.rel_byte as usize;
        let end = stops
            .get(idx + 1)
            .map_or(len + 1, |next| next.rel_byte as usize);
        for k in start..end {
            stop_cols[k] = stop.local_col as usize;
            stop_rows[k] = stop.row as usize;
        }
    }
    VerticalPlacement {
        placed: placed
            .into_iter()
            .map(|item| PlacedVerticalChar {
                col: item.local_col as usize,
                row: item.row as usize,
                start_byte: item.rel_start_byte as usize,
                end_byte: item.rel_end_byte as usize,
            })
            .collect(),
        stop_cols,
        stop_rows,
        total_cols,
    }
}

fn reference_place_horizontal<F>(
    content: &str,
    max_width: f32,
    font_size_px: f32,
    measure_cluster: F,
) -> HorizontalPlacement
where
    F: FnMut(&str) -> f32,
{
    let layout = place_horizontal_paragraph_with_policy(
        content,
        max_width,
        font_size_px,
        measure_cluster,
        &DEFAULT_TYPESET_POLICY,
    );
    let total_lines = layout.visual_units as usize;
    let ParagraphPlaced::Horizontal { placed, stops, .. } = layout.data else {
        unreachable!("horizontal paragraph core produces horizontal placement")
    };
    let len = content.len();
    let mut stop_lines = vec![0usize; len + 1];
    let mut stop_x = vec![0.0f32; len + 1];
    for (idx, stop) in stops.iter().enumerate() {
        let start = stop.rel_byte as usize;
        let end = stops
            .get(idx + 1)
            .map_or(len + 1, |next| next.rel_byte as usize);
        for k in start..end {
            stop_lines[k] = stop.local_line as usize;
            stop_x[k] = stop.x;
        }
    }
    HorizontalPlacement {
        placed: placed
            .into_iter()
            .map(|item| PlacedHorizontalChar {
                line: item.local_line as usize,
                x: item.x,
                w: item.w,
                start_byte: item.rel_start_byte as usize,
                end_byte: item.rel_end_byte as usize,
            })
            .collect(),
        stop_lines,
        stop_x,
        total_lines,
    }
}

#[test]
fn phantom_layout_view_borrows_without_gap_and_owns_with_gap() {
    let content = "あか\u{3099}う";
    let view_none = PhantomLayoutView::build(content, "あか".len(), None);
    assert!(matches!(view_none.layout_content, Cow::Borrowed(_)));
    assert!(std::ptr::eq(
        view_none.layout_content.as_ptr(),
        content.as_ptr()
    ));
    assert!(!view_none.has_gap());
    assert_eq!(view_none.layout_cursor_byte, "あ".len());

    let empty_gap = PhantomDeletionGap {
        anchor_byte: "あ".len(),
        hidden_text: String::new(),
        cursor_at_gap_end: true,
    };
    let view_empty_gap = PhantomLayoutView::build(content, "あ".len(), Some(&empty_gap));
    assert!(matches!(view_empty_gap.layout_content, Cow::Borrowed(_)));
    assert!(std::ptr::eq(
        view_empty_gap.layout_content.as_ptr(),
        content.as_ptr()
    ));
    assert!(!view_empty_gap.has_gap());

    let gap_start = PhantomDeletionGap {
        anchor_byte: "あ".len(),
        hidden_text: "い".to_string(),
        cursor_at_gap_end: false,
    };
    let view_start = PhantomLayoutView::build("あう", "あ".len(), Some(&gap_start));
    assert!(matches!(view_start.layout_content, Cow::Owned(_)));
    assert_eq!(view_start.layout_content.as_ref(), "あいう");
    assert_eq!(view_start.layout_cursor_byte, "あ".len());
    assert!(view_start.is_hidden("あ".len()));

    let gap_end = PhantomDeletionGap {
        anchor_byte: "あ".len(),
        hidden_text: "い".to_string(),
        cursor_at_gap_end: true,
    };
    let view_end = PhantomLayoutView::build("あう", "あ".len(), Some(&gap_end));
    assert!(matches!(view_end.layout_content, Cow::Owned(_)));
    assert_eq!(view_end.layout_content.as_ref(), "あいう");
    assert_eq!(view_end.layout_cursor_byte, "あい".len());
}

#[test]
fn single_pass_layout_and_cursor_stops_match_reference_on_complex_and_long_text() {
    let base_sample = concat!(
        "「吾輩は猫て\u{3099}ある。」(don't panic!) ",
        "v1.2:3,4 well-known path/to/file supercalifragilisticexpialidocious\t",
        "葛\u{E0100}飾 あ\u{FE00} 👍\u{1F3FD} 👨\u{200D}👩\u{200D}👧\u{200D}👦 🇯🇵🇹🇼 ",
        "ca\u{0066}e\u{0301} \"hello,\"\r\n甲\r乙\n",
        "あいう。えおかっ、！？\n",
    );
    let long_sample = base_sample.repeat(30);
    assert!(grapheme_boundaries(&long_sample).len() > 2000);

    let measure = |cluster: &str| {
        if cluster.is_ascii() {
            11.0
        } else {
            22.0
        }
    };

    for sample in ["", "   ", "\r\n\r\n", base_sample, &long_sample] {
        assert_eq!(
            valid_cursor_stops(sample),
            reference_valid_cursor_stops(sample)
        );
        for rows in [1, 3, 5, 20] {
            assert_eq!(
                place_vertical(sample, rows),
                reference_place_vertical(sample, rows)
            );
        }
        for max_w in [60.0, 140.0, 320.0] {
            assert_eq!(
                place_horizontal(sample, max_w, 22.0, measure),
                reference_place_horizontal(sample, max_w, 22.0, measure)
            );
        }
    }
}

#[test]
fn cursor_movement_snaps_and_navigates_complex_graphemes_across_lines() {
    let content = "か\u{3099}葛\u{E0100}🇯🇵\r\n👨\u{200D}👩\u{200D}👧\u{200D}👦あ";
    let stops = valid_cursor_stops(content);
    let mut cur = 0;
    let mut walked = vec![0];
    while cur < content.len() {
        cur = move_cursor_vertical_rl(content, cur, 4, CursorMoveDirection::Down);
        walked.push(cur);
    }
    assert_eq!(walked, stops);

    let mut walked_back = vec![cur];
    while cur > 0 {
        cur = move_cursor_vertical_rl(content, cur, 4, CursorMoveDirection::Up);
        walked_back.push(cur);
    }
    walked_back.reverse();
    assert_eq!(walked_back, stops);

    // Mid-cluster byte offsets snap backward before stepping
    assert_eq!(
        move_cursor_horizontal(
            content,
            "か".len(),
            400.0,
            22.0,
            CursorMoveDirection::Right,
            |_| 22.0
        ),
        "か\u{3099}".len()
    );
    assert_eq!(
        move_cursor_horizontal(
            content,
            "か\u{3099}葛".len(),
            400.0,
            22.0,
            CursorMoveDirection::Left,
            |_| 22.0
        ),
        0
    );

    let line2_start = "か\u{3099}葛\u{E0100}🇯🇵\r\n".len();
    assert_eq!(
        move_cursor_vertical_rl(content, 0, 20, CursorMoveDirection::Left),
        line2_start
    );
    assert_eq!(
        move_cursor_vertical_rl(content, line2_start, 20, CursorMoveDirection::Right),
        0
    );
    assert_eq!(
        move_cursor_horizontal(content, 0, 400.0, 22.0, CursorMoveDirection::Down, |_| 22.0),
        line2_start
    );
    assert_eq!(
        move_cursor_horizontal(
            content,
            line2_start,
            400.0,
            22.0,
            CursorMoveDirection::Up,
            |_| 22.0
        ),
        0
    );
}

#[test]
fn vertical_push_out_keeps_quote_off_line_start() {
    // 。 may hang alone, but the following 」 would be stranded
    // at the next column head: う is pushed out with both marks.
    let content = "あいう。」え";
    let p = place_vertical(content, 3);
    let cells: Vec<(usize, usize, &str)> = p
        .placed
        .iter()
        .map(|c| (c.col, c.row, c.as_str(content)))
        .collect();
    assert_eq!(
        cells,
        vec![
            (0, 0, "あ"),
            (0, 1, "い"),
            (1, 0, "う"),
            (1, 1, "。"),
            (1, 2, "」"),
            (2, 0, "え"),
        ]
    );
    // A lone 。 at the boundary still hangs (ぶら下げ).
    let hang = place_vertical("あいう。え", 3);
    let period = hang
        .placed
        .iter()
        .find(|c| c.as_str("あいう。え") == "。")
        .unwrap();
    assert_eq!((period.col, period.row), (0, 3));
}

#[test]
fn horizontal_push_out_and_chain_never_overflow() {
    let measure = |_: &str| 20.0f32;
    let content = "あいう。」え";
    let p = place_horizontal(content, 60.0, 20.0, measure);
    let cells: Vec<(usize, i32, &str)> = p
        .placed
        .iter()
        .map(|c| (c.line, c.x as i32, c.as_str(content)))
        .collect();
    assert_eq!(
        cells,
        vec![
            (0, 0, "あ"),
            (0, 20, "い"),
            (1, 0, "う"),
            (1, 20, "。"),
            (1, 40, "」"),
            (2, 0, "え"),
        ]
    );
    // A longer prohibited run may be forced onto a fresh line,
    // but nothing is ever placed past the right bound (except a
    // single permitted hanging mark, none of which fits here).
    let chained = "あいう。」！？え";
    let p = place_horizontal(chained, 60.0, 20.0, measure);
    for c in &p.placed {
        assert!(
            c.x + c.w <= 60.0 + 0.001,
            "overflow: {:?} at x={} w={}",
            c.as_str(chained),
            c.x,
            c.w
        );
    }
    let close = p.placed.iter().find(|c| c.as_str(chained) == "」").unwrap();
    assert_eq!((close.line, close.x as i32), (1, 40));
}

#[test]
fn line_end_and_inseparable_pairs_move_to_next_unit() {
    // Vertical: 「 would take the last row -> next column.
    let v = place_vertical("あい「うえ", 3);
    let bracket = v
        .placed
        .iter()
        .find(|c| c.as_str("あい「うえ") == "「")
        .unwrap();
    assert_eq!((bracket.col, bracket.row), (1, 0));
    // Horizontal: 「 at the right edge with text after it -> next line.
    let h = place_horizontal("あい「う", 60.0, 20.0, |_| 20.0);
    let bracket = h
        .placed
        .iter()
        .find(|c| c.as_str("あい「う") == "「")
        .unwrap();
    assert_eq!((bracket.line, bracket.x as i32), (1, 0));

    // …… and ―― stay together on one column/line.
    for content in ["あい……う", "あい――う"] {
        let pair_char = &content["あい".len().."あい".len() + 3];
        let v = place_vertical(content, 3);
        let pair: Vec<(usize, usize)> = v
            .placed
            .iter()
            .filter(|c| c.as_str(content) == pair_char)
            .map(|c| (c.col, c.row))
            .collect();
        assert_eq!(pair, vec![(1, 0), (1, 1)], "vertical {content}");
        let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
        let pair: Vec<(usize, i32)> = h
            .placed
            .iter()
            .filter(|c| c.as_str(content) == pair_char)
            .map(|c| (c.line, c.x as i32))
            .collect();
        assert_eq!(pair, vec![(1, 0), (1, 20)], "horizontal {content}");
    }
}

#[test]
fn extreme_prohibited_inputs_terminate_with_consistent_stops() {
    let cases = [
        "。".repeat(20),
        "「".repeat(20),
        "…".repeat(9),
        "」。！？".repeat(5),
        "っゃ".repeat(10),
    ];
    for content in &cases {
        let v = place_vertical(content, 3);
        assert_eq!(v.stop_cols.len(), content.len() + 1);
        assert_eq!(v.stop_rows.len(), content.len() + 1);
        let mut covered = 0usize;
        for c in &v.placed {
            assert_eq!(c.start_byte, covered, "vertical {content:?}");
            assert!(c.end_byte > c.start_byte);
            assert_eq!(v.stop_cols[c.start_byte], c.col);
            assert_eq!(v.stop_rows[c.start_byte], c.row);
            assert!(c.col < v.total_cols);
            covered = c.end_byte;
        }
        assert_eq!(covered, content.len(), "vertical {content:?}");
        assert_eq!(
            measure_vertical_paragraph_units(content, 3) as usize,
            v.total_cols,
            "measure/place mismatch vertical {content:?}"
        );

        let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
        assert_eq!(h.stop_lines.len(), content.len() + 1);
        assert_eq!(h.stop_x.len(), content.len() + 1);
        let mut covered = 0usize;
        for c in &h.placed {
            assert_eq!(c.start_byte, covered, "horizontal {content:?}");
            assert!(c.end_byte > c.start_byte);
            assert_eq!(h.stop_lines[c.start_byte], c.line);
            assert_eq!(h.stop_x[c.start_byte].to_bits(), c.x.to_bits());
            assert!(c.line < h.total_lines);
            covered = c.end_byte;
        }
        assert_eq!(covered, content.len(), "horizontal {content:?}");
        assert_eq!(
            measure_horizontal_paragraph_units(content, 60.0, 20.0, |_| 20.0) as usize,
            h.total_lines,
            "measure/place mismatch horizontal {content:?}"
        );
    }
}

#[test]
fn policy_switches_disable_kinsoku_and_hanging() {
    let no_kinsoku = TypesetPolicy {
        line_start_kinsoku: false,
        ..DEFAULT_TYPESET_POLICY
    };
    let p = place_vertical_with_policy("あいう。」え", 3, &no_kinsoku);
    let close = p
        .placed
        .iter()
        .find(|c| c.as_str("あいう。」え") == "」")
        .unwrap();
    assert_eq!((close.col, close.row), (1, 1));
    assert_eq!(p.total_cols, 2);

    let no_hang_no_push = TypesetPolicy {
        max_hanging_chars: 0,
        push_out_kinsoku: false,
        ..DEFAULT_TYPESET_POLICY
    };
    let p = place_vertical_with_policy("あいう。え", 3, &no_hang_no_push);
    let period = p
        .placed
        .iter()
        .find(|c| c.as_str("あいう。え") == "。")
        .unwrap();
    assert_eq!((period.col, period.row), (1, 0));
}

#[test]
fn pane_layout_cache_matches_place_on_kinsoku_text() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::{LayoutKey, LayoutParaIdx, PaneLayoutCache, WriterDocumentBuffer};

    let text = "あいう。」えおかき。";
    let buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    cache.set_layout_key(LayoutKey::vertical(3));
    cache.sync_with_buffer(&buf);
    let layout = cache
        .ensure_paragraph_layout_buf(
            &buf,
            LayoutParaIdx(0),
            &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 0.0,
        )
        .clone();
    let whole = place_vertical(text, 3);
    let ParagraphPlaced::Vertical { placed, .. } = &layout.data else {
        unreachable!()
    };
    let cached: Vec<(usize, usize, usize, usize)> = placed
        .iter()
        .map(|i| {
            (
                i.local_col as usize,
                i.row as usize,
                i.rel_start_byte as usize,
                i.rel_end_byte as usize,
            )
        })
        .collect();
    let expected: Vec<(usize, usize, usize, usize)> = whole
        .placed
        .iter()
        .map(|c| (c.col, c.row, c.start_byte, c.end_byte))
        .collect();
    assert_eq!(cached, expected);
    assert_eq!(layout.visual_units as usize, whole.total_cols);

    let mut cache = PaneLayoutCache::new();
    cache.set_layout_key(LayoutKey::horizontal(
        60.0,
        WriterFontFamily::Mincho,
        20.0,
        0,
    ));
    cache.sync_with_buffer(&buf);
    let layout = cache
        .ensure_paragraph_layout_buf(
            &buf,
            LayoutParaIdx(0),
            &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 20.0,
        )
        .clone();
    let whole = place_horizontal(text, 60.0, 20.0, |_| 20.0);
    let ParagraphPlaced::Horizontal { placed, .. } = &layout.data else {
        unreachable!()
    };
    let cached: Vec<(usize, i32, usize, usize)> = placed
        .iter()
        .map(|i| {
            (
                i.local_line as usize,
                i.x as i32,
                i.rel_start_byte as usize,
                i.rel_end_byte as usize,
            )
        })
        .collect();
    let expected: Vec<(usize, i32, usize, usize)> = whole
        .placed
        .iter()
        .map(|c| (c.line, c.x as i32, c.start_byte, c.end_byte))
        .collect();
    assert_eq!(cached, expected);
    assert_eq!(layout.visual_units as usize, whole.total_lines);
}

#[test]
fn line_end_bracket_before_newline_makes_no_empty_unit() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::{LayoutKey, PaneLayoutCache, WriterDocumentBuffer};

    let content = "あい「\nう";
    let v = place_vertical(content, 3);
    let cells: Vec<(usize, usize, &str)> = v
        .placed
        .iter()
        .map(|c| (c.col, c.row, c.as_str(content)))
        .collect();
    assert_eq!(
        cells,
        vec![(0, 0, "あ"), (0, 1, "い"), (0, 2, "「"), (1, 0, "う")]
    );
    assert_eq!(v.total_cols, 2, "no empty column before the newline");

    let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
    let cells: Vec<(usize, i32, &str)> = h
        .placed
        .iter()
        .map(|c| (c.line, c.x as i32, c.as_str(content)))
        .collect();
    assert_eq!(
        cells,
        vec![(0, 0, "あ"), (0, 20, "い"), (0, 40, "「"), (1, 0, "う")]
    );
    assert_eq!(h.total_lines, 2, "no empty line before the newline");

    // The paragraph cache (which splits at the newline) agrees.
    let buf = WriterDocumentBuffer::new(content);
    let mut cache = PaneLayoutCache::new();
    cache.sync_and_prepare(
        &buf,
        LayoutKey::vertical(3),
        &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 0.0,
    );
    assert_eq!(cache.total_paras(), 2);
    assert_eq!(cache.total_units(), v.total_cols);

    let mut cache = PaneLayoutCache::new();
    cache.sync_and_prepare(
        &buf,
        LayoutKey::horizontal(60.0, WriterFontFamily::Mincho, 20.0, 0),
        &mut |_: &str, _: WriterFontFamily, _: f32, _: i8| 20.0,
    );
    assert_eq!(cache.total_paras(), 2);
    assert_eq!(cache.total_units(), h.total_lines);
}

#[test]
fn western_word_is_never_split_by_japanese_push_out() {
    // Vertical: "abc" fills the column; 。 hangs and 」 is
    // force-broken instead of pushing "c" out of the word.
    let content = "abc。」";
    let v = place_vertical(content, 3);
    let col_row = |needle: &str| {
        let c = v
            .placed
            .iter()
            .find(|c| c.as_str(content) == needle)
            .unwrap();
        (c.col, c.row)
    };
    assert_eq!(col_row("a"), (0, 0));
    assert_eq!(col_row("b"), (0, 1));
    assert_eq!(col_row("c"), (0, 2));
    assert_eq!(col_row("。"), (0, 3));
    assert_eq!(col_row("」"), (1, 0));

    // Horizontal: same, the word stays intact on line 0.
    let h = place_horizontal(content, 60.0, 20.0, |_| 20.0);
    let line_of = |needle: &str| {
        h.placed
            .iter()
            .find(|c| c.as_str(content) == needle)
            .unwrap()
            .line
    };
    assert_eq!((line_of("a"), line_of("b"), line_of("c")), (0, 0, 0));

    // A word after a space also stays together in both directions.
    let spaced = "ab cd」";
    let v = place_vertical(spaced, 3);
    let col_of = |needle: &str| {
        v.placed
            .iter()
            .find(|c| c.as_str(spaced) == needle)
            .unwrap()
            .col
    };
    assert_eq!((col_of("c"), col_of("d")), (1, 1));
    let h = place_horizontal(spaced, 60.0, 20.0, |_| 20.0);
    let line_of = |needle: &str| {
        h.placed
            .iter()
            .find(|c| c.as_str(spaced) == needle)
            .unwrap()
            .line
    };
    assert_eq!((line_of("c"), line_of("d")), (1, 1));
}

#[test]
fn vertical_hanging_eof_cursor_sits_below_period() {
    let content = "あいう。";
    let p = place_vertical(content, 3);
    let period = p.placed.iter().find(|c| c.as_str(content) == "。").unwrap();
    assert_eq!((period.col, period.row), (0, 3));
    assert_eq!(p.total_cols, 1, "hanging must not open a new column");
    assert_eq!(p.stop_cols[content.len()], 0);
    assert_eq!(p.stop_rows[content.len()], 4);

    // A space after the hanging mark starts the next column.
    let spaced = "あいう。 え";
    let p = place_vertical(spaced, 3);
    let space = p.placed.iter().find(|c| c.as_str(spaced) == " ").unwrap();
    assert_eq!((space.col, space.row), (1, 0));
    let next = p.placed.iter().find(|c| c.as_str(spaced) == "え").unwrap();
    assert_eq!((next.col, next.row), (1, 1));

    // The newline stop after a hanging mark is equally below it.
    let broken = "あいう。\nえ";
    let p = place_vertical(broken, 3);
    let newline_at = "あいう。".len();
    assert_eq!(p.stop_cols[newline_at], 0);
    assert_eq!(p.stop_rows[newline_at], 4);
    let next = p.placed.iter().find(|c| c.as_str(broken) == "え").unwrap();
    assert_eq!((next.col, next.row), (1, 0));
    assert_eq!(p.total_cols, 2);
}

#[test]
fn multi_char_oidashi_walks_back_past_small_kana_and_prolonged_mark() {
    for content in ["あいうっ」え", "あいうー」え"] {
        let mid = if content.contains('っ') {
            "っ"
        } else {
            "ー"
        };
        let v = place_vertical(content, 4);
        let cells: Vec<(usize, usize, &str)> = v
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.as_str(content)))
            .collect();
        assert_eq!(
            cells,
            vec![
                (0, 0, "あ"),
                (0, 1, "い"),
                (1, 0, "う"),
                (1, 1, mid),
                (1, 2, "」"),
                (1, 3, "え"),
            ],
            "vertical multi-char oidashi failed for {content}"
        );
        assert_eq!(
            measure_vertical_paragraph_units(content, 4) as usize,
            v.total_cols,
            "measure_vertical_paragraph_units must match placed cols for {content}"
        );

        let h = place_horizontal(content, 80.0, 20.0, |_| 20.0);
        let h_cells: Vec<(usize, i32, &str)> = h
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.as_str(content)))
            .collect();
        assert_eq!(
            h_cells,
            vec![
                (0, 0, "あ"),
                (0, 20, "い"),
                (1, 0, "う"),
                (1, 20, mid),
                (1, 40, "」"),
                (1, 60, "え"),
            ],
            "horizontal multi-char oidashi failed for {content}"
        );
        assert_eq!(
            measure_horizontal_paragraph_units(content, 80.0, 20.0, |_| 20.0) as usize,
            h.total_lines,
            "measure_horizontal_paragraph_units must match placed lines for {content}"
        );
    }
    // Bounded walkback: exceeding MAX_OIDASHI_WALKBACK (4) falls back cleanly.
    let long_prohibited = "あーっゃゅ」え";
    let v = place_vertical(long_prohibited, 5);
    assert_eq!(
        measure_vertical_paragraph_units(long_prohibited, 5) as usize,
        v.total_cols
    );
    let close = v
        .placed
        .iter()
        .find(|c| c.as_str(long_prohibited) == "」")
        .unwrap();
    assert_eq!((close.col, close.row), (1, 0));
}

#[test]
fn kunojiten_pairs_stay_together_and_horizontal_space_after_hang_breaks() {
    for (a, b) in [("〳", "〵"), ("〴", "〵")] {
        let content = format!("あい{a}{b}う");
        let v = place_vertical(&content, 3);
        let first = v.placed.iter().find(|c| c.as_str(&content) == a).unwrap();
        let second = v.placed.iter().find(|c| c.as_str(&content) == b).unwrap();
        assert_eq!(
            (first.col, first.row, second.col, second.row),
            (1, 0, 1, 1),
            "vertical kunojiten {a}{b} must stay together"
        );
        let h = place_horizontal(&content, 60.0, 20.0, |_| 20.0);
        let h_first = h.placed.iter().find(|c| c.as_str(&content) == a).unwrap();
        let h_second = h.placed.iter().find(|c| c.as_str(&content) == b).unwrap();
        assert_eq!(
            (
                h_first.line,
                h_first.x as i32,
                h_second.line,
                h_second.x as i32
            ),
            (1, 0, 1, 20),
            "horizontal kunojiten {a}{b} must stay together"
        );
    }

    // Horizontal parity with vertical: space immediately after a hanging mark starts the next line.
    let spaced = "あいう。 え";
    let h = place_horizontal(spaced, 60.0, 20.0, |_| 20.0);
    let period = h.placed.iter().find(|c| c.as_str(spaced) == "。").unwrap();
    let space = h.placed.iter().find(|c| c.as_str(spaced) == " ").unwrap();
    let next = h.placed.iter().find(|c| c.as_str(spaced) == "え").unwrap();
    assert_eq!((period.line, period.x as i32), (0, 60));
    assert_eq!((space.line, space.x as i32), (1, 0));
    assert_eq!((next.line, next.x as i32), (1, 20));
}

#[test]
fn projected_entry_points_and_ruby_scale_seams_stay_plain() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::inline_text::project_paragraph;

    let text = "吾輩は猫である。hello world";
    let projected = project_paragraph(text);

    let v_proj = place_vertical_projected_with_policy(&projected, 6, &DEFAULT_TYPESET_POLICY);
    let v_para = place_vertical_paragraph(text, 6);
    assert_eq!(v_proj, v_para);
    assert!(!v_proj.has_annotations());
    assert!(v_proj.annotations().is_none());
    assert_eq!(
        measure_vertical_projected_units_with_policy(&projected, 6, &DEFAULT_TYPESET_POLICY),
        v_para.visual_units
    );

    let spec = HorizontalLayoutSpec {
        max_width: 120.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |cluster: &str, _: WriterFontFamily, size: f32, _: i8| {
        if cluster.is_ascii() {
            size * 0.5
        } else {
            size
        }
    };
    let h_proj = place_horizontal_projected_with_measurer(
        &projected,
        spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let h_para = place_horizontal_paragraph(text, 120.0, 20.0, |cluster| {
        if cluster.is_ascii() {
            10.0
        } else {
            20.0
        }
    });
    assert_eq!(h_proj, h_para);
    assert!(!h_proj.has_annotations());
    assert!(h_proj.annotations().is_none());
    assert_eq!(
        measure_horizontal_projected_units_with_measurer(
            &projected,
            spec,
            &DEFAULT_TYPESET_POLICY,
            &mut measurer,
        ),
        h_para.visual_units
    );

    let base_key = LayoutKey::vertical(10);
    assert_eq!(base_key.ruby_scale_permille, DEFAULT_RUBY_SCALE_PERMILLE);
    assert_eq!(base_key.ruby_font_scale(), Some(DEFAULT_RUBY_FONT_SCALE));
    assert_eq!(
        base_key.projection_mode(),
        crate::writer::inline_text::InlineProjectionMode::ExplicitRuby
    );
    let plain_key = base_key.with_ruby_scale(None);
    assert_eq!(plain_key.ruby_scale_permille, 0);
    assert_eq!(plain_key.ruby_font_scale(), None);
    assert_eq!(
        plain_key.projection_mode(),
        crate::writer::inline_text::InlineProjectionMode::Plain
    );
    let ruby_key = plain_key.with_ruby_scale(Some(DEFAULT_RUBY_FONT_SCALE));
    assert_eq!(ruby_key.ruby_scale_permille, 500);
    assert_eq!(ruby_key.ruby_font_scale(), Some(0.50));
    assert_eq!(ruby_key.with_ruby_scale(None), plain_key);
    assert_eq!(ruby_key.with_ruby_scale(Some(0.0)), plain_key);
}

fn synthetic_ruby_projected<'a>(
    raw: &'a str,
    pre: &str,
    base: &str,
    reading: &str,
    post: &str,
) -> crate::writer::inline_text::ProjectedParagraph<'a> {
    use crate::writer::inline_text::{InlineProjectionMode, InlineRun, ProjectedParagraph};
    let mut runs = Vec::new();
    let pre_end = pre.len();
    if pre_end > 0 {
        runs.push(InlineRun::Plain {
            raw_range: 0..pre_end,
        });
    }
    let base_start = pre_end + "｜".len();
    let base_end = base_start + base.len();
    let ruby_start = base_end + "《".len();
    let ruby_end = ruby_start + reading.len();
    let raw_end = ruby_end + "》".len();
    runs.push(InlineRun::Ruby {
        raw_range: pre_end..raw_end,
        base_range: base_start..base_end,
        ruby_range: ruby_start..ruby_end,
    });
    if !post.is_empty() {
        runs.push(InlineRun::Plain {
            raw_range: raw_end..raw.len(),
        });
    }
    ProjectedParagraph::from_runs(raw, InlineProjectionMode::Plain, runs)
}

#[test]
fn non_contiguous_ruby_lays_out_only_visible_base_in_vertical_and_horizontal() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::layout::{
        move_cursor_in_projected_horizontal, move_cursor_in_projected_vertical,
    };

    let raw = "前｜漢字《かんじ》後";
    let projected = synthetic_ruby_projected(raw, "前", "漢字", "かんじ", "後");

    // Vertical layout: only 前漢 字後 placed with exact original raw byte ranges.
    let v_layout = place_vertical_projected_with_policy(&projected, 2, &DEFAULT_TYPESET_POLICY);
    assert_eq!(v_layout.visual_units, 2);
    assert_eq!(
        measure_vertical_projected_units_with_policy(&projected, 2, &DEFAULT_TYPESET_POLICY),
        2
    );
    let ParagraphPlaced::Vertical {
        placed: v_placed,
        stops: v_stops,
        ..
    } = &v_layout.data
    else {
        panic!("expected vertical layout");
    };
    let v_texts: Vec<&str> = v_placed
        .iter()
        .map(|it| &raw[it.rel_start_byte as usize..it.rel_end_byte as usize])
        .collect();
    assert_eq!(v_texts, vec!["前", "漢", "字", "後"]);
    let v_ranges: Vec<(u32, u32)> = v_placed
        .iter()
        .map(|it| (it.rel_start_byte, it.rel_end_byte))
        .collect();
    assert_eq!(v_ranges, vec![(0, 3), (6, 9), (9, 12), (27, 30)]);
    let v_stop_bytes: Vec<u32> = v_stops.iter().map(|s| s.rel_byte).collect();
    assert_eq!(v_stop_bytes, vec![0, 3, 9, 27, 30]);

    // Vertical cursor movement: inline skips markup; cross-column lands on editable stops.
    assert_eq!(
        move_cursor_in_projected_vertical(&projected, &v_layout, 0, CursorMoveDirection::Down),
        Some(3)
    );
    assert_eq!(
        move_cursor_in_projected_vertical(&projected, &v_layout, 12, CursorMoveDirection::Up),
        Some(9)
    );
    assert_eq!(
        move_cursor_in_projected_vertical(&projected, &v_layout, 0, CursorMoveDirection::Left),
        Some(9)
    );
    assert_eq!(
        move_cursor_in_projected_vertical(&projected, &v_layout, 27, CursorMoveDirection::Right),
        Some(3)
    );
    assert_eq!(
        move_cursor_in_projected_vertical(&projected, &v_layout, 0, CursorMoveDirection::Right),
        None
    );

    // Horizontal layout: same visible text and exact raw byte ranges.
    let spec = HorizontalLayoutSpec {
        max_width: 40.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |_: &str, _: WriterFontFamily, size: f32, _: i8| size;
    let h_layout = place_horizontal_projected_with_measurer(
        &projected,
        spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    assert_eq!(h_layout.visual_units, 2);
    assert_eq!(
        measure_horizontal_projected_units_with_measurer(
            &projected,
            spec,
            &DEFAULT_TYPESET_POLICY,
            &mut measurer,
        ),
        2
    );
    let ParagraphPlaced::Horizontal {
        placed: h_placed,
        stops: h_stops,
        ..
    } = &h_layout.data
    else {
        panic!("expected horizontal layout");
    };
    let h_texts: Vec<&str> = h_placed
        .iter()
        .map(|it| &raw[it.rel_start_byte as usize..it.rel_end_byte as usize])
        .collect();
    assert_eq!(h_texts, vec!["前", "漢", "字", "後"]);
    let h_ranges: Vec<(u32, u32)> = h_placed
        .iter()
        .map(|it| (it.rel_start_byte, it.rel_end_byte))
        .collect();
    assert_eq!(h_ranges, vec![(0, 3), (6, 9), (9, 12), (27, 30)]);
    let h_stop_bytes: Vec<u32> = h_stops.iter().map(|s| s.rel_byte).collect();
    assert_eq!(h_stop_bytes, vec![0, 3, 9, 27, 30]);

    // Horizontal cursor movement: inline skips markup; cross-line lands on editable stops.
    assert_eq!(
        move_cursor_in_projected_horizontal(&projected, &h_layout, 0, CursorMoveDirection::Right),
        Some(3)
    );
    assert_eq!(
        move_cursor_in_projected_horizontal(&projected, &h_layout, 15, CursorMoveDirection::Left),
        Some(9)
    );
    assert_eq!(
        move_cursor_in_projected_horizontal(&projected, &h_layout, 0, CursorMoveDirection::Down),
        Some(9)
    );
    assert_eq!(
        move_cursor_in_projected_horizontal(&projected, &h_layout, 27, CursorMoveDirection::Up),
        Some(3)
    );
    assert_eq!(
        move_cursor_in_projected_horizontal(&projected, &h_layout, 0, CursorMoveDirection::Up),
        None
    );

    // Kinsoku across a Ruby boundary: `前｜漢字《かんじ》。` hangs `。` at row 3.
    let kinsoku_raw = "前｜漢字《かんじ》。";
    let kinsoku_proj = synthetic_ruby_projected(kinsoku_raw, "前", "漢字", "かんじ", "。");
    let kv = place_vertical_projected_with_policy(&kinsoku_proj, 3, &DEFAULT_TYPESET_POLICY);
    assert_eq!(kv.visual_units, 1);
    let ParagraphPlaced::Vertical { placed: kv_p, .. } = &kv.data else {
        panic!("expected vertical layout");
    };
    let kv_pos: Vec<(&str, u32, u32)> = kv_p
        .iter()
        .map(|it| {
            (
                &kinsoku_raw[it.rel_start_byte as usize..it.rel_end_byte as usize],
                it.local_col,
                it.row,
            )
        })
        .collect();
    assert_eq!(
        kv_pos,
        vec![("前", 0, 0), ("漢", 0, 1), ("字", 0, 2), ("。", 0, 3)]
    );

    // Western word split across a Ruby run stays grouped as one indivisible word unit.
    let word_raw = "あ｜ab《えーびー》cd";
    let word_proj = synthetic_ruby_projected(word_raw, "あ", "ab", "えーびー", "cd");
    let wv = place_vertical_projected_with_policy(&word_proj, 4, &DEFAULT_TYPESET_POLICY);
    let ParagraphPlaced::Vertical { placed: wv_p, .. } = &wv.data else {
        panic!("expected vertical layout");
    };
    let wv_pos: Vec<(&str, u32)> = wv_p
        .iter()
        .map(|it| {
            (
                &word_raw[it.rel_start_byte as usize..it.rel_end_byte as usize],
                it.local_col,
            )
        })
        .collect();
    assert_eq!(
        wv_pos,
        vec![("あ", 0), ("a", 1), ("b", 1), ("c", 1), ("d", 1)]
    );
}

#[test]
fn zero_reflow_proof_base_glyphs_identical_with_or_without_ruby() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::inline_text::project_paragraph;

    let samples = [
        ("前漢字後", false),
        ("前｜漢字《かんじ》後", true),
        ("前｜漢字《ちょうぜつかんじ》後", true),
    ];
    let spec = HorizontalLayoutSpec {
        max_width: 40.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |_: &str, _: WriterFontFamily, size: f32, _: i8| size;

    type VerticalSig = (u32, Vec<(u32, u32, String)>);
    type HorizontalSig = (u32, Vec<(u32, u32, u32, String)>);
    let mut base_v: Option<VerticalSig> = None;
    let mut base_h: Option<HorizontalSig> = None;

    for (raw, expect_ann) in samples {
        let projected = project_paragraph(raw);

        let v = place_vertical_projected_with_policy(&projected, 2, &DEFAULT_TYPESET_POLICY);
        assert_eq!(v.has_annotations(), expect_ann, "vertical raw={raw}");
        let ParagraphPlaced::Vertical { placed: vp, .. } = &v.data else {
            panic!("expected vertical layout");
        };
        let v_sig = (
            v.visual_units,
            vp.iter()
                .map(|it| {
                    (
                        it.local_col,
                        it.row,
                        raw[it.rel_start_byte as usize..it.rel_end_byte as usize].to_string(),
                    )
                })
                .collect::<Vec<_>>(),
        );
        match &base_v {
            None => base_v = Some(v_sig),
            Some(expected) => assert_eq!(&v_sig, expected, "vertical reflow for {raw}"),
        }

        let h = place_horizontal_projected_with_measurer(
            &projected,
            spec,
            &DEFAULT_TYPESET_POLICY,
            &mut measurer,
        );
        assert_eq!(h.has_annotations(), expect_ann, "horizontal raw={raw}");
        let ParagraphPlaced::Horizontal { placed: hp, .. } = &h.data else {
            panic!("expected horizontal layout");
        };
        let h_sig = (
            h.visual_units,
            hp.iter()
                .map(|it| {
                    (
                        it.local_line,
                        it.x.to_bits(),
                        it.w.to_bits(),
                        raw[it.rel_start_byte as usize..it.rel_end_byte as usize].to_string(),
                    )
                })
                .collect::<Vec<_>>(),
        );
        match &base_h {
            None => base_h = Some(h_sig),
            Some(expected) => assert_eq!(&h_sig, expected, "horizontal reflow for {raw}"),
        }
    }
}

#[test]
fn wrapped_ruby_splits_edge_clamps_and_resolves_adjacent_collisions() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::inline_text::project_paragraph;

    // 1) Wrapped ruby across two columns/lines splits cleanly into 2 segments.
    let raw = "あ｜漢字《かんじ》い";
    let projected = project_paragraph(raw);
    let v = place_vertical_projected_with_policy(&projected, 2, &DEFAULT_TYPESET_POLICY);
    assert_eq!(v.visual_units, 2);
    let v_track = v.annotations().expect("ruby track");
    assert_eq!(v_track.rubies.len(), 2);
    assert_eq!(v_track.rubies[0].local_unit, 0);
    assert_eq!(v_track.rubies[1].local_unit, 1);
    assert_eq!(
        &raw[v_track.rubies[0].ruby_start_byte as usize..v_track.rubies[0].ruby_end_byte as usize],
        "かん"
    );
    assert_eq!(
        &raw[v_track.rubies[1].ruby_start_byte as usize..v_track.rubies[1].ruby_end_byte as usize],
        "じ"
    );
    for ann in &v_track.rubies {
        assert!(ann.axis_start >= 0.0 && ann.axis_end <= 2.0 + 1e-4);
    }

    let spec = HorizontalLayoutSpec {
        max_width: 40.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |_: &str, _: WriterFontFamily, size: f32, _: i8| size;
    let h = place_horizontal_projected_with_measurer(
        &projected,
        spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let h_track = h.annotations().expect("horizontal ruby track");
    assert_eq!(h_track.rubies.len(), 2);
    assert_eq!(h_track.rubies[0].local_unit, 0);
    assert_eq!(h_track.rubies[1].local_unit, 1);
    for ann in &h_track.rubies {
        assert!(ann.axis_start >= 0.0 && ann.axis_end <= 40.0 + 1e-4);
    }

    // 2) Long ruby at row 0 / line start is clamped strictly inside track bounds.
    let edge_raw = "｜漢《ちょうながいるびてすと》";
    let edge_proj = project_paragraph(edge_raw);
    let ev = place_vertical_projected_with_policy(&edge_proj, 4, &DEFAULT_TYPESET_POLICY);
    let ev_ann = &ev.annotations().expect("edge ruby").rubies[0];
    assert!(ev_ann.axis_start >= 0.0, "axis_start={}", ev_ann.axis_start);
    assert!(
        ev_ann.axis_end <= 4.0 + 1e-4,
        "axis_end={}",
        ev_ann.axis_end
    );

    let eh_spec = HorizontalLayoutSpec {
        max_width: 80.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let eh = place_horizontal_projected_with_measurer(
        &edge_proj,
        eh_spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let eh_ann = &eh.annotations().expect("edge h ruby").rubies[0];
    assert!(eh_ann.axis_start >= 0.0);
    assert!(eh_ann.axis_end <= 80.0 + 1e-4);

    // 3) Adjacent long rubies in the same unit resolve without overlap inside bounds.
    let adj_raw = "｜漢《あいうえお》｜字《かきくけこ》";
    let adj_proj = project_paragraph(adj_raw);
    let av = place_vertical_projected_with_policy(&adj_proj, 4, &DEFAULT_TYPESET_POLICY);
    let av_rubies = &av.annotations().expect("adj v rubies").rubies;
    assert_eq!(av_rubies.len(), 2);
    assert!(av_rubies[0].axis_start >= 0.0);
    assert!(av_rubies[0].axis_end <= av_rubies[1].axis_start + 1e-4);
    assert!(av_rubies[1].axis_end <= 4.0 + 1e-4);

    let ah = place_horizontal_projected_with_measurer(
        &adj_proj,
        eh_spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let ah_rubies = &ah.annotations().expect("adj h rubies").rubies;
    assert_eq!(ah_rubies.len(), 2);
    assert!(ah_rubies[0].axis_start >= 0.0);
    assert!(ah_rubies[0].axis_end <= ah_rubies[1].axis_start + 1e-4);
    assert!(ah_rubies[1].axis_end <= 80.0 + 1e-4);
}

#[test]
fn same_unit_ruby_collision_preserves_document_order_when_second_overhangs_first() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::inline_text::project_paragraph;

    // The 1st ruby has a 1-char reading over unit position 1; the 2nd has a long
    // reading whose natural centered axis_start lands before the 1st span's axis_start.
    let raw = "あ｜漢《あ》｜字《あいうえおかきくけこ》";
    let projected = project_paragraph(raw);

    let v = place_vertical_projected_with_policy(&projected, 10, &DEFAULT_TYPESET_POLICY);
    let v_rubies = &v.annotations().expect("vertical ruby track").rubies;
    assert_eq!(v_rubies.len(), 2);
    assert_eq!(v_rubies[0].local_unit, 0);
    assert_eq!(v_rubies[1].local_unit, 0);
    assert!(v_rubies[0].base_start_byte < v_rubies[1].base_start_byte);
    assert_eq!(
        &raw[v_rubies[0].ruby_start_byte as usize..v_rubies[0].ruby_end_byte as usize],
        "あ"
    );
    assert_eq!(
        &raw[v_rubies[1].ruby_start_byte as usize..v_rubies[1].ruby_end_byte as usize],
        "あいうえおかきくけこ"
    );
    assert!(v_rubies[0].axis_start >= 0.0);
    assert!(v_rubies[0].axis_start <= v_rubies[0].axis_end);
    assert!(v_rubies[0].axis_end <= v_rubies[1].axis_start + 1e-4);
    assert!(v_rubies[1].axis_start <= v_rubies[1].axis_end);
    assert!(v_rubies[1].axis_end <= 10.0 + 1e-4);

    let spec = HorizontalLayoutSpec {
        max_width: 200.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |_: &str, _: WriterFontFamily, size: f32, _: i8| size;
    let h = place_horizontal_projected_with_measurer(
        &projected,
        spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let h_rubies = &h.annotations().expect("horizontal ruby track").rubies;
    assert_eq!(h_rubies.len(), 2);
    assert_eq!(h_rubies[0].local_unit, 0);
    assert_eq!(h_rubies[1].local_unit, 0);
    assert!(h_rubies[0].base_start_byte < h_rubies[1].base_start_byte);
    assert_eq!(
        &raw[h_rubies[0].ruby_start_byte as usize..h_rubies[0].ruby_end_byte as usize],
        "あ"
    );
    assert_eq!(
        &raw[h_rubies[1].ruby_start_byte as usize..h_rubies[1].ruby_end_byte as usize],
        "あいうえおかきくけこ"
    );
    assert!(h_rubies[0].axis_start >= 0.0);
    assert!(h_rubies[0].axis_start <= h_rubies[0].axis_end);
    assert!(h_rubies[0].axis_end <= h_rubies[1].axis_start + 1e-4);
    assert!(h_rubies[1].axis_start <= h_rubies[1].axis_end);
    assert!(h_rubies[1].axis_end <= 200.0 + 1e-4);
}

#[test]
fn cl08_wraps_without_pushout_and_oidashi_protects_inseparable_pairs() {
    for (pair, wrap_text, oidashi_text) in [
        ("…", "あいうえ……お", "あ……」"),
        ("―", "あいうえ――お", "あ――」"),
        ("─", "あいうえ──お", "あ──」"),
    ] {
        // cl-08 marks wrap cleanly to col/line 1 without pushing out `え`.
        let v = place_vertical(wrap_text, 4);
        let v_cells: Vec<(usize, usize, &str)> = v
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.as_str(wrap_text)))
            .collect();
        assert_eq!(
            v_cells,
            vec![
                (0, 0, "あ"),
                (0, 1, "い"),
                (0, 2, "う"),
                (0, 3, "え"),
                (1, 0, pair),
                (1, 1, pair),
                (1, 2, "お"),
            ],
            "vertical wrap without pushout for {wrap_text}"
        );
        assert_eq!(
            measure_vertical_paragraph_units(wrap_text, 4) as usize,
            v.total_cols
        );

        let h = place_horizontal(wrap_text, 80.0, 20.0, |_| 20.0);
        let h_cells: Vec<(usize, i32, &str)> = h
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.as_str(wrap_text)))
            .collect();
        assert_eq!(
            h_cells,
            vec![
                (0, 0, "あ"),
                (0, 20, "い"),
                (0, 40, "う"),
                (0, 60, "え"),
                (1, 0, pair),
                (1, 20, pair),
                (1, 40, "お"),
            ],
            "horizontal wrap without pushout for {wrap_text}"
        );
        assert_eq!(
            measure_horizontal_paragraph_units(wrap_text, 80.0, 20.0, |_| 20.0) as usize,
            h.total_lines
        );

        // Oidashi triggered by `」` pushes the entire inseparable pair intact.
        let v = place_vertical(oidashi_text, 3);
        let v_cells: Vec<(usize, usize, &str)> = v
            .placed
            .iter()
            .map(|c| (c.col, c.row, c.as_str(oidashi_text)))
            .collect();
        assert_eq!(
            v_cells,
            vec![(0, 0, "あ"), (1, 0, pair), (1, 1, pair), (1, 2, "」")],
            "vertical oidashi pair protection for {oidashi_text}"
        );
        assert_eq!(
            measure_vertical_paragraph_units(oidashi_text, 3) as usize,
            v.total_cols
        );

        let h = place_horizontal(oidashi_text, 60.0, 20.0, |_| 20.0);
        let h_cells: Vec<(usize, i32, &str)> = h
            .placed
            .iter()
            .map(|c| (c.line, c.x as i32, c.as_str(oidashi_text)))
            .collect();
        assert_eq!(
            h_cells,
            vec![(0, 0, "あ"), (1, 0, pair), (1, 20, pair), (1, 40, "」")],
            "horizontal oidashi pair protection for {oidashi_text}"
        );
        assert_eq!(
            measure_horizontal_paragraph_units(oidashi_text, 60.0, 20.0, |_| 20.0) as usize,
            h.total_lines
        );
    }
}

#[test]
fn opening_bracket_lookahead_keeps_group_together_in_both_directions() {
    for content in [
        "あいう「……え",
        "あいう「――え",
        "あいう「hello",
        "あいう「（え",
    ] {
        let v = place_vertical(content, 4);
        let br = v.placed.iter().find(|c| c.as_str(content) == "「").unwrap();
        assert_eq!((br.col, br.row), (1, 0), "vertical {content}");
        assert_eq!(
            measure_vertical_paragraph_units(content, 4) as usize,
            v.total_cols,
            "vertical measure/place mismatch for {content}"
        );

        let h = place_horizontal(content, 80.0, 20.0, |_| 20.0);
        let br = h.placed.iter().find(|c| c.as_str(content) == "「").unwrap();
        assert_eq!((br.line, br.x as i32), (1, 0), "horizontal {content}");
        assert_eq!(
            measure_horizontal_paragraph_units(content, 80.0, 20.0, |_| 20.0) as usize,
            h.total_lines,
            "horizontal measure/place mismatch for {content}"
        );
    }

    // Group longer than remaining space (but <= unit capacity) wraps cleanly before `「`.
    let content = "あい「……え";
    let v = place_vertical(content, 4);
    let br = v.placed.iter().find(|c| c.as_str(content) == "「").unwrap();
    assert_eq!((br.col, br.row), (1, 0));
    assert_eq!(
        measure_vertical_paragraph_units(content, 4) as usize,
        v.total_cols
    );

    let narrow_ascii = |s: &str| if s.is_ascii() { 10.0 } else { 20.0 };
    let h_word = "あい「hello";
    let h = place_horizontal(h_word, 80.0, 20.0, narrow_ascii);
    let br = h.placed.iter().find(|c| c.as_str(h_word) == "「").unwrap();
    assert_eq!((br.line, br.x as i32), (1, 0));
    assert_eq!(
        measure_horizontal_paragraph_units(h_word, 80.0, 20.0, narrow_ascii) as usize,
        h.total_lines
    );
}

#[test]
fn cross_line_ruby_split_kinsoku_and_one_two_one_span_sizing() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::inline_text::project_paragraph;

    let split_texts = |raw: &str, rows: usize, policy: &TypesetPolicy| -> Vec<String> {
        let projected = project_paragraph(raw);
        let v = place_vertical_projected_with_policy(&projected, rows, policy);
        let track = v.annotations().expect("ruby track");
        track
            .rubies
            .iter()
            .map(|r| raw[r.ruby_start_byte as usize..r.ruby_end_byte as usize].to_string())
            .collect()
    };

    assert_eq!(
        split_texts("｜地球《ちきゅう》", 1, &DEFAULT_TYPESET_POLICY),
        vec!["ち", "きゅう"]
    );
    assert_eq!(
        split_texts("｜東京《とうきょう》", 1, &DEFAULT_TYPESET_POLICY),
        vec!["とう", "きょう"]
    );
    assert_eq!(
        split_texts("｜発表《はっぴょう》", 1, &DEFAULT_TYPESET_POLICY),
        vec!["はっ", "ぴょう"]
    );

    // Split weights [1, 2] hit `っ` at ideal_end=1 and prefer moving forward to keep `まっ` together.
    let no_line_start = TypesetPolicy {
        line_start_kinsoku: false,
        ..DEFAULT_TYPESET_POLICY
    };
    assert_eq!(
        split_texts("あ｜真っ赤《まっか》", 2, &no_line_start),
        vec!["まっ", "か"]
    );

    // Horizontal parity check for split kinsoku.
    let spec_1 = HorizontalLayoutSpec {
        max_width: 20.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let mut measurer = |_: &str, _: WriterFontFamily, size: f32, _: i8| size;
    let earth_raw = "｜地球《ちきゅう》";
    let earth_h = place_horizontal_projected_with_measurer(
        &project_paragraph(earth_raw),
        spec_1,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let earth_parts: Vec<&str> = earth_h
        .annotations()
        .expect("earth h track")
        .rubies
        .iter()
        .map(|r| &earth_raw[r.ruby_start_byte as usize..r.ruby_end_byte as usize])
        .collect();
    assert_eq!(earth_parts, vec!["ち", "きゅう"]);

    // Short ruby matches [base_axis_start, base_axis_end] (1-2-1 均等割り付け).
    let short_raw = "｜漢字《かん》";
    let short_proj = project_paragraph(short_raw);
    let sv = place_vertical_projected_with_policy(&short_proj, 10, &DEFAULT_TYPESET_POLICY);
    let sv_ann = &sv.annotations().expect("short v track").rubies[0];
    assert_eq!((sv_ann.axis_start, sv_ann.axis_end), (0.0, 2.0));

    let wide_spec = HorizontalLayoutSpec {
        max_width: 200.0,
        font_family: WriterFontFamily::Mincho,
        font_size_px: 20.0,
        font_weight: 0,
    };
    let sh = place_horizontal_projected_with_measurer(
        &short_proj,
        wide_spec,
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let sh_ann = &sh.annotations().expect("short h track").rubies[0];
    assert_eq!((sh_ann.axis_start, sh_ann.axis_end), (0.0, 40.0));

    // Long ruby still centers and clamps strictly inside track bounds.
    let long_raw = "あ｜漢《ちょうながいるび》";
    let long_proj = project_paragraph(long_raw);
    let lv = place_vertical_projected_with_policy(&long_proj, 4, &DEFAULT_TYPESET_POLICY);
    let lv_ann = &lv.annotations().expect("long v track").rubies[0];
    assert!(lv_ann.axis_start >= 0.0 && lv_ann.axis_end <= 4.0 + 1e-4);
}

#[test]
fn short_ruby_padding_yields_to_adjacent_long_ruby_without_false_compression() {
    use crate::kernel::WriterFontFamily;
    use crate::writer::project_paragraph;
    // Tight unit: vertical natural widths (0.5 + 4.0 = 4.5) fit in 8 rows;
    // padded short ruby (6.0) must shrink instead of compressing the long ruby.
    let tight_raw = "｜一二三四五六《か》｜七《あいうえおかきく》";
    let tight_proj = project_paragraph(tight_raw);
    let tv = place_vertical_projected_with_policy(&tight_proj, 8, &DEFAULT_TYPESET_POLICY);
    let tr = &tv.annotations().expect("tight v track").rubies;
    assert_eq!(tr.len(), 2);
    assert!((tr[0].axis_start - 0.0).abs() < 1e-4);
    assert!((tr[0].axis_end - 4.0).abs() < 1e-4);
    assert!((tr[1].axis_start - 4.0).abs() < 1e-4);
    assert!((tr[1].axis_end - 8.0).abs() < 1e-4);

    // Same tight-unit scenario horizontally (S=20px, max_width=160px, ruby=10px).
    let tight_h_raw = "｜漢字三四五《か》｜六《あいうえおかきく》";
    let tight_h_proj = project_paragraph(tight_h_raw);
    let mut measurer =
        |s: &str, _: WriterFontFamily, size: f32, _: i8| s.chars().count() as f32 * size;
    let th = place_horizontal_projected_with_measurer(
        &tight_h_proj,
        HorizontalLayoutSpec {
            max_width: 160.0,
            font_family: WriterFontFamily::Mincho,
            font_size_px: 20.0,
            font_weight: 0,
        },
        &DEFAULT_TYPESET_POLICY,
        &mut measurer,
    );
    let thr = &th.annotations().expect("tight h track").rubies;
    assert_eq!(thr.len(), 2);
    assert!(thr[0].axis_end <= thr[1].axis_start + 1e-4);
    assert!((thr[1].axis_end - thr[1].axis_start - 80.0).abs() < 1e-3);

    // Slack available: short ruby shrinks symmetrically and stays centered over `漢字`.
    let slack_raw = "あ｜漢字《か》｜字《ちょうなが》";
    let slack_proj = project_paragraph(slack_raw);
    let sv = place_vertical_projected_with_policy(&slack_proj, 10, &DEFAULT_TYPESET_POLICY);
    let sr = &sv.annotations().expect("slack v track").rubies;
    assert_eq!(sr.len(), 2);
    let c0 = 0.5 * (sr[0].axis_start + sr[0].axis_end);
    assert!(
        (c0 - 2.0).abs() < 1e-4,
        "short ruby shifted off-center: {c0}"
    );
    assert!((sr[1].axis_start - 2.25).abs() < 1e-4);
    assert!((sr[1].axis_end - 4.75).abs() < 1e-4);
}
