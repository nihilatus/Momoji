use super::*;
use crate::kernel::{ImeRenderState, WriterFontFamily, WritingDirection};
use crate::render::font::ResolvedGlyph;
use crate::writer::viewport::{
    max_carry_units_for_page, resolve_cached_start_unit, AutoFollowTarget,
};
use crate::writer::{
    horizontal_line_baseline_y, place_horizontal, place_vertical, prepare_visible_window,
    vertical_col_center_x, BodyInsets, InlineOverlayInput, LayoutKey, LayoutParaIdx,
    PhantomDeletionGap, PhantomLayoutView, WindowPrepInput, DEFAULT_RUBY_SCALE_PERMILLE,
    DEFAULT_TYPESET_METRICS,
};
use std::borrow::Cow;

fn inline_from_ime(ime: &ImeRenderState) -> Option<InlineOverlayInput<'_>> {
    ime.is_composing().then_some(InlineOverlayInput {
        text: &ime.inline_text,
        cursor_byte: ime.inline_cursor_byte,
        clause_spans: ime.clause_spans.as_slice(),
    })
}

struct TestFrameInput<'a> {
    typography: WriterTypography,
    model: &'a WriterRenderModel<'a>,
    buf: &'a WriterDocumentBuffer,
    ime: &'a ImeRenderState,
    phantom_gap: Option<&'a PhantomDeletionGap>,
    diff: Option<&'a PreparedDiffMarks>,
}

fn prep_and_render_screen(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    input: &TestFrameInput<'_>,
) -> BodyRenderOutput {
    let body_rect = RectF::new(
        0.0,
        0.0,
        canvas.width as f32,
        canvas.height as f32 - STATUS_BAR_HEIGHT,
    );
    let inline = inline_from_ime(input.ime);
    let window = prepare_visible_window(
        viewport,
        cache,
        fonts,
        &WindowPrepInput {
            body_rect,
            insets: BodyInsets::DEFAULT,
            typography: input.typography,
            buf: input.buf,
            inline,
            phantom_gap: input.phantom_gap,
        },
    );
    let frame = PreparedScreenFrame {
        pane: PreparedPaneFrame {
            window: &window,
            buf: input.buf,
            cache,
            diff: input.diff,
        },
        viewport,
        model: input.model,
    };
    render_writer_screen(canvas, fonts, &frame)
}

fn render_vertical_sample(fonts: &mut SwashFontEngine, text: &str) -> GrayCanvas {
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut viewport = WriterViewport::default();
    let mut buf = WriterDocumentBuffer::new(text);
    buf.move_cursor(text.len(), false);
    let metrics = buf.text_metrics();
    let model = WriterRenderModel {
        file_name: "draft.txt",
        doc_dirty: false,
        committed_char_count: metrics.visible_grapheme_count,
        committed_genko_cells: metrics.genko_cells,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 90,
        is_charging: false,
        bt_keyboard_connected: true,
        status_notice: None,
        show_candidate_bar: false,
        candidates: &[],
        selected_candidate_index: 0,
    };
    let idle = idle_ime();
    let mut cache = PaneLayoutCache::new();
    prep_and_render_screen(
        &mut canvas,
        fonts,
        &mut viewport,
        &mut cache,
        &TestFrameInput {
            typography: WriterTypography {
                direction: WritingDirection::VerticalRl,
                family: WriterFontFamily::Mincho,
                font_size_px: 44.0,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            model: &model,
            buf: &buf,
            ime: &idle,
            phantom_gap: None,
            diff: None,
        },
    );
    canvas
}

fn idle_ime() -> ImeRenderState {
    use crate::kernel::ImePhase;
    ImeRenderState {
        phase: ImePhase::Idle,
        inline_text: String::new(),
        inline_cursor_byte: 0,
        clause_spans: Vec::new(),
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    }
}

/// Composed display text for one frame (IME inline text spliced into the
/// committed buffer), retained here for tests: the production renderer
/// composes transient overlays per paragraph instead of materializing a
/// whole-document snapshot, so `writer` no longer depends on IME state.
struct ComposedDisplaySnapshot<'a> {
    display_text: Cow<'a, str>,
    display_cursor_byte: usize,
    clause_spans: Vec<crate::writer::AbsoluteClauseSpan>,
    selection_start_byte: Option<usize>,
    selection_end_byte: Option<usize>,
}

fn build_display_snapshot<'a>(
    buf: &'a WriterDocumentBuffer,
    ime: &ImeRenderState,
) -> ComposedDisplaySnapshot<'a> {
    if !ime.is_composing() {
        let (sel_s, sel_e) = match buf.selection_range() {
            Some((s, e)) => (Some(s), Some(e)),
            None => (None, None),
        };
        return ComposedDisplaySnapshot {
            display_text: buf.text(),
            display_cursor_byte: buf.cursor(),
            clause_spans: Vec::new(),
            selection_start_byte: sel_s,
            selection_end_byte: sel_e,
        };
    }

    let insert_at = buf.cursor();
    let mut display = String::with_capacity(buf.byte_len() + ime.inline_text.len());
    display.push_str(&buf.slice_cow(0..insert_at));
    display.push_str(&ime.inline_text);
    display.push_str(&buf.slice_cow(insert_at..buf.byte_len()));

    let spans = ime
        .clause_spans
        .iter()
        .map(|s| crate::writer::AbsoluteClauseSpan {
            start_byte: insert_at + s.start_byte,
            end_byte: insert_at + s.end_byte,
            is_focused: s.is_focused,
        })
        .collect();

    ComposedDisplaySnapshot {
        display_text: Cow::Owned(display),
        display_cursor_byte: insert_at + ime.inline_cursor_byte,
        clause_spans: spans,
        selection_start_byte: None,
        selection_end_byte: None,
    }
}

#[test]
fn display_snapshot_borrows_when_idle_and_owns_when_composing() {
    use crate::kernel::{ImePhase, InlineClauseSpan};

    let mut buf = WriterDocumentBuffer::new("あいうえお");
    buf.move_cursor("あ".len(), false);
    buf.move_cursor("あい".len(), true);

    let idle_ime = ImeRenderState {
        phase: ImePhase::Idle,
        inline_text: String::new(),
        inline_cursor_byte: 0,
        clause_spans: Vec::new(),
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    };
    let idle_snap = build_display_snapshot(&buf, &idle_ime);
    assert!(matches!(idle_snap.display_text, Cow::Borrowed(_)));
    assert!(std::ptr::eq(
        idle_snap.display_text.as_ptr(),
        buf.text().as_ptr()
    ));
    assert_eq!(idle_snap.selection_start_byte, Some("あ".len()));
    assert_eq!(idle_snap.selection_end_byte, Some("あい".len()));

    buf.clear_selection();
    buf.move_cursor("あ".len(), false);
    let composing_ime = ImeRenderState {
        phase: ImePhase::InlineConvert,
        inline_text: "漢字".to_string(),
        inline_cursor_byte: "漢字".len(),
        clause_spans: vec![InlineClauseSpan {
            start_byte: 0,
            end_byte: "漢字".len(),
            is_focused: true,
        }],
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    };
    let comp_snap = build_display_snapshot(&buf, &composing_ime);
    assert!(matches!(comp_snap.display_text, Cow::Owned(_)));
    assert_eq!(comp_snap.display_text.as_ref(), "あ漢字いうえお");
    assert_eq!(comp_snap.display_cursor_byte, "あ漢字".len());
    assert_eq!(
        comp_snap.clause_spans,
        vec![crate::writer::AbsoluteClauseSpan {
            start_byte: "あ".len(),
            end_byte: "あ漢字".len(),
            is_focused: true,
        }]
    );
    assert_eq!(comp_snap.selection_start_byte, None);
    assert_eq!(comp_snap.selection_end_byte, None);
}

/// Direct invariants: the composed display text (IME snapshot + phantom view,
/// from `writer/layout/model.rs`) determines the exact total units and cursor
/// page start that the cached renderer must reproduce, and its body must
/// actually paint the cursor / clause marks.
fn assert_cached_transient_matches_composed_layout(
    direction: WritingDirection,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    phantom_gap: Option<&PhantomDeletionGap>,
) {
    let snapshot = build_display_snapshot(buf, ime);
    let layout_view = PhantomLayoutView::build(
        snapshot.display_text.as_ref(),
        snapshot.display_cursor_byte,
        phantom_gap,
    );
    let composed = layout_view.layout_content.as_ref();
    let layout_cursor = layout_view.layout_cursor_byte;
    // Canvas 420x360 at 22px: body height 360 - 64 - (48 + 76) = 172.
    let (expected_total, expected_cursor_unit, units_per_page) = match direction {
        WritingDirection::VerticalRl => {
            let rows_per_col = (172.0f32
                / (22.0 * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio))
                .floor()
                .max(1.0) as usize;
            let placement = place_vertical(composed, rows_per_col);
            let per_page = (276.0f32 / (22.0 * DEFAULT_TYPESET_METRICS.vertical_col_step_ratio))
                .floor()
                .max(1.0) as usize;
            (
                placement.total_cols,
                placement.stop_cols[layout_cursor],
                per_page,
            )
        }
        WritingDirection::Horizontal => {
            let mut measure_fonts = SwashFontEngine::empty();
            let placement = place_horizontal(composed, 276.0, 22.0, |cluster| {
                measure_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
            });
            let per_page = (172.0f32 / (22.0 * DEFAULT_TYPESET_METRICS.horizontal_line_step_ratio))
                .floor()
                .max(1.0) as usize;
            (
                placement.total_lines,
                placement.stop_lines[layout_cursor],
                per_page,
            )
        }
    };
    let expected_start = if expected_cursor_unit >= units_per_page {
        expected_cursor_unit - units_per_page + 1
    } else {
        0
    };

    let metrics = buf.text_metrics();
    let model = WriterRenderModel {
        file_name: "pixel.txt",
        doc_dirty: true,
        committed_char_count: metrics.visible_grapheme_count,
        committed_genko_cells: metrics.genko_cells,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 88,
        is_charging: false,
        bt_keyboard_connected: true,
        status_notice: None,
        show_candidate_bar: ime.show_candidate_bar(),
        candidates: &ime.active_candidates,
        selected_candidate_index: ime.selected_candidate_index,
    };
    let mut canvas = GrayCanvas::new(420, 360);
    let mut viewport = WriterViewport::default();
    let mut fonts = SwashFontEngine::empty();
    let mut cache = PaneLayoutCache::new();
    prep_and_render_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut cache,
        &TestFrameInput {
            typography: WriterTypography {
                direction,
                family: WriterFontFamily::Mincho,
                font_size_px: 22.0,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            model: &model,
            buf,
            ime,
            phantom_gap,
            diff: None,
        },
    );
    assert_eq!(
        viewport.total_units(),
        expected_total.max(expected_cursor_unit + 1),
        "total units mismatch for composed {composed:?}: {direction:?}"
    );
    assert_eq!(
        viewport.displayed_start_unit(),
        expected_start,
        "displayed start mismatch for composed {composed:?}: {direction:?}"
    );
    let body_len = (360 - STATUS_BAR_HEIGHT as usize) * 420;
    assert!(
        canvas.pixels[..body_len].iter().any(|&p| p != 0xFF),
        "transient body painted nothing for composed {composed:?}: {direction:?}"
    );
}

#[test]
fn single_paragraph_ime_and_phantom_overlays_match_composed_layout() {
    use crate::kernel::{ImePhase, InlineClauseSpan};

    let text = "あいう。\nえおかっ、！？ supercalifragilisticexpialidocious\n末尾";
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        for phase in [
            ImePhase::PreEdit,
            ImePhase::InlineConvert,
            ImePhase::CandidateBar,
        ] {
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor("あいう。\nえお".len(), false);
            let candidates = if phase == ImePhase::CandidateBar {
                vec![ImeCandidate {
                    surface: "変換".into(),
                    reading: "へんかん".into(),
                    note: Some("テスト".into()),
                    is_learned: false,
                }]
            } else {
                Vec::new()
            };
            let ime = ImeRenderState {
                phase,
                inline_text: "変換かな".into(),
                inline_cursor_byte: "変換".len(),
                clause_spans: vec![
                    InlineClauseSpan {
                        start_byte: 0,
                        end_byte: "変換".len(),
                        is_focused: true,
                    },
                    InlineClauseSpan {
                        start_byte: "変換".len(),
                        end_byte: "変換かな".len(),
                        is_focused: false,
                    },
                ],
                active_candidates: candidates,
                selected_candidate_index: 0,
            };
            assert_cached_transient_matches_composed_layout(direction, &buf, &ime, None);
        }

        let mut buf = WriterDocumentBuffer::new("あいう。\nえおかっ、！？\n末尾");
        buf.move_cursor("あいう。\nえ".len(), false);
        let gap = PhantomDeletionGap {
            anchor_byte: "あ".len(),
            hidden_text: "ＸＹＺＱ".into(),
            cursor_at_gap_end: false,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &idle_ime(), Some(&gap));

        let mut selected = WriterDocumentBuffer::new(text);
        selected.move_cursor("あいう".len(), false);
        selected.move_cursor("あいう。\nえおか".len(), true);
        assert_cached_transient_matches_composed_layout(direction, &selected, &idle_ime(), None);
    }
}

fn render_cached_only(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    direction: WritingDirection,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    cache: &mut PaneLayoutCache,
) {
    let metrics = buf.text_metrics();
    let model = WriterRenderModel {
        file_name: "long.txt",
        doc_dirty: false,
        committed_char_count: metrics.visible_grapheme_count,
        committed_genko_cells: metrics.genko_cells,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 100,
        is_charging: true,
        bt_keyboard_connected: false,
        status_notice: None,
        show_candidate_bar: false,
        candidates: &[],
        selected_candidate_index: 0,
    };
    prep_and_render_screen(
        canvas,
        fonts,
        viewport,
        cache,
        &TestFrameInput {
            typography: WriterTypography {
                direction,
                family: WriterFontFamily::Mincho,
                font_size_px: 22.0,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            model: &model,
            buf,
            ime,
            phantom_gap: None,
            diff: None,
        },
    );
}

#[test]
fn refinement_converges_without_moving_the_viewport_anchor() {
    use std::time::Duration;

    let text = (0..520)
        .map(|idx| format!("第{idx}段落 あいうえおかきくけこ\n"))
        .collect::<String>();
    let buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    let mut fonts = SwashFontEngine::empty();
    cache.set_layout_key(LayoutKey::vertical(4));
    cache.sync_with_buffer(&buf);
    assert!(cache.has_unmeasured());
    assert!(cache.total_paras() > 500);

    let target_idx = LayoutParaIdx(200);
    let target_id = cache.paragraph_info(target_idx).unwrap().para_id;
    let target_start = cache.paragraph_info(target_idx).unwrap().para_start_unit;
    let mut viewport = WriterViewport::default();
    viewport.set_manual_start_unit(target_start);
    let initial_start = resolve_cached_start_unit(
        &mut viewport,
        &cache,
        None,
        cache.total_units(),
        AutoFollowTarget {
            cursor_para_start_unit: 0,
            cursor_unit: 0,
            units_per_page: 7,
        },
    );
    assert_eq!(initial_start, target_start);
    assert_eq!(viewport.manual_anchor().unwrap().para_id, target_id);

    let mut batches = 0;
    while cache.has_unmeasured() {
        assert!(cache.refine_batch_buf(&buf, &mut fonts, 11, Duration::from_secs(60)));
        resolve_cached_start_unit(
            &mut viewport,
            &cache,
            None,
            cache.total_units(),
            AutoFollowTarget {
                cursor_para_start_unit: 0,
                cursor_unit: 0,
                units_per_page: 7,
            },
        );
        let anchor = viewport.manual_anchor().unwrap();
        assert_eq!(anchor.para_id, target_id);
        assert_eq!(
            cache.locate_para_id(target_id, anchor.para_idx_hint),
            Some(target_idx)
        );
        batches += 1;
    }
    assert!(batches > 1);
    assert_eq!(
        cache.total_units(),
        place_vertical(&buf.to_string_full(), 4).total_cols
    );
    let anchored_para = cache.locate_para_id(target_id, target_idx).unwrap();
    let expected_start = cache.paragraph_info(anchored_para).unwrap().para_start_unit;
    assert_eq!(viewport.manual_start_unit(), Some(expected_start));
}

#[test]
fn unmeasured_long_document_first_frame_stays_lazy_and_pages_to_cursor() {
    use std::time::Duration;
    let mut paragraph_starts = Vec::new();
    let mut text = String::new();
    for idx in 0..520 {
        paragraph_starts.push(text.len());
        if idx % 4 == 0 {
            text.push_str("abcdef\n");
        } else if idx % 4 == 1 {
            text.push_str(&format!(
                "第{idx}段落 {}\n",
                "あいうえおかきくけこ".repeat(3)
            ));
        } else if idx % 4 == 2 {
            text.push_str("か\u{3099}か\u{3099}か\u{3099}か\u{3099}\n");
        } else {
            text.push_str(&format!("{idx}: supercalifragilisticexpialidocious\n"));
        }
    }
    let idle = idle_ime();
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        for cursor in [paragraph_starts[250], text.len()] {
            let mut buf = WriterDocumentBuffer::new(text.clone());
            buf.move_cursor(cursor, false);
            let metrics = buf.text_metrics();
            let model = WriterRenderModel {
                file_name: "first-frame.txt",
                doc_dirty: false,
                committed_char_count: metrics.visible_grapheme_count,
                committed_genko_cells: metrics.genko_cells,
                ime_mode_badge: "あ",
                draft_focus_mode: false,
                auto_ruby_mode: false,
                battery_pct: 100,
                is_charging: true,
                bt_keyboard_connected: false,
                status_notice: None,
                show_candidate_bar: false,
                candidates: &[],
                selected_candidate_index: 0,
            };
            let mut cached_canvas = GrayCanvas::new(420, 360);
            let mut cached_viewport = WriterViewport::default();
            let mut cached_fonts = SwashFontEngine::empty();
            let mut cache = PaneLayoutCache::new();
            prep_and_render_screen(
                &mut cached_canvas,
                &mut cached_fonts,
                &mut cached_viewport,
                &mut cache,
                &TestFrameInput {
                    typography: WriterTypography {
                        direction,
                        family: WriterFontFamily::Mincho,
                        font_size_px: 22.0,
                        weight_level: 0,
                        ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                        profile: crate::writer::TYPESET_PROFILE_JA,
                    },
                    model: &model,
                    buf: &buf,
                    ime: &idle,
                    phantom_gap: None,
                    diff: None,
                },
            );
            assert!(cache.total_paras() > 500);
            assert!(
                cache.has_unmeasured(),
                "off-screen paragraphs must stay lazy"
            );
            assert!(cache.layout_computations() < cache.total_paras());

            // The lazy first frame must paint exactly the same body pixels
            // as a fully refined cache over the same buffer: estimated
            // off-screen units page the frame, but the visible window is
            // materialized exactly before drawing.
            let key = match direction {
                WritingDirection::VerticalRl => LayoutKey::vertical(6),
                WritingDirection::Horizontal => {
                    LayoutKey::horizontal(276.0, WriterFontFamily::Mincho, 22.0, 0)
                }
            };
            let mut refined_cache = PaneLayoutCache::new();
            let mut refine_fonts = SwashFontEngine::empty();
            refined_cache.set_layout_key(key);
            refined_cache.sync_with_buffer(&buf);
            while refined_cache.has_unmeasured() {
                assert!(refined_cache.refine_batch_buf(
                    &buf,
                    &mut refine_fonts,
                    512,
                    Duration::from_secs(60)
                ));
            }
            let mut refined_canvas = GrayCanvas::new(420, 360);
            let mut refined_viewport = WriterViewport::default();
            let mut refined_fonts = SwashFontEngine::empty();
            prep_and_render_screen(
                &mut refined_canvas,
                &mut refined_fonts,
                &mut refined_viewport,
                &mut refined_cache,
                &TestFrameInput {
                    typography: WriterTypography {
                        direction,
                        family: WriterFontFamily::Mincho,
                        font_size_px: 22.0,
                        weight_level: 0,
                        ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                        profile: crate::writer::TYPESET_PROFILE_JA,
                    },
                    model: &model,
                    buf: &buf,
                    ime: &idle,
                    phantom_gap: None,
                    diff: None,
                },
            );
            let body_height = cached_canvas.height - STATUS_BAR_HEIGHT as usize;
            let body_len = body_height * cached_canvas.width;
            assert!(
                cached_canvas.pixels[..body_len].iter().any(|&p| p != 0xFF),
                "first-frame body painted nothing cursor={cursor} direction={direction:?}"
            );
            assert_eq!(
                cached_canvas.pixels[..body_len],
                refined_canvas.pixels[..body_len],
                "lazy first-frame body differs from fully refined body cursor={cursor} direction={direction:?}"
            );
        }
    }
}

#[test]
fn long_document_edits_relayout_at_most_two_paragraphs_per_key() {
    use crate::kernel::ImePhase;
    use std::time::Duration;

    let text = (0..2_000)
        .map(|idx| format!("第{idx}章 {}\n", "あいうえお".repeat(10)))
        .collect::<String>();
    assert!(text.chars().count() > 100_000);
    let mut buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    let mut fonts = SwashFontEngine::empty();
    cache.set_layout_key(LayoutKey::vertical(6));
    cache.sync_with_buffer(&buf);
    while cache.has_unmeasured() {
        cache.refine_batch_buf(&buf, &mut fonts, 512, Duration::from_secs(60));
    }

    let idle = idle_ime();
    let mut observed = Vec::new();
    for para_idx in [0, 1_000, 2_000].map(LayoutParaIdx) {
        let para_start = cache.paragraph_info(para_idx).unwrap().para_start_byte;
        buf.move_cursor(para_start + "第".len(), false);
        let mut viewport = WriterViewport::default();
        let mut canvas = GrayCanvas::new(420, 360);
        render_cached_only(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            WritingDirection::VerticalRl,
            &buf,
            &idle,
            &mut cache,
        );

        let before_edit = cache.layout_computations();
        assert!(buf.insert("挿"));
        render_cached_only(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            WritingDirection::VerticalRl,
            &buf,
            &idle,
            &mut cache,
        );
        let edit_computations = cache.layout_computations() - before_edit;
        assert!(
            edit_computations <= 1,
            "para={para_idx} edit={edit_computations}"
        );

        let before_ime = cache.layout_computations();
        let composing = ImeRenderState {
            phase: ImePhase::PreEdit,
            inline_text: "かな".into(),
            inline_cursor_byte: "かな".len(),
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        render_cached_only(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            WritingDirection::VerticalRl,
            &buf,
            &composing,
            &mut cache,
        );
        // The transient paragraph is laid out directly by the overlay and is
        // intentionally not charged to the committed Tier-2 counter.
        let ime_committed_computations = cache.layout_computations() - before_ime;
        assert!(ime_committed_computations <= 2);

        let before_navigation = cache.layout_computations();
        let target = cache.move_cursor_vertical_rl(
            &buf,
            6,
            DEFAULT_RUBY_SCALE_PERMILLE,
            crate::writer::CursorMoveDirection::Left,
        );
        buf.move_cursor(target, false);
        let navigation_computations = cache.layout_computations() - before_navigation;
        assert!(navigation_computations <= 2);
        observed.push((
            para_idx,
            edit_computations,
            ime_committed_computations + 1,
            navigation_computations,
        ));
    }
    eprintln!("long-document paragraph relayout counts (para, edit, IME overlay, navigation): {observed:?}");
}

fn render_diff_pane(
    buf: &WriterDocumentBuffer,
    direction: WritingDirection,
    w: usize,
    h: usize,
    diff: Option<&PreparedDiffMarks>,
) -> GrayCanvas {
    let mut canvas = GrayCanvas::new(w, h);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let metrics = buf.text_metrics();
    let model = WriterRenderModel {
        file_name: "diff.txt",
        doc_dirty: false,
        committed_char_count: metrics.visible_grapheme_count,
        committed_genko_cells: metrics.genko_cells,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 100,
        is_charging: false,
        bt_keyboard_connected: false,
        status_notice: None,
        show_candidate_bar: false,
        candidates: &[],
        selected_candidate_index: 0,
    };
    let idle = idle_ime();
    prep_and_render_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut cache,
        &TestFrameInput {
            typography: WriterTypography {
                direction,
                family: WriterFontFamily::Mincho,
                font_size_px: 44.0,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            model: &model,
            buf,
            ime: &idle,
            phantom_gap: None,
            diff,
        },
    );
    canvas
}

#[test]
fn split_diff_rendering_paints_marks_both_directions_and_screen_shapes() {
    use crate::writer::DiffKind;
    // Each change is isolated by equal anchor paragraphs so the
    // Deleted / Modified / Inserted kinds stay distinct.
    let left_text = "共通行\n旧行\n間隔一\n変更前の文です\n間隔二\n末尾行";
    let right_text = "共通行\n間隔一\n変更後の文です\n間隔二\n新行\n末尾行";
    let left_marks = PreparedDiffMarks::new(
        LayoutParaIdx(0),
        vec![
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Deleted,
                inline_ranges: Vec::new(),
            }),
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: std::iter::once("変更".len().."変更前".len()).collect(),
            }),
            None,
            None,
        ],
    );
    let right_marks = PreparedDiffMarks::new(
        LayoutParaIdx(0),
        vec![
            None,
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: std::iter::once("変更".len().."変更後".len()).collect(),
            }),
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Inserted,
                inline_ranges: Vec::new(),
            }),
            None,
        ],
    );

    let mut left_buf = WriterDocumentBuffer::new(left_text);
    left_buf.move_cursor(0, false);
    let mut right_buf = WriterDocumentBuffer::new(right_text);
    right_buf.move_cursor(0, false);

    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
        for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
            // Right (current manuscript) pane: Deleted side has no
            // paragraph here; Modified + Inserted marks must paint.
            let with_diff = render_diff_pane(&right_buf, direction, w, h, Some(&right_marks));
            let without = render_diff_pane(&right_buf, direction, w, h, None);
            assert_ne!(
                with_diff.pixels, without.pixels,
                "right pane diff marks missing {direction:?} {w}x{h}"
            );

            // Left (baseline) pane: Deleted + Modified marks must paint.
            let with_diff = render_diff_pane(&left_buf, direction, w, h, Some(&left_marks));
            let without = render_diff_pane(&left_buf, direction, w, h, None);
            assert_ne!(
                with_diff.pixels, without.pixels,
                "left pane diff marks missing {direction:?} {w}x{h}"
            );
        }
    }

    // Single-pane rendering (no diff marks) paints the cursor/body.
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let cached = render_diff_pane(&right_buf, direction, 800, 600, None);
        let body_len = (600 - STATUS_BAR_HEIGHT as usize) * 800;
        assert!(
            cached.pixels[..body_len].iter().any(|&p| p != 0xFF),
            "single-pane body painted nothing {direction:?}"
        );
    }

    // A Modified paragraph containing a lone '\r' splits into several
    // layout paragraphs with pre-clipped inline ranges.
    let right_cr = "共通\r変更後の文です\n末尾";
    let cr_marks = PreparedDiffMarks::new(
        LayoutParaIdx(0),
        vec![
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: Vec::new(),
            }),
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: std::iter::once("変更".len().."変更後".len()).collect(),
            }),
            None,
        ],
    );
    let mut cr_buf = WriterDocumentBuffer::new(right_cr);
    cr_buf.move_cursor(0, false);
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let with_diff = render_diff_pane(&cr_buf, direction, 800, 600, Some(&cr_marks));
        let without = render_diff_pane(&cr_buf, direction, 800, 600, None);
        assert_ne!(with_diff.pixels, without.pixels, "lone-CR marks missing");
    }
}

#[test]
fn vertical_rl_preserves_nfd_kana_dakuten_and_ivs_clusters() {
    let mut fonts = SwashFontEngine::empty();
    render_vertical_sample(&mut fonts, "か\u{3099}は\u{309A}ウ\u{3099}葛\u{E0100}");

    let cached = fonts.cached_glyphs();
    for expected in [
        ResolvedGlyph {
            ch: 'が',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: 'ぱ',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: 'ヴ',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: '葛',
            variation_selector: Some('\u{E0100}'),
        },
    ] {
        assert!(cached.contains(&expected), "missing {:?}", expected);
    }
    for unexpected_base in ['か', 'は', 'ウ'] {
        assert!(!cached.contains(&ResolvedGlyph {
            ch: unexpected_base,
            variation_selector: None,
        }));
    }

    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let fonts_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/momoji-assets")
        .join("fonts");
    let serif_path = fonts_dir.join("NotoSerifJP-VF.ttf");
    if serif_path.is_file() {
        let mut real_nfd = SwashFontEngine::load_from_dir(&fonts_dir);
        let mut real_nfc = SwashFontEngine::load_from_dir(&fonts_dir);
        let mut real_stripped = SwashFontEngine::load_from_dir(&fonts_dir);

        let canvas_nfd = render_vertical_sample(&mut real_nfd, "か\u{3099}は\u{309A}ウ\u{3099}");
        let canvas_nfc = render_vertical_sample(&mut real_nfc, "がぱヴ");
        let canvas_stripped = render_vertical_sample(&mut real_stripped, "かはウ");

        assert_eq!(canvas_nfd.pixels, canvas_nfc.pixels);
        assert_ne!(canvas_nfd.pixels, canvas_stripped.pixels);
    } else if require_real_assets {
        panic!(
                "required real asset is missing: {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                serif_path.display()
            );
    }
}

fn composing_ime(inline: &str, inline_cursor_byte: usize) -> ImeRenderState {
    use crate::kernel::ImePhase;
    ImeRenderState {
        phase: ImePhase::PreEdit,
        inline_text: inline.into(),
        inline_cursor_byte,
        clause_spans: Vec::new(),
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    }
}

#[test]
fn transient_ime_line_endings_match_composed_layout() {
    use crate::kernel::InlineClauseSpan;
    let text = "あいう。\nえおかっ、！？\n末尾行です";
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        for inline in [
            "変換\nかな",
            "変換\r\nかな",
            "変換\rかな",
            "変換\n\nかな",
            "変換\n",
            "\nかな",
        ] {
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor("あいう。\nえお".len(), false);
            let mut ime = composing_ime(inline, inline.len());
            ime.clause_spans = vec![InlineClauseSpan {
                start_byte: 0,
                end_byte: inline.len(),
                is_focused: true,
            }];
            assert_cached_transient_matches_composed_layout(direction, &buf, &ime, None);
        }
        // IME cursor at the insertion start, before any inline cluster.
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あいう。\nえお".len(), false);
        let mut ime = composing_ime("変換\nかな", 0);
        ime.clause_spans = vec![InlineClauseSpan {
            start_byte: 0,
            end_byte: "変換\nかな".len(),
            is_focused: true,
        }];
        assert_cached_transient_matches_composed_layout(direction, &buf, &ime, None);
    }
}

#[test]
fn transient_phantom_line_endings_match_composed_layout() {
    let text = "あいう。\nえおかっ、！？\n末尾行です。\n最後の一行です";
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        for (hidden, at_end) in [
            ("ＸＹ\nＺＱ", false),
            ("ＸＹ\nＺＱ", true),
            ("ＸＹ\r\nＺＱ", false),
            ("ＸＹ\rＺＱ", true),
            ("ＸＹ\n\nＺＱ", false),
            ("ＸＹ\n", true),
        ] {
            let anchor = "あいう。\nえ".len();
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor(anchor, false);
            let gap = PhantomDeletionGap {
                anchor_byte: anchor,
                hidden_text: hidden.into(),
                cursor_at_gap_end: at_end,
            };
            assert_cached_transient_matches_composed_layout(
                direction,
                &buf,
                &idle_ime(),
                Some(&gap),
            );
        }
        // Committed cursor located after the gap anchor.
        let anchor = "あいう。\nえ".len();
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あいう。\nえおか".len(), false);
        let gap = PhantomDeletionGap {
            anchor_byte: anchor,
            hidden_text: "ＸＹ\nＺＱ".into(),
            cursor_at_gap_end: false,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &idle_ime(), Some(&gap));

        // Multi-line phantom deep in a long document (paging through the
        // virtual units of the patched paragraph).
        let mut long = String::new();
        let mut para60_start = 0usize;
        for idx in 0..120 {
            if idx == 60 {
                para60_start = long.len();
            }
            long.push_str(&format!("第{idx}段落 あいうえおかきくけこさしす\n"));
        }
        let anchor = para60_start + "第60段落 あ".len();
        let mut buf = WriterDocumentBuffer::new(long);
        buf.move_cursor(anchor, false);
        let gap = PhantomDeletionGap {
            anchor_byte: anchor,
            hidden_text: "ＸＹ\nＺＱ".into(),
            cursor_at_gap_end: true,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &idle_ime(), Some(&gap));
    }
}

#[test]
fn transient_combined_ime_and_phantom_match_composed_layout() {
    // Clause spans are intentionally empty in the combined cases: this test
    // checks total-unit and cursor-position parity against the flat
    // composed-text helper, while patch-local clause spans are tested
    // separately.
    let text = "あいう。\nえおかっ、！？\n末尾行です";
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        // Same paragraph, cursor == gap anchor (the realistic backspace path).
        for (inline, hidden, at_end, inline_cursor) in [
            ("変換かな", "ＸＹＺ", false, "変換かな".len()),
            ("変換\nかな", "ＸＹＺ", true, "変換\nかな".len()),
            ("変換かな", "ＸＹ\nＺＱ", false, 0),
            ("変換\r\nかな", "ＸＹ\rＺ", true, "変換\r\n".len()),
        ] {
            let anchor = "あいう。\nえ".len();
            let mut buf = WriterDocumentBuffer::new(text);
            buf.move_cursor(anchor, false);
            let ime = composing_ime(inline, inline_cursor);
            let gap = PhantomDeletionGap {
                anchor_byte: anchor,
                hidden_text: hidden.into(),
                cursor_at_gap_end: at_end,
            };
            assert_cached_transient_matches_composed_layout(direction, &buf, &ime, Some(&gap));
        }
        // Same paragraph, IME insertion before the gap anchor.
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あいう。\nえ".len(), false);
        let ime = composing_ime("変換かな\n変換", "変換かな\n変換".len());
        for at_end in [false, true] {
            let gap = PhantomDeletionGap {
                anchor_byte: "あいう。\nえおかっ".len(),
                hidden_text: "ＸＹＺ".into(),
                cursor_at_gap_end: at_end,
            };
            assert_cached_transient_matches_composed_layout(direction, &buf, &ime, Some(&gap));
        }
        // Same paragraph, IME insertion after the gap anchor.
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あいう。\nえおかっ".len(), false);
        let ime = composing_ime("変換\nかな", "変換\nかな".len());
        let gap = PhantomDeletionGap {
            anchor_byte: "あいう。\nえ".len(),
            hidden_text: "ＸＹ\nＺＱ".into(),
            cursor_at_gap_end: false,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &ime, Some(&gap));

        // Different paragraphs: IME in paragraph 1, phantom deep in paragraph 2.
        let cross_text = "あいう。\nえおかっ、！？\n末尾行ですこれは長い二行目段落です\n最後";
        let para2_start = "あいう。\nえおかっ、！？\n".len();
        let mut buf = WriterDocumentBuffer::new(cross_text);
        buf.move_cursor("あいう。\nえ".len(), false);
        let ime = composing_ime("変換\nかな", "変換\nかな".len());
        let gap = PhantomDeletionGap {
            anchor_byte: para2_start + "末尾行ですこれは長い".len(),
            hidden_text: "ＸＹＺＱ\nＸＹ".into(),
            cursor_at_gap_end: false,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &ime, Some(&gap));

        // Different paragraphs: phantom in paragraph 1, IME in paragraph 2.
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あいう。\nえおかっ、！？\n末".len(), false);
        let ime = composing_ime("変換\nかな", "変換\nかな".len());
        let gap = PhantomDeletionGap {
            anchor_byte: "あいう。\nえ".len(),
            hidden_text: "ＸＹ\nＺＱ".into(),
            cursor_at_gap_end: true,
        };
        assert_cached_transient_matches_composed_layout(direction, &buf, &ime, Some(&gap));
    }
}

#[test]
fn transient_overlay_preserves_diff_side_bar_and_manual_anchor() {
    use crate::writer::DiffKind;
    let right_text = "共通行\n変更後の文です\n新行です\n末尾行";
    let diff_marks = PreparedDiffMarks::new(
        LayoutParaIdx(0),
        vec![
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: Vec::new(),
            }),
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: Vec::new(),
            }),
            None,
        ],
    );

    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let render = |with_diff: bool| -> (GrayCanvas, WriterViewport) {
            let mut buf = WriterDocumentBuffer::new(right_text);
            buf.move_cursor("共通行\n変更".len(), false);
            let ime = composing_ime("変換\nかな", "変換\n".len());
            let gap = PhantomDeletionGap {
                anchor_byte: "共通行\n変".len(),
                hidden_text: "ＸＹＺ".into(),
                cursor_at_gap_end: false,
            };
            let metrics = buf.text_metrics();
            let model = WriterRenderModel {
                file_name: "diff.txt",
                doc_dirty: false,
                committed_char_count: metrics.visible_grapheme_count,
                committed_genko_cells: metrics.genko_cells,
                ime_mode_badge: "あ",
                draft_focus_mode: false,
                auto_ruby_mode: false,
                battery_pct: 100,
                is_charging: false,
                bt_keyboard_connected: false,
                status_notice: None,
                show_candidate_bar: false,
                candidates: &[],
                selected_candidate_index: 0,
            };
            let mut canvas = GrayCanvas::new(800, 600);
            let mut fonts = SwashFontEngine::empty();
            let mut viewport = WriterViewport::default();
            viewport.set_manual_start_unit(0);
            let mut cache = PaneLayoutCache::new();
            prep_and_render_screen(
                &mut canvas,
                &mut fonts,
                &mut viewport,
                &mut cache,
                &TestFrameInput {
                    typography: WriterTypography {
                        direction,
                        family: WriterFontFamily::Mincho,
                        font_size_px: 22.0,
                        weight_level: 0,
                        ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                        profile: crate::writer::TYPESET_PROFILE_JA,
                    },
                    model: &model,
                    buf: &buf,
                    ime: &ime,
                    phantom_gap: Some(&gap),
                    diff: with_diff.then_some(&diff_marks),
                },
            );
            (canvas, viewport)
        };
        let (with_diff_canvas, with_diff_viewport) = render(true);
        let (without_canvas, without_viewport) = render(false);
        assert_ne!(
            with_diff_canvas.pixels, without_canvas.pixels,
            "diff side bar lost during combined transient: {direction:?}"
        );
        assert_eq!(
            with_diff_viewport.manual_anchor(),
            without_viewport.manual_anchor(),
            "manual anchor changed by diff rendering: {direction:?}"
        );
        let anchor = with_diff_viewport
            .manual_anchor()
            .expect("manual anchor must survive the transient render");
        assert_eq!(anchor.para_idx_hint, LayoutParaIdx(0));
        assert_eq!(anchor.local_unit, 0);
    }
}

/// Renders on the standard 420x360 / 22px test canvas.
fn render_probe_canvas(
    direction: WritingDirection,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    phantom_gap: Option<&PhantomDeletionGap>,
) -> GrayCanvas {
    let metrics = buf.text_metrics();
    let model = WriterRenderModel {
        file_name: "probe.txt",
        doc_dirty: false,
        committed_char_count: metrics.visible_grapheme_count,
        committed_genko_cells: metrics.genko_cells,
        ime_mode_badge: "あ",
        draft_focus_mode: false,
        auto_ruby_mode: false,
        battery_pct: 100,
        is_charging: true,
        bt_keyboard_connected: false,
        status_notice: None,
        show_candidate_bar: ime.show_candidate_bar(),
        candidates: &ime.active_candidates,
        selected_candidate_index: ime.selected_candidate_index,
    };
    let mut canvas = GrayCanvas::new(420, 360);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    prep_and_render_screen(
        &mut canvas,
        &mut fonts,
        &mut viewport,
        &mut cache,
        &TestFrameInput {
            typography: WriterTypography {
                direction,
                family: WriterFontFamily::Mincho,
                font_size_px: 22.0,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            model: &model,
            buf,
            ime,
            phantom_gap,
            diff: None,
        },
    );
    canvas
}

fn pixel_at(canvas: &GrayCanvas, x: f32, y: f32) -> u8 {
    let xi = x.round() as usize;
    let yi = y.round() as usize;
    canvas.pixels[yi * canvas.width + xi]
}

fn black_count_body(canvas: &GrayCanvas) -> usize {
    let body_len = (canvas.height - STATUS_BAR_HEIGHT as usize) * canvas.width;
    canvas.pixels[..body_len]
        .iter()
        .filter(|&&p| p == 0x00)
        .count()
}

/// Center of the glyph starting at `composed_byte` in the composed layout
/// on the 420x360 / 22px probe canvas (page start 0 for these fixtures).
fn glyph_probe_center(
    direction: WritingDirection,
    composed: &str,
    composed_byte: usize,
) -> (f32, f32) {
    match direction {
        WritingDirection::VerticalRl => {
            let rows_per_col = BodyInsets::DEFAULT.vertical_rows_per_col(172.0, 22.0);
            let placement = place_vertical(composed, rows_per_col);
            let col = placement.stop_cols[composed_byte];
            let row = placement.stop_rows[composed_byte] as f32;
            let cell_step_y = 22.0f32 * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio;
            (
                vertical_col_center_x(348.0, col, 22.0),
                64.0 + row * cell_step_y + cell_step_y * 0.5,
            )
        }
        WritingDirection::Horizontal => {
            let mut measure_fonts = SwashFontEngine::empty();
            let placement = place_horizontal(composed, 276.0, 22.0, |cluster| {
                measure_fonts.measure_text(cluster, WriterFontFamily::Mincho, 22.0, 0)
            });
            let line = placement.stop_lines[composed_byte];
            let x = placement.stop_x[composed_byte];
            let item = placement
                .placed
                .iter()
                .find(|item| item.start_byte == composed_byte)
                .expect("probe byte is a glyph start");
            let baseline_y = horizontal_line_baseline_y(64.0, line, 22.0);
            (72.0 + x + item.w * 0.5, baseline_y - 22.0 * 0.35)
        }
    }
}

#[test]
fn phantom_gap_selection_inversion_uses_committed_coordinates() {
    let text = "あいうえおかきくけこ\nさしすせそたちつてと";
    let anchor = "あ".len();
    let hidden = "ＸＹＺＱ";
    let gap = PhantomDeletionGap {
        anchor_byte: anchor,
        hidden_text: hidden.into(),
        cursor_at_gap_end: false,
    };
    // Selection: para0 `う…こ` (after the gap) through para1 `さし`.
    let sel_start = "あい".len();
    let sel_end = "あいうえおかきくけこ\nさし".len();
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor(sel_start, false);
        buf.move_cursor(sel_end, true);
        assert_eq!(buf.selection_range(), Some((sel_start, sel_end)));

        let with_gap = render_probe_canvas(direction, &buf, &idle_ime(), Some(&gap));
        let without_gap = render_probe_canvas(direction, &buf, &idle_ime(), None);
        let mut no_sel_buf = WriterDocumentBuffer::new(text);
        no_sel_buf.move_cursor(sel_end, false);
        let with_gap_no_selection =
            render_probe_canvas(direction, &no_sel_buf, &idle_ime(), Some(&gap));

        // Selected glyphs after the gap (same paragraph `え`, next
        // paragraph `し`) must be inverted in both renders at their true
        // slots; unselected neighbours (`い`, cursor glyph `す`) must not.
        let probes: [(&str, usize, bool); 4] = [
            ("え", "あいうえ".len() - "え".len(), true),
            ("し", "あいうえおかきくけこ\nさし".len() - "し".len(), true),
            ("い", "あい".len() - "い".len(), false),
            (
                "す",
                "あいうえおかきくけこ\nさしす".len() - "す".len(),
                false,
            ),
        ];
        for (label, committed_byte, selected) in probes {
            for (rendered, composed_byte) in [
                (
                    &with_gap,
                    if committed_byte >= anchor {
                        committed_byte + hidden.len()
                    } else {
                        committed_byte
                    },
                ),
                (&without_gap, committed_byte),
            ] {
                let composed = if std::ptr::eq(rendered, &with_gap) {
                    PhantomLayoutView::build(text, buf.cursor(), Some(&gap))
                        .layout_content
                        .into_owned()
                } else {
                    text.to_string()
                };
                let (x, y) = glyph_probe_center(direction, &composed, composed_byte);
                let pixel = pixel_at(rendered, x, y);
                if selected {
                    assert_eq!(
                        pixel, 0x00,
                        "selected glyph {label} not inverted {direction:?} composed_byte={composed_byte}"
                    );
                } else {
                    assert_eq!(
                        pixel, 0xFF,
                        "unselected glyph {label} wrongly inverted {direction:?} composed_byte={composed_byte}"
                    );
                }
            }
        }
        // The gap must not shift selection ink away: with-gap selection
        // paints strictly more black than the same gap without selection.
        assert!(
            black_count_body(&with_gap) > black_count_body(&with_gap_no_selection),
            "selection ink lost under phantom gap {direction:?}"
        );
    }
}

#[test]
fn phantom_hidden_glyph_slots_stay_white_while_following_selection_paints() {
    let text = "あいうえおかきくけこ";
    let anchor = "あ".len();
    let hidden = "ＸＹＺＱ";
    let gap = PhantomDeletionGap {
        anchor_byte: anchor,
        hidden_text: hidden.into(),
        cursor_at_gap_end: false,
    };
    // Selection covers the committed glyphs right after the gap （いう）;
    // if hidden items were not skipped, their selection rects would paint
    // black into the hidden slots.
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor(anchor, false);
        buf.move_cursor("あいう".len(), true);
        let canvas = render_probe_canvas(direction, &buf, &idle_ime(), Some(&gap));
        let composed = PhantomLayoutView::build(text, buf.cursor(), Some(&gap))
            .layout_content
            .into_owned();
        for offset in (0..hidden.len()).step_by(3) {
            let (x, y) = glyph_probe_center(direction, &composed, anchor + offset);
            assert_eq!(
                pixel_at(&canvas, x, y),
                0xFF,
                "hidden glyph slot painted at composed offset {offset} {direction:?}"
            );
        }
        for label_byte in [anchor, "あい".len()] {
            let (x, y) = glyph_probe_center(direction, &composed, label_byte + hidden.len());
            assert_eq!(
                pixel_at(&canvas, x, y),
                0x00,
                "visible selected glyph after gap not painted {direction:?} byte={label_byte}"
            );
        }
    }
}

#[test]
fn ime_clause_spans_paint_lines_that_absent_spans_do_not() {
    use crate::kernel::InlineClauseSpan;
    let text = "あいうえお\nかきくけこ";
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let mut buf = WriterDocumentBuffer::new(text);
        buf.move_cursor("あい".len(), false);
        let with_spans_ime = {
            let mut ime = composing_ime("変換かな", "変換かな".len());
            ime.clause_spans = vec![
                InlineClauseSpan {
                    start_byte: 0,
                    end_byte: "変換".len(),
                    is_focused: true,
                },
                InlineClauseSpan {
                    start_byte: "変換".len(),
                    end_byte: "変換かな".len(),
                    is_focused: false,
                },
            ];
            ime
        };
        let without_spans_ime = composing_ime("変換かな", "変換かな".len());
        let with_spans = render_probe_canvas(direction, &buf, &with_spans_ime, None);
        let without_spans = render_probe_canvas(direction, &buf, &without_spans_ime, None);
        assert_ne!(
            with_spans.pixels, without_spans.pixels,
            "clause spans painted nothing {direction:?}"
        );
        assert!(
            black_count_body(&with_spans) > black_count_body(&without_spans),
            "clause lines missing {direction:?}"
        );
    }
}

#[test]
fn multi_sub_patch_vertical_diff_side_bar_paints_once_at_first_column() {
    use crate::writer::DiffKind;
    let right_text = "共通\n変更後の文です\n末尾";
    let diff_marks = PreparedDiffMarks::new(
        LayoutParaIdx(0),
        vec![
            None,
            Some(ParaDiffMark {
                kind: DiffKind::Modified,
                inline_ranges: Vec::new(),
            }),
            None,
        ],
    );

    let render = |with_diff: bool| -> GrayCanvas {
        let mut buf = WriterDocumentBuffer::new(right_text);
        buf.move_cursor("共通\n変更".len(), false);
        let ime = composing_ime("変換\nかな", "変換\nかな".len());
        let metrics = buf.text_metrics();
        let model = WriterRenderModel {
            file_name: "diff.txt",
            doc_dirty: false,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: "あ",
            draft_focus_mode: false,
            auto_ruby_mode: false,
            battery_pct: 100,
            is_charging: false,
            bt_keyboard_connected: false,
            status_notice: None,
            show_candidate_bar: false,
            candidates: &[],
            selected_candidate_index: 0,
        };
        let mut canvas = GrayCanvas::new(800, 600);
        let mut fonts = SwashFontEngine::empty();
        let mut viewport = WriterViewport::default();
        let mut cache = PaneLayoutCache::new();
        prep_and_render_screen(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            &mut cache,
            &TestFrameInput {
                typography: WriterTypography {
                    direction: WritingDirection::VerticalRl,
                    family: WriterFontFamily::Mincho,
                    font_size_px: 44.0,
                    weight_level: 0,
                    ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                    profile: crate::writer::TYPESET_PROFILE_JA,
                },
                model: &model,
                buf: &buf,
                ime: &ime,
                phantom_gap: None,
                diff: with_diff.then_some(&diff_marks),
            },
        );
        canvas
    };
    let with_diff = render(true);
    let without_diff = render(false);

    // Patch paragraph is the second committed paragraph: para0 `共通`
    // occupies column 0, the patch starts at column 1, its second
    // sub-paragraph at column 2 (800x600, 44px: right edge 728).
    // Left-side diff bar (Japanese 左傍線 style) opposite right-side ruby track.
    let bar_center =
        |vis_col: usize| -> f32 { vertical_col_center_x(728.0, vis_col, 44.0) - 44.0 * 0.62 };
    let near_black = |canvas: &GrayCanvas, center_x: f32, y: usize| -> bool {
        (-3i32..=3).any(|dx| {
            let x = (center_x + dx as f32).round() as usize;
            canvas.pixels[y * canvas.width + x] == 0x00
        })
    };
    assert!(
        near_black(&with_diff, bar_center(1), 300),
        "diff side bar missing at patch first column"
    );
    assert!(
        !near_black(&with_diff, bar_center(2), 300),
        "diff side bar repeated at patch second sub-paragraph column"
    );
    assert!(
        !near_black(&without_diff, bar_center(1), 300),
        "side bar painted without diff context"
    );
}

#[test]
fn vertical_rows_per_col_reserves_a_row_only_at_large_font_sizes() {
    let vertical_rows_per_col =
        |h: f32, font_size_px: f32| BodyInsets::DEFAULT.vertical_rows_per_col(h, font_size_px);
    let legacy = |bounds_height: f32, font_size_px: f32| {
        ((bounds_height / (font_size_px * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio))
            .floor()
            .max(1.0)) as usize
    };
    // 48px and below always keep the unadjusted geometric row count, even with
    // almost no slack below the last row.
    for font_size_px in [22.0, 36.0, 44.0, 48.0] {
        assert_eq!(
            vertical_rows_per_col(1000.0, font_size_px),
            legacy(1000.0, font_size_px),
            "font={font_size_px}"
        );
        assert_eq!(
            vertical_rows_per_col(540.0, font_size_px),
            legacy(540.0, font_size_px),
            "tight font={font_size_px}"
        );
    }
    // 72px at 1000px bounds: 13 rows leave slack (64.0 + 48.0 = 112.0 >= 72.0),
    // while 950px bounds leave 13 rows with slack (14.0 + 48.0 = 62.0 < 72.0), reserving one row.
    assert_eq!(vertical_rows_per_col(950.0, 72.0), legacy(950.0, 72.0) - 1);
    assert_eq!(vertical_rows_per_col(1000.0, 72.0), legacy(1000.0, 72.0));
    // 60px tight bound: 15 rows leave (5.0 + 48.0 = 53.0 < 60.0), so one row is
    // reserved; the same size with generous slack keeps 15 rows.
    assert_eq!(vertical_rows_per_col(905.0, 60.0), legacy(905.0, 60.0) - 1);
    assert_eq!(vertical_rows_per_col(950.0, 60.0), legacy(950.0, 60.0));
    assert_eq!(vertical_rows_per_col(10.0, 72.0), 1, "never below one row");
}

#[allow(clippy::too_many_arguments)] // test helper forwards window-prep inputs plus direction/font size
fn render_body_at(
    canvas: &mut GrayCanvas,
    body_rect: RectF,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    direction: WritingDirection,
    font_size_px: f32,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
) {
    let inline = inline_from_ime(ime);
    let window = prepare_visible_window(
        viewport,
        cache,
        fonts,
        &WindowPrepInput {
            body_rect,
            insets: BodyInsets::DEFAULT,
            typography: WriterTypography {
                direction,
                family: WriterFontFamily::Mincho,
                font_size_px,
                weight_level: 0,
                ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
                profile: crate::writer::TYPESET_PROFILE_JA,
            },
            buf,
            inline,
            phantom_gap: None,
        },
    );
    let frame = PreparedPaneFrame {
        window: &window,
        buf,
        cache,
        diff: None,
    };
    render_writer_body(canvas, fonts, &frame);
}

#[test]
fn max_carry_units_for_page_uses_one_fifth_floor() {
    assert_eq!(max_carry_units_for_page(1), 0);
    assert_eq!(max_carry_units_for_page(4), 0);
    assert_eq!(max_carry_units_for_page(5), 1);
    assert_eq!(max_carry_units_for_page(7), 1);
    assert_eq!(max_carry_units_for_page(12), 2);
    assert_eq!(max_carry_units_for_page(13), 2);
    assert_eq!(max_carry_units_for_page(17), 3);
    assert_eq!(max_carry_units_for_page(18), 3);
    assert_eq!(max_carry_units_for_page(20), 4);
}

#[test]
fn auto_follow_is_page_stable_intra_page_and_flips_cleanly_on_new_paragraph() {
    let idle = idle_ime();
    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        // VerticalRl (44px): body 1072x1372 -> bounds 928x1260 -> cols_per_page = 12.
        // Horizontal (44px): body 1448x996 -> bounds 1304x884 -> lines_per_page = 13.
        let body_rect = match direction {
            WritingDirection::VerticalRl => RectF::new(0.0, 0.0, 1072.0, 1372.0),
            WritingDirection::Horizontal => RectF::new(0.0, 0.0, 1448.0, 996.0),
        };
        let mut canvas = GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
        let mut fonts = SwashFontEngine::empty();
        let mut viewport = WriterViewport::default();
        let mut cache = PaneLayoutCache::new();
        let mut buf = WriterDocumentBuffer::new("あ");

        render_body_at(
            &mut canvas,
            body_rect,
            &mut fonts,
            &mut viewport,
            &mut cache,
            direction,
            44.0,
            &buf,
            &idle,
        );
        let per_page = viewport.units_per_page();
        assert_eq!(viewport.displayed_start_unit(), 0);

        // Fill the first page line by line: start stays pinned at 0.
        for _ in 1..per_page {
            buf.insert("\nあ");
            render_body_at(
                &mut canvas,
                body_rect,
                &mut fonts,
                &mut viewport,
                &mut cache,
                direction,
                44.0,
                &buf,
                &idle,
            );
            assert_eq!(
                viewport.displayed_start_unit(),
                0,
                "intra-page typing shifted viewport in {direction:?}"
            );
        }

        // Pressing Enter at the bottom starts a new paragraph on a clean blank page.
        buf.insert("\n");
        render_body_at(
            &mut canvas,
            body_rect,
            &mut fonts,
            &mut viewport,
            &mut cache,
            direction,
            44.0,
            &buf,
            &idle,
        );
        assert_eq!(
            viewport.displayed_start_unit(),
            per_page,
            "new paragraph should start at top of fresh page in {direction:?}"
        );

        // Continuing to type on the new page keeps start pinned at `per_page`.
        buf.insert("い\nう");
        render_body_at(
            &mut canvas,
            body_rect,
            &mut fonts,
            &mut viewport,
            &mut cache,
            direction,
            44.0,
            &buf,
            &idle,
        );
        assert_eq!(viewport.displayed_start_unit(), per_page);
    }
}

#[test]
fn auto_follow_short_and_long_paragraphs_respect_one_fifth_carry_cap() {
    let idle = idle_ime();
    for (direction, body_rect, expected_per_page, expected_carry) in [
        // Portrait VerticalRl (44px): 11 cols/page -> max carry 2.
        (
            WritingDirection::VerticalRl,
            RectF::new(0.0, 0.0, 1072.0, 1372.0),
            11usize,
            2usize,
        ),
        // Landscape VerticalRl (44px): 16 cols/page -> max carry 3.
        (
            WritingDirection::VerticalRl,
            RectF::new(0.0, 0.0, 1448.0, 996.0),
            16usize,
            3usize,
        ),
        // Landscape Horizontal (44px): 10 lines/page -> max carry 2.
        (
            WritingDirection::Horizontal,
            RectF::new(0.0, 0.0, 1448.0, 996.0),
            10usize,
            2usize,
        ),
        // Portrait Horizontal (44px): 15 lines/page -> max carry 3.
        (
            WritingDirection::Horizontal,
            RectF::new(0.0, 0.0, 1072.0, 1372.0),
            15usize,
            3usize,
        ),
    ] {
        // 1) Short paragraph (2 lines total across page break) is carried in full.
        {
            let mut canvas =
                GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
            let mut fonts = SwashFontEngine::empty();
            let mut viewport = WriterViewport::default();
            let mut cache = PaneLayoutCache::new();
            let short_para_start_unit = expected_per_page - 1;
            let text = (0..short_para_start_unit)
                .map(|_| "あ\n")
                .collect::<String>();
            let mut buf = WriterDocumentBuffer::new(&text);
            render_body_at(
                &mut canvas,
                body_rect,
                &mut fonts,
                &mut viewport,
                &mut cache,
                direction,
                44.0,
                &buf,
                &idle,
            );
            assert_eq!(viewport.units_per_page(), expected_per_page);
            assert_eq!(viewport.displayed_start_unit(), 0);

            // Grow the trailing paragraph until it spans 2 visual units (crossing page break).
            let mut wrapped = String::new();
            while {
                let probe_buf = WriterDocumentBuffer::new(format!("{text}{wrapped}"));
                let mut probe_cache = PaneLayoutCache::new();
                let mut probe_vp = WriterViewport::default();
                let mut probe_canvas =
                    GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
                render_body_at(
                    &mut probe_canvas,
                    body_rect,
                    &mut fonts,
                    &mut probe_vp,
                    &mut probe_cache,
                    direction,
                    44.0,
                    &probe_buf,
                    &idle,
                );
                probe_vp.total_units() <= expected_per_page
            } {
                wrapped.push('あ');
                assert!(wrapped.chars().count() < 400);
            }
            buf.insert(&wrapped);
            render_body_at(
                &mut canvas,
                body_rect,
                &mut fonts,
                &mut viewport,
                &mut cache,
                direction,
                44.0,
                &buf,
                &idle,
            );
            assert_eq!(
                viewport.displayed_start_unit(),
                short_para_start_unit,
                "short paragraph crossing page break must carry in full for {direction:?}"
            );
        }

        // 2) Long single paragraph wrapping across two consecutive page breaks carries exactly `expected_carry`.
        {
            let mut canvas =
                GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
            let mut fonts = SwashFontEngine::empty();
            let mut viewport = WriterViewport::default();
            let mut cache = PaneLayoutCache::new();
            let mut buf = WriterDocumentBuffer::new("あ");
            render_body_at(
                &mut canvas,
                body_rect,
                &mut fonts,
                &mut viewport,
                &mut cache,
                direction,
                44.0,
                &buf,
                &idle,
            );
            assert_eq!(viewport.units_per_page(), expected_per_page);

            let first_turn_expected = expected_per_page - expected_carry;
            let second_turn_expected = first_turn_expected + expected_per_page - expected_carry;
            let mut first_turn = None;
            let mut second_turn = None;
            for _ in 0..1000 {
                buf.insert("あ");
                render_body_at(
                    &mut canvas,
                    body_rect,
                    &mut fonts,
                    &mut viewport,
                    &mut cache,
                    direction,
                    44.0,
                    &buf,
                    &idle,
                );
                let start = viewport.displayed_start_unit();
                if start > 0 && first_turn.is_none() {
                    first_turn = Some(start);
                } else if let Some(first) = first_turn {
                    if start > first {
                        second_turn = Some(start);
                        break;
                    }
                }
            }
            assert_eq!(
                first_turn,
                Some(first_turn_expected),
                "first long-para carry mismatch for {direction:?} per_page={expected_per_page}"
            );
            assert_eq!(
                second_turn,
                Some(second_turn_expected),
                "second long-para carry mismatch for {direction:?} per_page={expected_per_page}"
            );
        }
    }
}

#[test]
fn auto_follow_ime_preedit_wrap_does_not_bounce_on_shortening() {
    use crate::kernel::ImePhase;

    let body_rect = RectF::new(0.0, 0.0, 1072.0, 1372.0); // VerticalRl 44px: 11 cols/page
    let mut canvas = GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let idle = idle_ime();

    let rows_per_col = BodyInsets::DEFAULT
        .vertical_rows_per_col(body_rect.height() - MARGIN_TOP - MARGIN_BOTTOM_BASE, 44.0);
    let mut text = (0..10).map(|_| "あ\n").collect::<String>();
    text.push_str(&"あ".repeat(rows_per_col - 1));
    let buf = WriterDocumentBuffer::new(text);

    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.units_per_page(), 11);
    assert_eq!(viewport.displayed_start_unit(), 0);

    // PreEdit wraps onto column 11 -> flips to new page starting at col 10 (only 1 prior col in this para).
    let composing = ImeRenderState {
        phase: ImePhase::PreEdit,
        inline_text: "あいう".into(),
        inline_cursor_byte: "あいう".len(),
        clause_spans: Vec::new(),
        active_candidates: Vec::new(),
        selected_candidate_index: 0,
    };
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &composing,
    );
    assert_eq!(viewport.displayed_start_unit(), 10);

    // Shortening back to idle (cursor returns to col 10, still inside [10, 20]) must NOT bounce back.
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 10);
}

#[test]
fn auto_follow_backward_past_start_flips_full_page_back_and_initial_open_shows_last_page() {
    let body_rect = RectF::new(0.0, 0.0, 1072.0, 1372.0); // VerticalRl 44px: 11 cols/page
    let mut canvas = GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let idle = idle_ime();

    // 15 lines of "あ\n" + trailing empty para at col 15 -> total 16 cols; initial open shows cols 5..=15.
    let text = (0..15).map(|_| "あ\n").collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.units_per_page(), 11);
    assert_eq!(viewport.displayed_start_unit(), 5);

    // Typing within col 15 stays pinned at 5.
    buf.insert("い");
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 5);

    // New paragraph on col 16 flips to a fresh page starting at 16.
    buf.insert("\nう");
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 16);

    // Moving cursor backward across start (16 -> 15) flips a full page back so cursor is at end: 15 - 10 = 5.
    let back_target = buf.prev_cluster_before(buf.cursor()).unwrap().0;
    buf.move_cursor(back_target, false);
    let back_target = buf.prev_cluster_before(buf.cursor()).unwrap().0;
    buf.move_cursor(back_target, false);
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 5);

    // Moving further back inside [5, 15] stays pinned at 5.
    let prev = buf.prev_cluster_before(buf.cursor()).unwrap().0;
    buf.move_cursor(prev, false);
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 5);
}

#[test]
fn manual_paging_on_freshly_turned_page_respects_tail_blank_space() {
    let body_rect = RectF::new(0.0, 0.0, 1072.0, 1372.0); // VerticalRl 44px: 11 cols/page
    let mut canvas = GrayCanvas::new(body_rect.width() as usize, body_rect.height() as usize);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let idle = idle_ime();

    let text = (0..12).map(|_| "あ\n").collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    buf.move_cursor(buf.byte_len(), false);
    buf.insert("\n新段");
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 13);

    // PageDown on a freshly turned page past max_start is a no-op (must not jump backward).
    assert!(!viewport.page_next());
    assert!(viewport.manual_start_unit().is_none());

    // PageUp steps back relative to last_displayed_start_unit (13 - 10 = 3).
    assert!(viewport.page_prev());
    assert_eq!(viewport.manual_start_unit(), Some(3));
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 3);

    // Exiting browse mode restores the anchored freshly turned page (13), not last_cursor_start_unit.
    assert!(viewport.reset_to_cursor());
    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.displayed_start_unit(), 13);
}

#[test]
fn auto_follow_geometry_change_reanchors_without_false_forward_flip() {
    let wide_rect = RectF::new(0.0, 0.0, 1448.0, 996.0); // VerticalRl 44px: 16 cols/page
    let narrow_rect = RectF::new(0.0, 0.0, 720.0, 996.0); // VerticalRl 44px: 7 cols/page
    let mut canvas = GrayCanvas::new(1448, 996);
    let mut fonts = SwashFontEngine::empty();
    let mut viewport = WriterViewport::default();
    let mut cache = PaneLayoutCache::new();
    let idle = idle_ime();

    // 14 cols, cursor on col 13: fits inside wide_rect (0..=15).
    let text = (0..13).map(|_| "あ\n").collect::<String>() + "終";
    let buf = WriterDocumentBuffer::new(text);
    render_body_at(
        &mut canvas,
        wide_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    assert_eq!(viewport.units_per_page(), 16);
    assert_eq!(viewport.displayed_start_unit(), 0);

    // Shrinking the pane so cursor falls past the new window re-anchors to full page ending at cursor.
    render_body_at(
        &mut canvas,
        narrow_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    let narrow_per_page = viewport.units_per_page();
    assert!(narrow_per_page < 14);
    assert_eq!(
        viewport.displayed_start_unit(),
        13usize.saturating_sub(narrow_per_page - 1)
    );
}

#[test]
fn refresh_after_layout_refinement_preserves_follow_anchor_and_epoch_change_invalidates_it() {
    use std::time::Duration;

    let mut text = (0..520)
        .map(|idx| format!("第{idx}段落 あいうえおかきくけこ\n"))
        .collect::<String>();
    text.push_str("末尾");
    let mut buf = WriterDocumentBuffer::new(text);
    let mut cache = PaneLayoutCache::new();
    let mut fonts = SwashFontEngine::empty();
    let body_rect = RectF::new(0.0, 0.0, 1072.0, 1372.0);
    let mut canvas = GrayCanvas::new(1072, 1372);
    let mut viewport = WriterViewport::default();
    let idle = idle_ime();

    render_body_at(
        &mut canvas,
        body_rect,
        &mut fonts,
        &mut viewport,
        &mut cache,
        WritingDirection::VerticalRl,
        44.0,
        &buf,
        &idle,
    );
    let initial_epoch = cache.index_epoch();
    let anchor_before = viewport.follow_anchor().expect("follow_anchor must be set");
    assert_eq!(anchor_before.index_epoch, initial_epoch);
    let anchor_para_id = anchor_before.anchor.para_id;

    // Refine earlier paragraphs; follow_anchor must stay locked to the exact same paragraph id.
    while cache.has_unmeasured() {
        cache.refine_batch_buf(&buf, &mut fonts, 32, Duration::from_secs(60));
        viewport.refresh_after_layout_refinement(&cache);
        let anchor_now = viewport.follow_anchor().expect("follow_anchor kept");
        assert_eq!(anchor_now.anchor.para_id, anchor_para_id);
        let para_idx = cache
            .locate_para_id(anchor_para_id, anchor_now.anchor.para_idx_hint)
            .expect("anchored para still present");
        let expected_start =
            cache.paragraph_info(para_idx).unwrap().para_start_unit + anchor_now.anchor.local_unit;
        assert_eq!(viewport.displayed_start_unit(), expected_start);
    }

    // Replacing the whole document bumps index_epoch and invalidates the stale follow_anchor.
    buf.set_text("新しい原稿", None, true);
    cache.sync_with_buffer(&buf);
    assert_ne!(cache.index_epoch(), initial_epoch);
    viewport.refresh_after_layout_refinement(&cache);
    assert!(viewport.follow_anchor().is_none());
}

#[test]
fn prepare_visible_window_materializes_evicted_exact_paragraph_for_read_only_render() {
    // Enough paragraphs that materializing the tail evicts paragraph 0 from the
    // 512-entry LRU while leaving paragraph 0 marked `is_exact = true`.
    let text = (0..620)
        .map(|idx| format!("段落{idx} あいうえお\n"))
        .collect::<String>();
    let mut buf = WriterDocumentBuffer::new(text);
    buf.move_cursor(0, false);

    let mut viewport = WriterViewport::default();
    viewport.set_manual_start_unit(0);
    let mut cache = PaneLayoutCache::new();
    let mut fonts = SwashFontEngine::empty();
    let body_rect = RectF::new(0.0, 0.0, 1072.0, 1372.0);
    let typography = WriterTypography {
        direction: WritingDirection::VerticalRl,
        family: WriterFontFamily::Mincho,
        font_size_px: 44.0,
        weight_level: 0,
        ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
        profile: crate::writer::TYPESET_PROFILE_JA,
    };

    cache.set_layout_key(
        crate::writer::BodyGeometry::compute(body_rect, typography, BodyInsets::DEFAULT).layout_key,
    );
    cache.sync_with_buffer(&buf);
    let _ = cache.ensure_paragraph_layout_buf(&buf, LayoutParaIdx(0), &mut fonts);
    assert!(cache.paragraph_info(LayoutParaIdx(0)).unwrap().is_exact);
    assert!(cache.cached_paragraph_layout(LayoutParaIdx(0)).is_some());

    // Materialize >512 later paragraphs to force LRU eviction of paragraph 0.
    for para_idx in (1..620).map(LayoutParaIdx) {
        let _ = cache.ensure_paragraph_layout_buf(&buf, para_idx, &mut fonts);
    }
    assert!(cache.paragraph_info(LayoutParaIdx(0)).unwrap().is_exact);
    assert!(
        cache.cached_paragraph_layout(LayoutParaIdx(0)).is_none(),
        "test precondition: para 0 must be evicted from LRU while still exact"
    );

    // `prepare_visible_window` must re-materialize para 0 so read-only render succeeds.
    let window = prepare_visible_window(
        &mut viewport,
        &mut cache,
        &mut fonts,
        &WindowPrepInput {
            body_rect,
            insets: BodyInsets::DEFAULT,
            typography,
            buf: &buf,
            inline: None,
            phantom_gap: None,
        },
    );
    let mut canvas = GrayCanvas::new(1072, 1372);
    let output = render_writer_body(
        &mut canvas,
        &mut fonts,
        &PreparedPaneFrame {
            window: &window,
            buf: &buf,
            cache: &cache,
            diff: None,
        },
    );
    assert_eq!(output.metrics.calls, 1);
    assert!(canvas.pixels.iter().any(|&p| p != 0xFF));
}

#[test]
fn ruby_renders_in_track_unclipped_at_col0_line0_and_rotates_prolonged_mark() {
    use crate::writer::cjk_rules::{
        map_for_vertical, HORIZONTAL_RUBY_DESCENDER_RATIO, HORIZONTAL_RUBY_GAP_RATIO,
        VERTICAL_RUBY_GAP_RATIO,
    };
    use crate::writer::DEFAULT_RUBY_FONT_SCALE;

    // Verify prolonged sound mark in katakana ruby rotates for vertical mode.
    assert!(map_for_vertical("ー").rotate90);

    let zero_insets = BodyInsets {
        horizontal: 0.0,
        top: 0.0,
        bottom: 0.0,
    };
    let body_rect = RectF::new(0.0, 0.0, 600.0, 480.0);
    let font_size_px = 44.0f32;
    let ruby_font_size = font_size_px * DEFAULT_RUBY_FONT_SCALE;

    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let ruby_buf = WriterDocumentBuffer::new("｜地球《アース》");
        let plain_buf = WriterDocumentBuffer::new("地球");
        let typography =
            WriterTypography::new(direction, WriterFontFamily::Mincho, font_size_px, 0);

        let render_one = |buf: &WriterDocumentBuffer| -> GrayCanvas {
            let mut canvas = GrayCanvas::new(600, 480);
            let mut fonts = SwashFontEngine::empty();
            let mut viewport = WriterViewport::default();
            let mut cache = PaneLayoutCache::new();
            let window = prepare_visible_window(
                &mut viewport,
                &mut cache,
                &mut fonts,
                &WindowPrepInput {
                    body_rect,
                    insets: zero_insets,
                    typography,
                    buf,
                    inline: None,
                    phantom_gap: None,
                },
            );
            render_writer_body(
                &mut canvas,
                &mut fonts,
                &PreparedPaneFrame {
                    window: &window,
                    buf,
                    cache: &cache,
                    diff: None,
                },
            );
            canvas
        };

        let with_ruby = render_one(&ruby_buf);
        let without_ruby = render_one(&plain_buf);

        let mut ruby_ink_pixels = Vec::new();
        for y in 0..480 {
            for x in 0..600 {
                let idx = y * 600 + x;
                if with_ruby.pixels[idx] < without_ruby.pixels[idx] {
                    ruby_ink_pixels.push((x as f32, y as f32));
                }
            }
        }
        assert!(
            !ruby_ink_pixels.is_empty(),
            "expected visible ruby pixels for {direction:?}"
        );

        match direction {
            WritingDirection::VerticalRl => {
                let col0_cx = vertical_col_center_x(body_rect.right, 0, font_size_px);
                let expected_min_x = col0_cx + font_size_px * VERTICAL_RUBY_GAP_RATIO - 2.0;
                let expected_max_x =
                    col0_cx + font_size_px * VERTICAL_RUBY_GAP_RATIO + ruby_font_size + 2.0;
                let left_bar_x = col0_cx - font_size_px * 0.62;
                for &(x, y) in &ruby_ink_pixels {
                    assert!(
                        x >= expected_min_x && x <= expected_max_x && x < body_rect.right,
                        "vertical ruby pixel ({x}, {y}) outside right track [{expected_min_x}, {expected_max_x}]"
                    );
                    assert!(
                        x > left_bar_x + 4.0,
                        "vertical ruby overlaps left-side diff/IME guide"
                    );
                }
            }
            WritingDirection::Horizontal => {
                let line0_by = horizontal_line_baseline_y(body_rect.top, 0, font_size_px);
                let ruby_by = line0_by
                    - font_size_px * HORIZONTAL_RUBY_GAP_RATIO
                    - ruby_font_size * HORIZONTAL_RUBY_DESCENDER_RATIO;
                for &(x, y) in &ruby_ink_pixels {
                    assert!(
                        y >= body_rect.top
                            && y <= ruby_by + 4.0
                            && y < line0_by - font_size_px * 0.85,
                        "horizontal ruby pixel ({x}, {y}) outside top headroom [0.0, {ruby_by}]"
                    );
                }
            }
        }
    }

    // Verify font engine caches ruby sizes cleanly across 28px..=72px without thrash.
    let mut fonts = SwashFontEngine::empty();
    let mut canvas = GrayCanvas::new(320, 160);
    for base_sz in [28.0f32, 36.0, 44.0, 56.0, 72.0] {
        let ruby_sz = base_sz * DEFAULT_RUBY_FONT_SCALE;
        let w = fonts.draw_text(
            &mut canvas,
            "アース",
            10.0,
            60.0,
            crate::render::TextStyle::new(WriterFontFamily::Mincho, ruby_sz, 0, 0x00),
            None,
        );
        assert!(
            w > 0.0,
            "ruby draw width must be positive at size {ruby_sz}"
        );
    }
}

#[test]
fn short_ruby_uses_one_two_one_distribution_in_vertical_and_horizontal() {
    let zero_insets = BodyInsets {
        horizontal: 0.0,
        top: 0.0,
        bottom: 0.0,
    };
    let body_rect = RectF::new(0.0, 0.0, 400.0, 320.0);
    let font_size_px = 44.0f32;

    for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
        let ruby_buf = WriterDocumentBuffer::new("｜漢字《かな》");
        let plain_buf = WriterDocumentBuffer::new("漢字");
        let typography =
            WriterTypography::new(direction, WriterFontFamily::Mincho, font_size_px, 0);

        let render_one = |buf: &WriterDocumentBuffer| -> GrayCanvas {
            let mut canvas = GrayCanvas::new(400, 320);
            let mut fonts = SwashFontEngine::empty();
            let mut viewport = WriterViewport::default();
            let mut cache = PaneLayoutCache::new();
            let window = prepare_visible_window(
                &mut viewport,
                &mut cache,
                &mut fonts,
                &WindowPrepInput {
                    body_rect,
                    insets: zero_insets,
                    typography,
                    buf,
                    inline: None,
                    phantom_gap: None,
                },
            );
            render_writer_body(
                &mut canvas,
                &mut fonts,
                &PreparedPaneFrame {
                    window: &window,
                    buf,
                    cache: &cache,
                    diff: None,
                },
            );
            canvas
        };

        let with_ruby = render_one(&ruby_buf);
        let without_ruby = render_one(&plain_buf);
        let mut ruby_pixels = Vec::new();
        for y in 0..320 {
            for x in 0..400 {
                let idx = y * 400 + x;
                if with_ruby.pixels[idx] < without_ruby.pixels[idx] {
                    ruby_pixels.push((x as f32, y as f32));
                }
            }
        }
        assert!(
            !ruby_pixels.is_empty(),
            "expected ruby pixels for {direction:?}"
        );

        let coords: Vec<f32> = ruby_pixels
            .iter()
            .map(|&(x, y)| match direction {
                WritingDirection::VerticalRl => y,
                WritingDirection::Horizontal => x,
            })
            .collect();
        let min_c = coords.iter().copied().fold(f32::INFINITY, f32::min);
        let max_c = coords.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mid_c = 0.5 * (min_c + max_c);
        let outer_span = max_c - min_c;
        let center_gap_empty = coords.iter().all(|&c| (c - mid_c).abs() >= 5.0);
        let expected_min_outer = match direction {
            WritingDirection::VerticalRl => font_size_px * 1.25,
            WritingDirection::Horizontal => font_size_px * 1.20,
        };
        assert!(
            outer_span >= expected_min_outer && center_gap_empty,
            "{direction:?} ruby not 1-2-1 distributed: min={min_c}, max={max_c}, outer_span={outer_span}, center_gap_empty={center_gap_empty}"
        );
    }
}
