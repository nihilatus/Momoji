use super::*;

fn sample_entry(para_idx: usize, level: u8, title: &str, chars: usize) -> OutlineEntry {
    use crate::writer::TreeParaIdx;
    OutlineEntry {
        para_idx: TreeParaIdx(para_idx),
        start_byte: para_idx * 10,
        level,
        title: title.to_string(),
        section_end_para: TreeParaIdx(para_idx + 1),
        section_chars: chars,
        section_genko_cells: chars,
    }
}

#[test]
fn geometry_portrait_and_landscape_follow_phase4b_rules() {
    // Portrait 1072x1448: panel on top at 34% of available height.
    let g = compute_outline_geometry(1072, 1448, 3, 0);
    assert!(!g.vertical_divider);
    assert_eq!(g.panel.width(), 1072.0);
    assert!(
        (g.panel.height() - 466.0).abs() < 1.0,
        "panel={:?}",
        g.panel
    );
    assert_eq!(g.divider.bottom - g.divider.top, OUTLINE_DIVIDER_THICKNESS);
    assert_eq!(g.divider.top, g.panel.bottom);
    assert_eq!(g.editor.top, g.panel.bottom + OUTLINE_DIVIDER_THICKNESS);
    assert_eq!(g.editor.bottom, 1448.0 - STATUS_BAR_HEIGHT);

    // Landscape 1448x1072: panel left, 34% clamped to 480px.
    let g = compute_outline_geometry(1448, 1072, 3, 0);
    assert!(g.vertical_divider);
    assert_eq!(g.panel.width(), 480.0);
    assert_eq!(g.divider.right - g.divider.left, OUTLINE_DIVIDER_THICKNESS);
    assert_eq!(g.editor.left, 482.0);
    assert_eq!(g.editor.right, 1448.0);
    assert_eq!(g.editor.bottom, 1072.0 - STATUS_BAR_HEIGHT);

    // Narrow landscape still gets the 320px floor.
    let g = compute_outline_geometry(800, 600, 0, 0);
    assert_eq!(g.panel.width(), 320.0);
}

#[test]
fn geometry_pagination_reservation_and_page_clamping() {
    // Portrait panel: 466px - 44px title = 422px -> 9 rows/page.
    let g = compute_outline_geometry(1072, 1448, 9, 0);
    assert_eq!(g.per_page, 9);
    assert!(g.pagination_rect.is_none());
    // 10 entries need pagination, costing one row.
    let g = compute_outline_geometry(1072, 1448, 10, 0);
    assert_eq!(g.per_page, 8);
    assert_eq!(g.total_pages, 2);
    assert!(g.pagination_rect.is_some());
    // Page start clamps to the last page start.
    let g = compute_outline_geometry(1072, 1448, 10, 999);
    assert_eq!(g.page_start, 8);
    let g = compute_outline_geometry(1072, 1448, 0, 500);
    assert_eq!(g.page_start, 0);
    assert_eq!(g.total_pages, 1);
}

#[test]
fn hit_test_close_pages_entries_and_background() {
    let entries: Vec<OutlineEntry> = (0..30).map(|i| sample_entry(i, 1, "見出し", 10)).collect();
    let g = compute_outline_geometry(1072, 1448, entries.len(), 0);
    assert_eq!(
        hit_test_outline(&g, g.close_rect.center_x(), g.close_rect.center_y()),
        OutlineTouchAction::Close
    );
    let next = g.next_rect.unwrap();
    assert_eq!(
        hit_test_outline(&g, next.center_x(), next.center_y()),
        OutlineTouchAction::NextPage
    );
    let prev = g.prev_rect.unwrap();
    assert_eq!(
        hit_test_outline(&g, prev.center_x(), prev.center_y()),
        OutlineTouchAction::PrevPage
    );
    // First visible row.
    let row0 = g.row_rect(0);
    assert_eq!(
        hit_test_outline(&g, row0.center_x(), row0.center_y()),
        OutlineTouchAction::SelectEntry(0)
    );
    // Second page: absolute index follows page_start.
    let g2 = compute_outline_geometry(1072, 1448, entries.len(), g.per_page);
    let row0 = g2.row_rect(0);
    assert_eq!(
        hit_test_outline(&g2, row0.center_x(), row0.center_y()),
        OutlineTouchAction::SelectEntry(g.per_page)
    );
    // Title bar (non-close) and a point in the editor.
    assert_eq!(
        hit_test_outline(&g, g.title_rect.left + 30.0, g.title_rect.center_y()),
        OutlineTouchAction::PanelBackground
    );
    assert_eq!(
        hit_test_outline(&g, g.editor.center_x(), g.editor.center_y()),
        OutlineTouchAction::None
    );
    assert_eq!(
        hit_test_outline(&g, g.divider.center_x(), g.divider.center_y()),
        OutlineTouchAction::None
    );
    // The blank gap below the last visible row (rows do not fill
    // the list rect when pagination is reserved) must not hit
    // the next page's hidden first entry.
    let gap_y = g.row_rect(g.per_page).top + 5.0;
    assert!(gap_y < g.list_rect.bottom, "test geometry needs a gap");
    assert_eq!(
        hit_test_outline(&g, g.list_rect.center_x(), gap_y),
        OutlineTouchAction::PanelBackground
    );
    // The last visible row still hits its own entry.
    let last_row = g.row_rect(g.per_page - 1);
    assert_eq!(
        hit_test_outline(&g, last_row.center_x(), last_row.center_y()),
        OutlineTouchAction::SelectEntry(g.per_page - 1)
    );
}

#[test]
fn render_panel_and_truncation_smoke() {
    let mut canvas = GrayCanvas::new(1448, 1072);
    let mut fonts = SwashFontEngine::empty();
    let entries = vec![
        sample_entry(0, 1, "第一章　始まりの長いタイトルテキストです", 1234),
        sample_entry(5, 3, "深い見出し", 56),
        sample_entry(9, 6, "六", 7),
    ];
    let g = compute_outline_geometry(1448, 1072, entries.len(), 0);
    render_outline_panel(&mut canvas, &mut fonts, &g, &entries, 1, true);
    render_outline_panel(&mut canvas, &mut fonts, &g, &entries, 0, false);
    // Empty state, focused (black title bar).
    let g_empty = compute_outline_geometry(1072, 1448, 0, 0);
    render_outline_panel(&mut canvas, &mut fonts, &g_empty, &[], 0, true);
    // Title bar pixels: focused = black, unfocused interior = white.
    let focused_title_y = (g.title_rect.top + 17.0) as usize;
    let mut canvas2 = GrayCanvas::new(1448, 1072);
    render_outline_panel(&mut canvas2, &mut fonts, &g, &entries, 0, true);
    assert_eq!(canvas2.pixels[focused_title_y * 1448 + 30], 0x00);
    render_outline_panel(&mut canvas2, &mut fonts, &g, &entries, 0, false);
    assert_eq!(canvas2.pixels[focused_title_y * 1448 + 30], 0xFF);
    // Selected row is inverted (its left edge is black).
    let sel_row = g.row_rect(0);
    let y = sel_row.center_y() as usize;
    assert_eq!(canvas2.pixels[y * 1448 + 2], 0x00);

    // Truncation never exceeds the measured budget.
    let mut fonts = SwashFontEngine::empty();
    let long = "あいうえおかきくけこさしすせそたちつてと".repeat(4);
    let clipped = truncate_to_width(&mut fonts, &long, 100.0, OUTLINE_FONT_SIZE, 0);
    assert!(fonts.measure_text(&clipped, WriterFontFamily::Gothic, OUTLINE_FONT_SIZE, 0) <= 100.0);
    assert!(clipped.ends_with('…'));
    assert_eq!(
        truncate_to_width(&mut fonts, "短い", 1000.0, OUTLINE_FONT_SIZE, 0),
        "短い"
    );
    assert_eq!(
        truncate_to_width(&mut fonts, "短い", 0.0, OUTLINE_FONT_SIZE, 0),
        ""
    );
}
