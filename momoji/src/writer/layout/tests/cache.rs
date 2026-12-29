use super::super::cache::{MAX_CACHED_ITEMS, SHORT_DOCUMENT_MAX_BYTES};
use super::super::index::scan_paragraph_span;
use super::super::*;
use super::{
    move_cursor_horizontal as reference_move_horizontal,
    move_cursor_vertical_rl as reference_move_vertical,
};
use crate::kernel::{TextMeasurer, WriterFontFamily};
use crate::writer::buffer::{DocumentEditKind, WriterDocumentBuffer};
use crate::writer::cjk_rules::grapheme_boundaries;
use std::time::Duration;

/// Placeholder measurer for cache tests (one font-size advance per
/// grapheme cluster). Cache and full-text references share it, so
/// layout equivalence is exercised independently of real advances.
#[derive(Debug, Clone, Copy)]
struct TestTextMeasurer;

fn test_measure_text(text: &str, _family: WriterFontFamily, size_px: f32, _weight: i8) -> f32 {
    crate::writer::cjk_rules::grapheme_count(text) as f32 * size_px
}

impl TestTextMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        test_measure_text(text, family, size_px, weight)
    }
}

impl TextMeasurer for TestTextMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        test_measure_text(text, family, size_px, weight)
    }
}

fn prepare_vertical(
    cache: &mut PaneLayoutCache,
    buf: &WriterDocumentBuffer,
    rows: usize,
) -> String {
    let mut fonts = TestTextMeasurer;
    cache.sync_and_prepare(buf, LayoutKey::vertical(rows), &mut fonts);
    while cache.has_unmeasured() {
        cache.refine_batch_buf(buf, &mut fonts, 256, Duration::from_secs(60));
    }
    buf.to_string_full()
}

fn assert_vertical_matches(cache: &mut PaneLayoutCache, buf: &WriterDocumentBuffer, rows: usize) {
    let text = prepare_vertical(cache, buf, rows);
    let expected = place_vertical(&text, rows);
    let mut placed = Vec::new();
    let mut stop_cols = vec![0usize; text.len() + 1];
    let mut stop_rows = vec![0usize; text.len() + 1];
    let mut fonts = TestTextMeasurer;
    for para_idx in 0..cache.total_paras() {
        let info = cache.paragraph_info(LayoutParaIdx(para_idx)).unwrap();
        let layout = cache.ensure_paragraph_layout_buf(buf, LayoutParaIdx(para_idx), &mut fonts);
        let ParagraphPlaced::Vertical {
            placed: para_placed,
            stops,
            ..
        } = &layout.data
        else {
            unreachable!()
        };
        for item in para_placed {
            placed.push(PlacedVerticalChar {
                col: info.para_start_unit + item.local_col as usize,
                row: item.row as usize,
                start_byte: info.para_start_byte + item.rel_start_byte as usize,
                end_byte: info.para_start_byte + item.rel_end_byte as usize,
            });
        }
        for stop in stops {
            let global = info.para_start_byte + stop.rel_byte as usize;
            stop_cols[global] = info.para_start_unit + stop.local_col as usize;
            stop_rows[global] = stop.row as usize;
        }
    }
    let actual = VerticalPlacement {
        placed,
        stop_cols,
        stop_rows,
        total_cols: cache.total_units(),
    };
    assert_eq!(actual.total_cols, expected.total_cols, "text={text:?}");
    assert_eq!(actual.placed, expected.placed, "text={text:?}");
    for stop in grapheme_boundaries(&text) {
        assert_eq!(
            actual.stop_cols[stop], expected.stop_cols[stop],
            "col at {stop}, text={text:?}"
        );
        assert_eq!(
            actual.stop_rows[stop], expected.stop_rows[stop],
            "row at {stop}, text={text:?}"
        );
    }
}

fn assert_horizontal_matches(
    cache: &mut PaneLayoutCache,
    buf: &WriterDocumentBuffer,
    max_width: f32,
) {
    let mut fonts = TestTextMeasurer;
    cache.sync_and_prepare(
        buf,
        LayoutKey::horizontal(max_width, WriterFontFamily::Mincho, 22.0, 0),
        &mut fonts,
    );
    while cache.has_unmeasured() {
        cache.refine_batch_buf(buf, &mut fonts, 256, Duration::from_secs(60));
    }
    let text = buf.to_string_full();
    let mut reference_fonts = TestTextMeasurer;
    let expected = place_horizontal(&text, max_width, 22.0, |cluster| {
        reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
    });
    let mut placed = Vec::new();
    let mut stop_lines = vec![0usize; text.len() + 1];
    let mut stop_x = vec![0.0f32; text.len() + 1];
    for para_idx in 0..cache.total_paras() {
        let info = cache.paragraph_info(LayoutParaIdx(para_idx)).unwrap();
        let layout = cache.ensure_paragraph_layout_buf(buf, LayoutParaIdx(para_idx), &mut fonts);
        let ParagraphPlaced::Horizontal {
            placed: para_placed,
            stops,
            ..
        } = &layout.data
        else {
            unreachable!()
        };
        for item in para_placed {
            placed.push(PlacedHorizontalChar {
                line: info.para_start_unit + item.local_line as usize,
                x: item.x,
                w: item.w,
                start_byte: info.para_start_byte + item.rel_start_byte as usize,
                end_byte: info.para_start_byte + item.rel_end_byte as usize,
            });
        }
        for stop in stops {
            let global = info.para_start_byte + stop.rel_byte as usize;
            stop_lines[global] = info.para_start_unit + stop.local_line as usize;
            stop_x[global] = stop.x;
        }
    }
    let actual = HorizontalPlacement {
        placed,
        stop_lines,
        stop_x,
        total_lines: cache.total_units(),
    };
    assert_eq!(actual.total_lines, expected.total_lines, "text={text:?}");
    assert_eq!(actual.placed, expected.placed, "text={text:?}");
    for stop in grapheme_boundaries(&text) {
        assert_eq!(
            actual.stop_lines[stop], expected.stop_lines[stop],
            "line at {stop}, text={text:?}"
        );
        assert_eq!(
            actual.stop_x[stop], expected.stop_x[stop],
            "x at {stop}, text={text:?}"
        );
    }
}

#[test]
fn aggregate_layout_matches_full_reference_on_edge_cases_and_long_text() {
    let complex = concat!(
        "あいう。\nえ",
        "か\u{3099}葛\u{E0100}👨\u{200D}👩\u{200D}👧\u{200D}👦🇯🇵 ",
        "supercalifragilisticexpialidocious well-known path/to/file \t \r\n",
        "末尾空白  \r孤立\r\n\n"
    );
    let long = complex.repeat(30);
    assert!(grapheme_boundaries(&long).len() > 2_000);
    for text in ["", "\n\n", "\r\n\r\n", "\r", "a\n", complex, &long] {
        let buf = WriterDocumentBuffer::new(text);
        let mut cache = PaneLayoutCache::new();
        for rows in [1, 3, 5, 20] {
            assert_vertical_matches(&mut cache, &buf, rows);
        }
        for width in [60.0, 140.0, 320.0] {
            assert_horizontal_matches(&mut cache, &buf, width);
        }
    }
}

#[test]
fn incremental_edits_undo_and_redo_match_full_references() {
    let mut buf =
        WriterDocumentBuffer::new("あいう。\nえおか\r\nsupercalifragilistic expialidocious\r末尾");
    let mut cache = PaneLayoutCache::new();
    assert_vertical_matches(&mut cache, &buf, 3);
    assert_horizontal_matches(&mut cache, &buf, 90.0);

    let edits = [
        (3, 3, "挿入"),
        (4, 10, "置換\n改行"),
        (0, 2, ""),
        (5, 5, "\r\n"),
        (1, 4, "X"),
    ];
    for (start, end, replacement) in edits {
        let old_len = buf.byte_len();
        buf.replace_range(
            start.min(old_len),
            end.min(old_len),
            replacement,
            None,
            None,
            DocumentEditKind::Atomic,
        );
        assert_vertical_matches(&mut cache, &buf, 3);
        assert_horizontal_matches(&mut cache, &buf, 90.0);
    }
    assert!(buf.undo());
    assert_vertical_matches(&mut cache, &buf, 3);
    assert_horizontal_matches(&mut cache, &buf, 90.0);
    assert!(buf.redo());
    assert_vertical_matches(&mut cache, &buf, 3);
    assert_horizontal_matches(&mut cache, &buf, 90.0);
}

#[test]
fn cached_cursor_navigation_matches_reference_at_every_cluster_stop() {
    let text = "あいう。\nえおかっ、！？\r\n\rsupercalifragilisticexpialidocious well-known\nか\u{3099}🇯🇵👨\u{200D}👩\u{200D}👧\u{200D}👦";
    let mut cache = PaneLayoutCache::new();
    let mut fonts = TestTextMeasurer;
    for cursor in grapheme_boundaries(text) {
        for key in [
            CursorMoveDirection::Up,
            CursorMoveDirection::Down,
            CursorMoveDirection::Left,
            CursorMoveDirection::Right,
        ] {
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor(cursor, false);
            let actual = cache.move_cursor_vertical_rl(&buf, 3, DEFAULT_RUBY_SCALE_PERMILLE, key);
            let expected = reference_move_vertical(text, cursor, 3, key);
            assert_eq!(actual, expected, "vertical cursor={cursor} key={key:?}");
        }
    }
    for cursor in grapheme_boundaries(text) {
        for key in [
            CursorMoveDirection::Up,
            CursorMoveDirection::Down,
            CursorMoveDirection::Left,
            CursorMoveDirection::Right,
        ] {
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor(cursor, false);
            let actual = cache.move_cursor_horizontal(
                &buf,
                HorizontalCursorMoveArgs {
                    max_width: 90.0,
                    font_family: WriterFontFamily::Mincho,
                    font_size_px: 22.0,
                    font_weight: 0,
                    ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                    dir: key,
                },
                &mut fonts,
            );
            let mut reference_fonts = TestTextMeasurer;
            let expected = reference_move_horizontal(text, cursor, 90.0, 22.0, key, |cluster| {
                reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
            });
            assert_eq!(actual, expected, "horizontal cursor={cursor} key={key:?}");
        }
    }
}

#[test]
fn unmeasured_backward_cross_paragraph_navigation_matches_reference() {
    let vertical_text = "abcdef\nx";
    let mut vertical_buf = WriterDocumentBuffer::new(vertical_text);
    vertical_buf.move_cursor("abcdef\n".len(), false);
    let mut vertical_cache = PaneLayoutCache::new();
    vertical_cache.set_layout_key(LayoutKey::vertical(3));
    vertical_cache.sync_with_buffer(&vertical_buf);
    assert!(vertical_cache.has_unmeasured());
    let actual = vertical_cache.move_cursor_vertical_rl(
        &vertical_buf,
        3,
        DEFAULT_RUBY_SCALE_PERMILLE,
        CursorMoveDirection::Right,
    );
    let expected = reference_move_vertical(
        vertical_text,
        vertical_buf.cursor(),
        3,
        CursorMoveDirection::Right,
    );
    assert_eq!(actual, expected);
    assert_ne!(actual, 0, "the final column must not be skipped");

    let horizontal_text = "abcdefghijkl\nx";
    let mut horizontal_buf = WriterDocumentBuffer::new(horizontal_text);
    horizontal_buf.move_cursor("abcdefghijkl\n".len(), false);
    let mut horizontal_cache = PaneLayoutCache::new();
    horizontal_cache.set_layout_key(LayoutKey::horizontal(
        60.0,
        WriterFontFamily::Mincho,
        22.0,
        0,
    ));
    horizontal_cache.sync_with_buffer(&horizontal_buf);
    assert!(horizontal_cache.has_unmeasured());
    let mut fonts = TestTextMeasurer;
    let actual = horizontal_cache.move_cursor_horizontal(
        &horizontal_buf,
        HorizontalCursorMoveArgs {
            max_width: 60.0,
            font_family: WriterFontFamily::Mincho,
            font_size_px: 22.0,
            font_weight: 0,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            dir: CursorMoveDirection::Up,
        },
        &mut fonts,
    );
    let mut reference_fonts = TestTextMeasurer;
    let expected = reference_move_horizontal(
        horizontal_text,
        horizontal_buf.cursor(),
        60.0,
        22.0,
        CursorMoveDirection::Up,
        |cluster| reference_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0),
    );
    assert_eq!(actual, expected);
    assert_ne!(actual, 0, "the final line must not be skipped");
}

#[test]
fn scripted_cross_block_edits_and_history_fallback_stay_bit_equivalent() {
    let text = (0..300)
        .map(|idx| format!("{idx:03}-あいうえお-ABC/def/gh\n"))
        .collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    let mut seed = 0x4D4F_4D4F_4A49u64;
    let replacements = ["挿", "\n", "XYZ", "\r\n", "", "。", "\r"];
    for step in 0..72 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let len = buf.byte_len();
        let start = (seed as usize) % (len + 1);
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let span = (seed as usize) % 400;
        let end = (start + span).min(len);
        let replacement = replacements[step % replacements.len()];
        buf.replace_range(
            start.min(end),
            start.max(end),
            replacement,
            None,
            None,
            DocumentEditKind::Atomic,
        );
        if step % 9 == 4 {
            assert!(buf.undo());
            assert!(buf.redo());
        }
        cache.sync_with_buffer(&buf);
        let full_text = buf.to_string_full();
        assert_eq!(
            cache.total_paras(),
            scan_paragraph_span(&full_text, true).len(),
            "paragraph count diverged at scripted step {step}"
        );
        assert_vertical_matches(&mut cache, &buf, 7);
        if step % 12 == 0 {
            assert_horizontal_matches(&mut cache, &buf, 110.0);
        }
    }

    // Exceed the 64-entry edit window before the next synchronization; the
    // cache must take its full-rebuild fallback and still match exactly.
    for _ in 0..70 {
        buf.insert("x");
    }
    assert_vertical_matches(&mut cache, &buf, 7);
    buf.set_text("新しい\r\n文書\r", None, true);
    assert_vertical_matches(&mut cache, &buf, 7);
    assert_horizontal_matches(&mut cache, &buf, 110.0);
}

#[test]
fn lone_cr_seams_match_full_layout_after_incremental_edits() {
    for (initial, start, end, replacement) in [
        ("a\rb", 2, 2, "\n"),
        ("a\r\nb", 1, 2, ""),
        ("a\r\nb", 2, 3, ""),
    ] {
        let mut buf = WriterDocumentBuffer::new(initial);
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(3));
        cache.sync_with_buffer(&buf);
        buf.replace_range(
            start,
            end,
            replacement,
            None,
            None,
            DocumentEditKind::Atomic,
        );
        cache.sync_with_buffer(&buf);
        assert_vertical_matches(&mut cache, &buf, 3);
        assert_horizontal_matches(&mut cache, &buf, 60.0);
    }
}

#[test]
fn merged_nonoverlapping_edit_batch_matches_full_layout() {
    let text = (0..20)
        .map(|idx| {
            let ending = match idx % 3 {
                0 => "\r\n",
                1 => "\n",
                _ => "\r",
            };
            format!("p{idx:02}abcdef{ending}")
        })
        .collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    cache.set_layout_key(LayoutKey::vertical(4));
    cache.sync_with_buffer(&buf);

    let replacements = ["X", "", "挿入", "\n", "\r\n", "YZ"];
    for step in 0..12 {
        let needle = format!("p{step:02}");
        let start = buf.to_string_full().find(&needle).unwrap();
        buf.replace_range(
            start,
            start + needle.len(),
            replacements[step % replacements.len()],
            None,
            None,
            DocumentEditKind::Atomic,
        );
    }
    assert_eq!(buf.edit_version(), 12);
    cache.sync_with_buffer(&buf);
    assert_vertical_matches(&mut cache, &buf, 4);
    assert_horizontal_matches(&mut cache, &buf, 90.0);
}

#[test]
fn disjoint_head_and_tail_edits_preserve_middle_paragraph_entries() {
    let text = (0..600)
        .map(|idx| format!("段落{idx:03} abcdef\n"))
        .collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    cache.set_layout_key(LayoutKey::vertical(5));
    cache.sync_with_buffer(&buf);
    let mut fonts = TestTextMeasurer;
    while cache.has_unmeasured() {
        cache.refine_batch_buf(&buf, &mut fonts, 256, Duration::from_secs(60));
    }

    let sampled = [1usize, 250, 499, 501, 599];
    let before: Vec<ParagraphInfo> = sampled
        .iter()
        .map(|&idx| cache.paragraph_info(LayoutParaIdx(idx)).unwrap())
        .collect();
    assert!(before.iter().all(|info| info.is_exact));

    // One edit in paragraph 0 and one in paragraph 500, synced in
    // a single batch: the untouched middle must not be rescanned.
    let first = buf.to_string_full().find("段落000").unwrap();
    buf.replace_range(
        first,
        first + "段".len(),
        "X",
        None,
        None,
        DocumentEditKind::Atomic,
    );
    let last = buf.to_string_full().find("段落500").unwrap();
    buf.replace_range(
        last,
        last + "段".len(),
        "X",
        None,
        None,
        DocumentEditKind::Atomic,
    );
    cache.sync_with_buffer(&buf);

    for (idx, old) in sampled.iter().zip(before.iter()) {
        let info = cache.paragraph_info(LayoutParaIdx(*idx)).unwrap();
        assert_eq!(info.para_id, old.para_id, "para {idx} id must be preserved");
        assert!(info.is_exact, "para {idx} must stay exact");
        // Paragraph 0 shrank by 2 bytes ("段" -> "X"), and so did
        // paragraph 500: starts shift by -2, or -4 after para 500.
        let delta = if *idx > 500 { 4 } else { 2 };
        assert_eq!(info.para_start_byte, old.para_start_byte - delta);
    }
    assert_vertical_matches(&mut cache, &buf, 5);
}

#[test]
fn layout_key_changes_preserve_paragraph_ids_and_anchor_resolution() {
    let text = (0..300)
        .map(|idx| format!("段落{idx:03} abcdef\n"))
        .collect::<String>();
    let buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    cache.set_layout_key(LayoutKey::vertical(5));
    cache.sync_with_buffer(&buf);
    let indices = [0, 63, 127, 128, 255, 299].map(LayoutParaIdx);
    let anchors: Vec<ViewportAnchor> = indices
        .into_iter()
        .map(|para_idx| {
            let info = cache.paragraph_info(para_idx).unwrap();
            ViewportAnchor {
                para_id: info.para_id,
                para_idx_hint: para_idx,
                local_unit: 0,
            }
        })
        .collect();

    for key in [
        LayoutKey::vertical(2),
        LayoutKey::horizontal(90.0, WriterFontFamily::Mincho, 20.0, 0),
        LayoutKey::vertical(9),
    ] {
        cache.set_layout_key(key);
        for (para_idx, anchor) in indices.into_iter().zip(anchors.iter().copied()) {
            assert_eq!(
                cache.paragraph_info(para_idx).unwrap().para_id,
                anchor.para_id
            );
            let (start, resolved) = cache.resolve_anchor(anchor).unwrap();
            assert_eq!(resolved.para_id, anchor.para_id);
            assert_eq!(resolved.para_idx_hint, para_idx);
            assert_eq!(
                start,
                cache.paragraph_info(para_idx).unwrap().para_start_unit
            );
        }
    }
}

#[test]
fn vertical_left_right_crosses_columns_and_paragraphs_without_fonts() {
    // Fresh caches (no font engine ever supplied) must resolve both
    // the within-paragraph column moves and the cross-paragraph moves
    // exactly like the full-text reference.
    let text = "abcdef\nxy\nz";
    for cursor in grapheme_boundaries(text) {
        for key in [CursorMoveDirection::Left, CursorMoveDirection::Right] {
            let buf = {
                let mut buf = WriterDocumentBuffer::new(text);
                buf.move_cursor(cursor, false);
                buf
            };
            let mut cache = PaneLayoutCache::new();
            let actual = cache.move_cursor_vertical_rl(&buf, 2, DEFAULT_RUBY_SCALE_PERMILLE, key);
            let expected = reference_move_vertical(text, cursor, 2, key);
            assert_eq!(actual, expected, "cursor={cursor} key={key:?}");
        }
    }
    // Explicit cross-paragraph spot check: in vertical RL, Right from
    // the first column of paragraph 2 moves backward to the last
    // column of paragraph 1.
    let mut buf = WriterDocumentBuffer::new(text);
    buf.move_cursor("abcdef\n".len(), false);
    let mut cache = PaneLayoutCache::new();
    let crossed_back = cache.move_cursor_vertical_rl(
        &buf,
        3,
        DEFAULT_RUBY_SCALE_PERMILLE,
        CursorMoveDirection::Right,
    );
    assert_eq!(
        crossed_back,
        reference_move_vertical(text, buf.cursor(), 3, CursorMoveDirection::Right)
    );
    assert_ne!(crossed_back, 0, "the final column must not be skipped");
}

#[test]
fn bounded_lru_retains_one_oversized_paragraph() {
    let text = "あ".repeat(MAX_CACHED_ITEMS + 100);
    let buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    prepare_vertical(&mut cache, &buf, 3);
    let mut fonts = TestTextMeasurer;
    cache.ensure_paragraph_layout_buf(&buf, LayoutParaIdx(0), &mut fonts);
    assert_eq!(cache.cached_paragraph_count(), 1);
}

#[test]
fn sync_and_prepare_defers_large_byte_short_paragraph_document() {
    let para = "あ".repeat(7_000); // 21,000 bytes each -> 42,001 bytes total (> 32 KiB)
    let text = format!("{para}\n{para}");
    assert!(text.len() > SHORT_DOCUMENT_MAX_BYTES);
    let buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    let mut fonts = TestTextMeasurer;
    let key = LayoutKey::horizontal(480.0, WriterFontFamily::Mincho, 22.0, 0);

    cache.sync_and_prepare(&buf, key, &mut fonts);
    assert_eq!(cache.total_paras(), 2);
    assert!(
        cache.has_unmeasured(),
        "short-paragraph document exceeding SHORT_DOCUMENT_MAX_BYTES must not block synchronously"
    );

    while cache.has_unmeasured() {
        cache.refine_batch_buf(&buf, &mut fonts, 2, Duration::from_secs(60));
    }
    assert!(!cache.has_unmeasured());
}

#[test]
fn cursor_movement_with_writer_typography_keeps_paragraph_lru_warm() {
    use crate::kernel::{RectF, WritingDirection};
    use crate::writer::viewport::{BodyGeometry, BodyInsets, WriterTypography};

    let text = "一行目のテキストです。\n二行目のテキストです。\n三行目のテキストです。";
    let body_rect = RectF::new(0.0, 0.0, 800.0, 600.0);
    let mut fonts = TestTextMeasurer;

    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let typography = WriterTypography::new(direction, WriterFontFamily::Mincho, 24.0, 0);
        let geometry = BodyGeometry::compute(body_rect, typography, BodyInsets::DEFAULT);
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor(0, false);
        let mut cache = PaneLayoutCache::new();
        cache.sync_and_prepare(&buf, geometry.layout_key, &mut fonts);
        for p in 0..cache.total_paras() {
            let _ = cache.ensure_paragraph_layout_buf(&buf, LayoutParaIdx(p), &mut fonts);
        }
        let warm_count = cache.cached_paragraph_count();
        let warm_computations = cache.layout_computations();
        assert_eq!(warm_count, 3);

        match direction {
            WritingDirection::VerticalRl => {
                let target = cache.move_cursor_vertical_rl(
                    &buf,
                    geometry.rows_per_col,
                    typography.ruby_scale_permille,
                    CursorMoveDirection::Left,
                );
                assert!(target > 0);
            }
            WritingDirection::Horizontal => {
                let target = cache.move_cursor_horizontal(
                    &buf,
                    HorizontalCursorMoveArgs {
                        max_width: geometry.max_width,
                        font_family: typography.family,
                        font_size_px: typography.font_size_px,
                        font_weight: typography.weight_level,
                        ruby_scale_permille: typography.ruby_scale_permille,
                        dir: CursorMoveDirection::Down,
                    },
                    &mut fonts,
                );
                assert!(target > 0);
            }
        }
        assert_eq!(cache.cached_paragraph_count(), warm_count);
        assert_eq!(cache.layout_computations(), warm_computations);
        assert_eq!(cache.layout_key(), Some(geometry.layout_key));
    }
}

#[test]
fn estimate_units_excludes_explicit_ruby_markup_and_reading_bytes() {
    use super::super::index::{estimate_units, scan_paragraph_span};

    let raw = "｜漢字《かんじかんじかんじかんじかんじ》｜東京《とうきょうとうきょうとうきょう》";
    let parts = scan_paragraph_span(raw, true);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].visible_body_bytes, "漢字東京".len());

    let ruby_key = LayoutKey::vertical(4);
    let plain_key = ruby_key.with_ruby_scale(None);
    assert_eq!(
        estimate_units(
            parts[0].byte_len,
            parts[0].visible_body_bytes,
            parts[0].nl_len,
            ruby_key
        ),
        1
    );
    assert!(
        estimate_units(
            parts[0].byte_len,
            parts[0].visible_body_bytes,
            parts[0].nl_len,
            plain_key
        ) > 1
    );
}

#[test]
fn scan_paragraph_span_excludes_ruby_markup_across_all_line_break_styles() {
    use super::super::index::scan_paragraph_span;
    use crate::writer::inline_text::project_paragraph;

    let text = "｜漢《かん》｜字《じ》\r\n｜A《》｜B《あ》\r｜漢《｜字《じ》\n｜H\rX\r\n";
    let parts = scan_paragraph_span(text, true);
    let bodies_and_nl = [
        ("｜漢《かん》｜字《じ》", 2u8),
        ("｜A《》｜B《あ》", 1),
        ("｜漢《｜字《じ》", 1),
        ("｜H", 1),
        ("X", 2),
        ("", 0),
    ];
    assert_eq!(parts.len(), bodies_and_nl.len());
    for (part, (body, nl_len)) in parts.iter().zip(bodies_and_nl) {
        assert_eq!(part.nl_len, nl_len, "body={body:?}");
        assert_eq!(part.byte_len, body.len() + nl_len as usize, "body={body:?}");
        assert_eq!(
            part.visible_body_bytes,
            project_paragraph(body).visible_base_text().len(),
            "body={body:?}"
        );
    }
}

#[test]
fn typeset_profile_zh_tw_disables_hanging_punctuation_in_live_window() {
    use crate::kernel::{RectF, WritingDirection};
    use crate::writer::cjk_rules::{TYPESET_PROFILE_JA, TYPESET_PROFILE_ZH_TW};
    use crate::writer::viewport::{
        prepare_visible_window, BodyInsets, WindowPrepInput, WriterTypography, WriterViewport,
    };

    let buf = WriterDocumentBuffer::new("あいうえ。");
    let font_size_px = 40.0;
    let cell_step_y = font_size_px * TYPESET_PROFILE_JA.metrics.vertical_cell_step_ratio;
    let insets = BodyInsets::DEFAULT;
    let bounds_h = 4.0 * cell_step_y + 1.0;
    assert_eq!(insets.vertical_rows_per_col(bounds_h, font_size_px), 4);
    let body_rect = RectF::new(0.0, 0.0, 600.0, bounds_h + insets.top + insets.bottom);

    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let mut measurer = TestTextMeasurer;

    let ja_typography = WriterTypography::new(
        WritingDirection::VerticalRl,
        WriterFontFamily::Mincho,
        font_size_px,
        0,
    )
    .with_profile(TYPESET_PROFILE_JA);
    let ja_win = prepare_visible_window(
        &mut viewport,
        &mut cache,
        &mut measurer,
        &WindowPrepInput {
            body_rect,
            insets,
            typography: ja_typography,
            buf: &buf,
            inline: None,
            phantom_gap: None,
        },
    );
    assert_eq!(cache.layout_key().unwrap().policy.max_hanging_chars, 1);
    assert_eq!(
        ja_win
            .paragraph_layout(&cache, LayoutParaIdx(0))
            .visual_units,
        1,
        "JA profile hangs trailing period on row 4 inside a single column"
    );

    let zh_typography = ja_typography.with_profile(TYPESET_PROFILE_ZH_TW);
    let zh_win = prepare_visible_window(
        &mut viewport,
        &mut cache,
        &mut measurer,
        &WindowPrepInput {
            body_rect,
            insets,
            typography: zh_typography,
            buf: &buf,
            inline: None,
            phantom_gap: None,
        },
    );
    assert_eq!(cache.layout_key().unwrap().policy.max_hanging_chars, 0);
    assert_eq!(
        zh_win
            .paragraph_layout(&cache, LayoutParaIdx(0))
            .visual_units,
        2,
        "ZH_TW profile disables hanging punctuation and pushes the period to column 2"
    );
}
