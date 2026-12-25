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

use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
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
    let mut used_w = 0.0f32;
    for cluster in text.graphemes(true) {
        let cluster_w = fonts.measure_text(cluster, WriterFontFamily::Gothic, size_px, 0);
        if used_w + cluster_w > budget {
            break;
        }
        used_w += cluster_w;
        out.push_str(cluster);
    }
    if used_w + ellipsis_w <= max_width {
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
        TextStyle::new(WriterFontFamily::Gothic, OUTLINE_FONT_SIZE, weight, fg),
        Some(title_clip),
    );
    fonts.draw_text_centered(
        canvas,
        "×",
        geometry.close_rect,
        TextStyle::new(WriterFontFamily::Gothic, 28.0, weight, fg),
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
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x00),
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
                TextStyle::new(WriterFontFamily::Gothic, OUTLINE_FONT_SIZE, row_weight, fg),
                Some(title_clip),
            );
            let count_clip = RectF::new(count_x, row.top, panel.right - 4.0, row.bottom);
            fonts.draw_text(
                canvas,
                &count_text,
                count_x,
                row.center_y() + OUTLINE_COUNT_FONT_SIZE * 0.34,
                TextStyle::new(
                    WriterFontFamily::Gothic,
                    OUTLINE_COUNT_FONT_SIZE,
                    row_weight,
                    fg,
                ),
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
            fonts.draw_text_centered(
                canvas,
                text,
                rect,
                TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x00),
            );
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
            TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x00),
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
mod tests;
