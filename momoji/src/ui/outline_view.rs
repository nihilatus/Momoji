//! Phase 4B outline panel: responsive geometry, pure black/white
//! rendering and touch hit-testing.
//!
//! Layout (the bottom `STATUS_BAR_HEIGHT` strip is always reserved
//! for the global status bar):
//! - Landscape logical screen (`w >= h`): outline panel on the left,
//!   34% of the width clamped to `320..=480px`, a 2px pure-black
//!   vertical divider, then the editor.
//! - Portrait logical screen (`h > w`): outline panel on top, 34% of
//!   the available height, a 2px pure-black horizontal divider, then
//!   the editor below.

use crate::config::WriterFontFamily;
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;
use crate::writer::OutlineEntry;
use unicode_segmentation::UnicodeSegmentation;

pub const OUTLINE_DIVIDER_THICKNESS: f32 = 2.0;
pub const OUTLINE_TITLE_HEIGHT: f32 = 44.0;
pub const OUTLINE_ROW_HEIGHT: f32 = 44.0;
pub const OUTLINE_PAGINATION_HEIGHT: f32 = 44.0;
const OUTLINE_FONT_SIZE: f32 = 24.0;
const OUTLINE_COUNT_FONT_SIZE: f32 = 20.0;
const OUTLINE_INDENT_PER_LEVEL: f32 = 16.0;

/// Geometry of the outline panel + editor split in logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutlineGeometry {
    pub panel: RectF,
    pub divider: RectF,
    pub editor: RectF,
    pub title_rect: RectF,
    pub close_rect: RectF,
    pub list_rect: RectF,
    pub pagination_rect: Option<RectF>,
    pub prev_rect: Option<RectF>,
    pub next_rect: Option<RectF>,
    pub page_label_rect: Option<RectF>,
    pub per_page: usize,
    pub page_start: usize,
    pub total_pages: usize,
    pub entry_count: usize,
    pub vertical_divider: bool,
}

impl OutlineGeometry {
    /// Rect of the `index_in_page`-th visible row (may extend past the
    /// list rect on degenerate tiny screens; renderers clip it).
    pub fn row_rect(self, index_in_page: usize) -> RectF {
        let top = self.list_rect.top + index_in_page as f32 * OUTLINE_ROW_HEIGHT;
        RectF::new(
            self.panel.left,
            top,
            self.panel.right,
            top + OUTLINE_ROW_HEIGHT,
        )
    }
}

/// Computes the outline geometry for a logical screen size and the
/// current entry count. Pagination space is reserved (shrinking the
/// rows-per-page) only when the entries do not fit on a single page.
pub fn compute_outline_geometry(
    logical_w: usize,
    logical_h: usize,
    entry_count: usize,
    page_start_input: usize,
) -> OutlineGeometry {
    let w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(0.0);
    let (panel, divider, editor, vertical_divider) = if logical_w >= logical_h {
        let panel_w = (w * 0.34)
            .round()
            .clamp(320.0, 480.0)
            .min((w - OUTLINE_DIVIDER_THICKNESS).max(0.0));
        let panel = RectF::new(0.0, 0.0, panel_w, avail_h);
        let divider = RectF::new(panel_w, 0.0, panel_w + OUTLINE_DIVIDER_THICKNESS, avail_h);
        let editor = RectF::new(panel_w + OUTLINE_DIVIDER_THICKNESS, 0.0, w, avail_h);
        (panel, divider, editor, true)
    } else {
        let panel_h = (avail_h * 0.34).floor();
        let panel = RectF::new(0.0, 0.0, w, panel_h);
        let divider = RectF::new(0.0, panel_h, w, panel_h + OUTLINE_DIVIDER_THICKNESS);
        let editor = RectF::new(0.0, panel_h + OUTLINE_DIVIDER_THICKNESS, w, avail_h);
        (panel, divider, editor, false)
    };

    let title_h = OUTLINE_TITLE_HEIGHT.min(panel.height());
    let title_rect = RectF::new(panel.left, panel.top, panel.right, panel.top + title_h);
    let close_w = title_h.min(panel.width());
    let close_rect = RectF::new(
        panel.right - close_w,
        title_rect.top,
        panel.right,
        title_rect.bottom,
    );

    let list_top = title_rect.bottom;
    let rows_without_pagination =
        (((panel.bottom - list_top) / OUTLINE_ROW_HEIGHT).floor() as usize).max(1);
    let (per_page, pagination_rect) = if entry_count <= rows_without_pagination {
        (rows_without_pagination, None)
    } else {
        let per_page =
            (((panel.bottom - list_top - OUTLINE_PAGINATION_HEIGHT) / OUTLINE_ROW_HEIGHT).floor()
                as usize)
                .max(1);
        let top = (panel.bottom - OUTLINE_PAGINATION_HEIGHT).max(list_top);
        (
            per_page,
            Some(RectF::new(panel.left, top, panel.right, panel.bottom)),
        )
    };
    let total_pages = if entry_count == 0 {
        1
    } else {
        entry_count.div_ceil(per_page).max(1)
    };
    let last_page_start = if entry_count == 0 {
        0
    } else {
        ((entry_count - 1) / per_page) * per_page
    };
    let page_start = page_start_input.min(last_page_start);
    let list_rect = RectF::new(
        panel.left,
        list_top,
        panel.right,
        pagination_rect.map_or(panel.bottom, |p| p.top),
    );

    let (prev_rect, next_rect, page_label_rect) = match pagination_rect {
        Some(pag) => {
            let inset_y = 4.0;
            let top = pag.top + inset_y;
            let bottom = (pag.bottom - inset_y).max(top);
            let btn_w = (pag.width() * 0.38).clamp(0.0, 220.0);
            let prev = RectF::new(pag.left + 4.0, top, pag.left + 4.0 + btn_w, bottom);
            let next = RectF::new(pag.right - 4.0 - btn_w, top, pag.right - 4.0, bottom);
            let label = RectF::new(prev.right, top, next.left, bottom);
            (Some(prev), Some(next), Some(label))
        }
        None => (None, None, None),
    };

    OutlineGeometry {
        panel,
        divider,
        editor,
        title_rect,
        close_rect,
        list_rect,
        pagination_rect,
        prev_rect,
        next_rect,
        page_label_rect,
        per_page,
        page_start,
        total_pages,
        entry_count,
        vertical_divider,
    }
}

/// Truncates `text` by grapheme clusters so its measured width fits
/// `max_width`, appending `…` when anything was dropped and it fits.
fn truncate_to_width(
    fonts: &mut SwashFontEngine,
    text: &str,
    max_width: f32,
    size_px: f32,
) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    let full = fonts.measure_text(text, WriterFontFamily::Gothic, size_px, 0);
    if full <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_w = fonts.measure_text(ellipsis, WriterFontFamily::Gothic, size_px, 0);
    let budget = (max_width - ellipsis_w).max(0.0);
    let mut out = String::new();
    for cluster in text.graphemes(true) {
        let candidate_w = fonts.measure_text(
            &format!("{out}{cluster}"),
            WriterFontFamily::Gothic,
            size_px,
            0,
        );
        if candidate_w > budget {
            break;
        }
        out.push_str(cluster);
    }
    if fonts.measure_text(&out, WriterFontFamily::Gothic, size_px, 0) + ellipsis_w <= max_width {
        out.push_str(ellipsis);
    }
    out
}

fn intersect(a: RectF, b: RectF) -> RectF {
    RectF::new(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    )
}

/// Renders the outline panel (title bar, entry rows, pagination bar)
/// into `canvas` at the geometry's panel rect. Pure black/white:
/// focused title = black on white-inverted, selected row = inverted.
pub fn render_outline_panel(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    geometry: &OutlineGeometry,
    entries: &[OutlineEntry],
    selected: usize,
    focused: bool,
) {
    let panel = geometry.panel;
    canvas.fill_rect(panel, 0xFF);

    // Title bar.
    let title = geometry.title_rect;
    if focused {
        canvas.fill_rect(title, 0x00);
    } else {
        canvas.fill_rect(title, 0xFF);
        canvas.stroke_rect(title, 2.0, 0x00);
    }
    let fg = if focused { 0xFF } else { 0x00 };
    let weight = if focused { 2 } else { 0 };
    let title_clip = RectF::new(
        title.left + 12.0,
        title.top,
        geometry.close_rect.left - 8.0,
        title.bottom,
    );
    fonts.draw_text(
        canvas,
        "アウトライン",
        title.left + 12.0,
        title.center_y() + OUTLINE_FONT_SIZE * 0.34,
        WriterFontFamily::Gothic,
        OUTLINE_FONT_SIZE,
        weight,
        fg,
        Some(title_clip),
    );
    fonts.draw_text_centered(
        canvas,
        "×",
        geometry.close_rect,
        WriterFontFamily::Gothic,
        28.0,
        weight,
        fg,
    );

    // Entry rows (or the empty-state message).
    let list = geometry.list_rect;
    if entries.is_empty() {
        let y = list.top + OUTLINE_FONT_SIZE + 10.0;
        fonts.draw_text(
            canvas,
            "見出しなし（行頭に # を入力）",
            list.left + 12.0,
            y,
            WriterFontFamily::Gothic,
            22.0,
            0,
            0x00,
            Some(list),
        );
    } else {
        let visible_end = (geometry.page_start + geometry.per_page).min(entries.len());
        for (vi, entry) in entries[geometry.page_start..visible_end].iter().enumerate() {
            let absolute = geometry.page_start + vi;
            let row = intersect(geometry.row_rect(vi), list);
            if row.width() <= 0.0 || row.height() <= 0.0 {
                continue;
            }
            let is_selected = absolute == selected;
            if is_selected {
                canvas.fill_rect(row, 0x00);
            }
            let fg = if is_selected { 0xFF } else { 0x00 };
            let row_weight = if is_selected { 2 } else { 0 };
            let count_text = format!("{}字", entry.section_chars);
            let count_w = fonts.measure_text(
                &count_text,
                WriterFontFamily::Gothic,
                OUTLINE_COUNT_FONT_SIZE,
                0,
            );
            let count_x = panel.right - 12.0 - count_w;
            let level = usize::from(entry.level.clamp(1, 6));
            let title_x = panel.left + 12.0 + (level - 1) as f32 * OUTLINE_INDENT_PER_LEVEL;
            let baseline = row.center_y() + OUTLINE_FONT_SIZE * 0.34;
            let max_title_w = (count_x - 8.0 - title_x).max(0.0);
            let display_title =
                truncate_to_width(fonts, &entry.title, max_title_w, OUTLINE_FONT_SIZE);
            let title_clip = RectF::new(title_x, row.top, count_x - 8.0, row.bottom);
            fonts.draw_text(
                canvas,
                &display_title,
                title_x,
                baseline,
                WriterFontFamily::Gothic,
                OUTLINE_FONT_SIZE,
                row_weight,
                fg,
                Some(title_clip),
            );
            let count_clip = RectF::new(count_x, row.top, panel.right - 4.0, row.bottom);
            fonts.draw_text(
                canvas,
                &count_text,
                count_x,
                row.center_y() + OUTLINE_COUNT_FONT_SIZE * 0.34,
                WriterFontFamily::Gothic,
                OUTLINE_COUNT_FONT_SIZE,
                row_weight,
                fg,
                Some(count_clip),
            );
        }
    }

    // Pagination bar.
    if let (Some(pag), Some(prev), Some(next), Some(label)) = (
        geometry.pagination_rect,
        geometry.prev_rect,
        geometry.next_rect,
        geometry.page_label_rect,
    ) {
        let _ = pag;
        for (rect, text) in [(prev, "◀ 前へ"), (next, "次へ ▶")] {
            canvas.fill_rect(rect, 0xFF);
            canvas.stroke_rect(rect, 2.0, 0x00);
            fonts.draw_text_centered(canvas, text, rect, WriterFontFamily::Gothic, 20.0, 0, 0x00);
        }
        let page_text = format!(
            "{}/{}",
            geometry.page_start / geometry.per_page.max(1) + 1,
            geometry.total_pages
        );
        fonts.draw_text_centered(
            canvas,
            &page_text,
            label,
            WriterFontFamily::Gothic,
            20.0,
            0,
            0x00,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineTouchAction {
    /// The title-bar `×` button.
    Close,
    PrevPage,
    NextPage,
    /// Absolute entry index to jump to.
    SelectEntry(usize),
    /// Inside the panel but not on a button or entry row.
    PanelBackground,
    None,
}

pub fn hit_test_outline(geometry: &OutlineGeometry, x: f32, y: f32) -> OutlineTouchAction {
    if geometry.close_rect.contains(x, y) {
        return OutlineTouchAction::Close;
    }
    if let Some(rect) = geometry.prev_rect {
        if rect.contains(x, y) {
            return OutlineTouchAction::PrevPage;
        }
    }
    if let Some(rect) = geometry.next_rect {
        if rect.contains(x, y) {
            return OutlineTouchAction::NextPage;
        }
    }
    if geometry.list_rect.contains(x, y) {
        let vi = ((y - geometry.list_rect.top) / OUTLINE_ROW_HEIGHT) as usize;
        let absolute = geometry.page_start + vi;
        if vi < geometry.per_page
            && absolute < geometry.entry_count
            && geometry.row_rect(vi).contains(x, y)
        {
            return OutlineTouchAction::SelectEntry(absolute);
        }
        return OutlineTouchAction::PanelBackground;
    }
    if geometry.panel.contains(x, y) {
        return OutlineTouchAction::PanelBackground;
    }
    OutlineTouchAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(para_idx: usize, level: u8, title: &str, chars: usize) -> OutlineEntry {
        OutlineEntry {
            para_idx,
            start_byte: para_idx * 10,
            level,
            title: title.to_string(),
            section_end_para: para_idx + 1,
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
        let entries: Vec<OutlineEntry> =
            (0..30).map(|i| sample_entry(i, 1, "見出し", 10)).collect();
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
        // Regression (Phase 4B review P1): the blank gap below the
        // last visible row (rows do not fill the list rect when
        // pagination is reserved) must not hit the next page's
        // hidden first entry.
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
        let clipped = truncate_to_width(&mut fonts, &long, 100.0, OUTLINE_FONT_SIZE);
        assert!(
            fonts.measure_text(&clipped, WriterFontFamily::Gothic, OUTLINE_FONT_SIZE, 0) <= 100.0
        );
        assert!(clipped.ends_with('…'));
        assert_eq!(
            truncate_to_width(&mut fonts, "短い", 1000.0, OUTLINE_FONT_SIZE),
            "短い"
        );
        assert_eq!(
            truncate_to_width(&mut fonts, "短い", 0.0, OUTLINE_FONT_SIZE),
            ""
        );
    }
}
