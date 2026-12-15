use crate::config::{ScreenOrientation, WriterFontFamily};
use crate::ime::{KkcCandidate, WritingDirection};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{
    compute_page_numbers, format_genko_sheets, map_for_vertical, page_step_next, page_step_prev,
    place_horizontal, place_vertical, AbsoluteClauseSpan, PhantomDeletionGap, PhantomLayoutView,
    RecoveryCandidate, RecoveryKind,
};
use std::cmp::Ordering;
use std::ops::RangeInclusive;

pub const STATUS_BAR_HEIGHT: f32 = 76.0;
pub const MARGIN_H: f32 = 72.0;
pub const MARGIN_TOP: f32 = 64.0;
pub const MARGIN_BOTTOM_BASE: f32 = 48.0;
pub const MENU_TRIGGER_W: f32 = 160.0;

pub fn menu_trigger_rect(logical_w: usize, logical_h: usize) -> RectF {
    let w = logical_w as f32;
    let h = logical_h as f32;
    RectF::new(w - MENU_TRIGGER_W, h - STATUS_BAR_HEIGHT, w, h)
}

pub fn bt_badge_rect(logical_w: usize, logical_h: usize) -> RectF {
    let trig = menu_trigger_rect(logical_w, logical_h);
    RectF::new(trig.left - 128.0, trig.top, trig.left, trig.bottom)
}

#[derive(Debug, Clone)]
pub struct CandidateSlotLayout {
    pub candidate_index: usize,
    pub display_number: usize,
    pub surface: String,
    pub selected: bool,
    pub rect: RectF,
}

#[derive(Debug, Clone)]
pub struct CandidateBarLayout {
    pub slots: Vec<CandidateSlotLayout>,
    pub visible_range: RangeInclusive<usize>,
    pub page_badge_label: String,
    pub page_badge_rect: RectF,
    pub next_page_start_index: usize,
    pub note_text: Option<String>,
    pub note_rect: Option<RectF>,
    pub note_text_size_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateTapAction {
    PickCandidate(usize),
    FocusCandidate(usize),
}

impl CandidateBarLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<CandidateTapAction> {
        for slot in &self.slots {
            if slot.rect.contains(x, y) {
                return Some(CandidateTapAction::PickCandidate(slot.candidate_index));
            }
        }
        if self.page_badge_rect.contains(x, y) {
            return Some(CandidateTapAction::FocusCandidate(
                self.next_page_start_index,
            ));
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryDialogAction {
    None,
    Accept,
    Discard,
    Defer,
}

pub struct RecoveryDialogLayout {
    pub card: RectF,
    pub header_div_y: f32,
    pub accept_btn: RectF,
    pub discard_btn: RectF,
    pub defer_btn: RectF,
}

pub fn compute_recovery_dialog_layout(logical_w: usize, logical_h: usize) -> RecoveryDialogLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 64.0).min(820.0);
    let card_h = (h - 96.0).min(560.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let inner_left = card.left + 28.0;
    let inner_right = card.right - 28.0;
    let header_div_y = card.top + 68.0;

    let primary_top = card.bottom - 166.0;
    let primary_bottom = card.bottom - 100.0;
    let half_w = (inner_right - inner_left - 16.0) * 0.5;
    let accept_btn = RectF::new(inner_left, primary_top, inner_left + half_w, primary_bottom);
    let discard_btn = RectF::new(
        inner_left + half_w + 16.0,
        primary_top,
        inner_right,
        primary_bottom,
    );
    let defer_btn = RectF::new(
        inner_left,
        card.bottom - 84.0,
        inner_right,
        card.bottom - 24.0,
    );

    RecoveryDialogLayout {
        card,
        header_div_y,
        accept_btn,
        discard_btn,
        defer_btn,
    }
}

fn format_duration_jp(secs: u64) -> String {
    if secs < 60 {
        format!("{}秒", secs)
    } else if secs < 3600 {
        format!("{}分", secs / 60)
    } else if secs < 86_400 {
        format!("{}時間", secs / 3600)
    } else {
        format!("{}日", secs / 86_400)
    }
}

fn draw_dialog_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    primary: bool,
    font_size: f32,
) {
    if primary {
        canvas.fill_rect(rect, 0x00);
    } else {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
    }
    fonts.draw_text_centered(
        canvas,
        label,
        rect,
        WriterFontFamily::Gothic,
        font_size,
        if primary { 2 } else { 0 },
        if primary { 0xFF } else { 0x00 },
    );
}

pub fn render_recovery_dialog(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    candidate: &RecoveryCandidate,
    remaining_count: usize,
) {
    let layout = compute_recovery_dialog_layout(canvas.width, canvas.height);
    let c = layout.card;
    let inner_left = c.left + 28.0;
    let inner_right = c.right - 28.0;
    let text_clip = RectF::new(inner_left, c.top + 8.0, inner_right, c.bottom - 8.0);

    // Crisp E-Ink modal card with bold frame
    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    fonts.draw_text(
        canvas,
        "未保存・バックアップの復旧確認",
        inner_left,
        c.top + 46.0,
        WriterFontFamily::Gothic,
        26.0,
        2,
        0x00,
        Some(text_clip),
    );
    if remaining_count > 1 {
        let badge = format!("残り {}件", remaining_count);
        let bw = fonts.measure_text(&badge, WriterFontFamily::Gothic, 21.0, 0);
        fonts.draw_text(
            canvas,
            &badge,
            inner_right - bw,
            c.top + 44.0,
            WriterFontFamily::Gothic,
            21.0,
            0,
            0x33,
            Some(text_clip),
        );
    }
    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.header_div_y,
        2.0,
        0x00,
    );

    let file_line = format!(
        "原稿: {}  「{}」",
        candidate.draft_id, candidate.recovery_summary.title_preview
    );
    fonts.draw_text(
        canvas,
        &file_line,
        inner_left,
        layout.header_div_y + 40.0,
        WriterFontFamily::Gothic,
        23.0,
        1,
        0x00,
        Some(text_clip),
    );

    let desc_line = match candidate.kind {
        RecoveryKind::BackupForMissingMain => {
            if candidate.main_summary.is_some() {
                "正式ファイルが空ですが、バックアップ(.bak)に内容が残っています。"
            } else {
                "正式ファイルが見つかりませんが、バックアップ(.bak)が残っています。"
            }
        }
        RecoveryKind::TempFile => {
            if candidate.main_summary.is_some() {
                "保存途中の暫定ファイル(.tmp)が残っています。どちらを使うか選んでください。"
            } else {
                "正式ファイルはありませんが、保存途中の暫定ファイル(.tmp)が残っています。"
            }
        }
    };
    fonts.draw_text(
        canvas,
        desc_line,
        inner_left,
        layout.header_div_y + 76.0,
        WriterFontFamily::Gothic,
        20.0,
        0,
        0x22,
        Some(text_clip),
    );

    let hint_y = layout.accept_btn.top - 20.0;
    let info_top = layout.header_div_y + 96.0;
    let info_bottom = (hint_y - 32.0).max(info_top + 116.0);
    let info_box = RectF::new(inner_left, info_top, inner_right, info_bottom);
    canvas.fill_rect(info_box, 0xFF);
    canvas.stroke_rect(info_box, 2.0, 0x00);

    let info_clip = RectF::new(
        info_box.left + 16.0,
        info_box.top + 8.0,
        info_box.right - 16.0,
        info_box.bottom - 8.0,
    );
    let src_tag = match candidate.kind {
        RecoveryKind::BackupForMissingMain => ".bak バックアップ",
        RecoveryKind::TempFile => ".tmp 暫定ファイル",
    };
    let line1 = format!(
        "復旧候補 [{}]: {}字 ({}枚)",
        src_tag,
        candidate.recovery_summary.char_count,
        format_genko_sheets(candidate.recovery_summary.genko_cells)
    );
    let line2 = match &candidate.main_summary {
        Some(main) => format!(
            "正式ファイル: {}字 ({}枚)",
            main.char_count,
            format_genko_sheets(main.genko_cells)
        ),
        None => "正式ファイル: なし（復旧すると復元されます）".to_string(),
    };
    let line3 = match &candidate.main_summary {
        Some(main) => {
            let rec_t = candidate.recovery_summary.last_modified_secs;
            let main_t = main.last_modified_secs;
            match rec_t.cmp(&main_t) {
                Ordering::Greater => format!(
                    "更新時刻比較: 復旧候補の方が {} 新しい",
                    format_duration_jp(rec_t - main_t)
                ),
                Ordering::Less => format!(
                    "更新時刻比較: 正式ファイルの方が {} 新しい",
                    format_duration_jp(main_t - rec_t)
                ),
                Ordering::Equal => "更新時刻比較: 同じ時刻".to_string(),
            }
        }
        None => "復旧しない場合、候補を破棄または次回まで保留できます。".to_string(),
    };

    let row_step = ((info_bottom - info_top) / 3.0).max(34.0);
    fonts.draw_text(
        canvas,
        &line1,
        info_box.left + 18.0,
        info_top + row_step * 0.72,
        WriterFontFamily::Gothic,
        22.0,
        1,
        0x00,
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line2,
        info_box.left + 18.0,
        info_top + row_step * 1.72,
        WriterFontFamily::Gothic,
        22.0,
        0,
        0x00,
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line3,
        info_box.left + 18.0,
        info_top + row_step * 2.72,
        WriterFontFamily::Gothic,
        20.0,
        0,
        0x33,
        Some(info_clip),
    );

    fonts.draw_text(
        canvas,
        "キーボード操作: [Y] 復旧 / [N] 破棄 / [Esc] 保留",
        inner_left,
        hint_y,
        WriterFontFamily::Gothic,
        19.0,
        0,
        0x44,
        Some(text_clip),
    );

    let discard_label = if candidate.main_summary.is_some() {
        "破棄して正式版を使用 (N)"
    } else {
        "候補を破棄する (N)"
    };
    draw_dialog_button(
        canvas,
        fonts,
        layout.accept_btn,
        "復旧して開く (Y)",
        true,
        23.0,
    );
    draw_dialog_button(
        canvas,
        fonts,
        layout.discard_btn,
        discard_label,
        false,
        21.0,
    );
    draw_dialog_button(
        canvas,
        fonts,
        layout.defer_btn,
        "今は保留する（次回起動時に再確認 / Esc）",
        false,
        21.0,
    );
}

pub fn hit_test_recovery_dialog(
    logical_w: usize,
    logical_h: usize,
    x: f32,
    y: f32,
) -> RecoveryDialogAction {
    let layout = compute_recovery_dialog_layout(logical_w, logical_h);
    if layout.accept_btn.contains(x, y) {
        RecoveryDialogAction::Accept
    } else if layout.discard_btn.contains(x, y) {
        RecoveryDialogAction::Discard
    } else if layout.defer_btn.contains(x, y) {
        RecoveryDialogAction::Defer
    } else {
        RecoveryDialogAction::None
    }
}

pub struct WriterRenderModel<'a> {
    pub content: &'a str,
    pub cursor_byte: usize,
    pub clause_spans: &'a [AbsoluteClauseSpan],
    pub selection_start_byte: Option<usize>,
    pub selection_end_byte: Option<usize>,
    pub file_name: &'a str,
    pub doc_dirty: bool,
    /// User-perceived grapheme count shown as `{}字`.
    pub committed_char_count: usize,
    /// 400-char genkō-yōshi occupied cell count shown as `({}枚)`.
    pub committed_genko_cells: usize,
    pub ime_mode_badge: &'a str,
    pub draft_focus_mode: bool,
    pub battery_pct: u8,
    pub is_charging: bool,
    pub bt_keyboard_connected: bool,
    pub status_notice: Option<&'a str>,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
    pub show_candidate_bar: bool,
    pub candidates: &'a [KkcCandidate],
    pub selected_candidate_index: usize,
}

pub struct WriterViewport {
    pub manual_start_unit: Option<usize>,
    pub last_total_units: usize,
    pub last_units_per_page: usize,
    pub last_cursor_start_unit: usize,
    pub last_displayed_start_unit: usize,
    pub last_rows_per_col: usize,
    pub last_horizontal_max_width: f32,
}

impl Default for WriterViewport {
    fn default() -> Self {
        Self {
            manual_start_unit: None,
            last_total_units: 1,
            last_units_per_page: 1,
            last_cursor_start_unit: 0,
            last_displayed_start_unit: 0,
            last_rows_per_col: 18,
            last_horizontal_max_width: 900.0,
        }
    }
}

impl WriterViewport {
    pub fn is_browsing(&self) -> bool {
        self.manual_start_unit.is_some()
    }

    pub fn page_prev(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_cursor_start_unit);
        let next = page_step_prev(cur, self.last_units_per_page);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        true
    }

    pub fn page_next(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_cursor_start_unit);
        let next = page_step_next(cur, self.last_units_per_page, self.last_total_units);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        true
    }

    pub fn reset_to_cursor(&mut self) -> bool {
        self.manual_start_unit.take().is_some()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_writer_screen(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    direction: WritingDirection,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    model: &WriterRenderModel<'_>,
) -> Option<CandidateBarLayout> {
    canvas.clear(0xFF);

    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let margin_bottom = MARGIN_BOTTOM_BASE + STATUS_BAR_HEIGHT;

    let layout_view = PhantomLayoutView::build(model.content, model.cursor_byte, model.phantom_gap);

    match direction {
        WritingDirection::VerticalRl => render_vertical_rl(
            canvas,
            fonts,
            viewport,
            MARGIN_H,
            MARGIN_TOP,
            width - MARGIN_H,
            height - margin_bottom,
            family,
            font_size_px,
            weight_level,
            &layout_view,
            model.clause_spans,
            model.selection_start_byte,
            model.selection_end_byte,
        ),
        WritingDirection::Horizontal => render_horizontal(
            canvas,
            fonts,
            viewport,
            MARGIN_H,
            MARGIN_TOP,
            width - MARGIN_H,
            height - margin_bottom,
            family,
            font_size_px,
            weight_level,
            &layout_view,
            model.clause_spans,
            model.selection_start_byte,
            model.selection_end_byte,
        ),
    }

    render_status_bar(canvas, fonts, viewport, direction, model);

    if model.show_candidate_bar && !model.candidates.is_empty() {
        let bar_layout = compute_candidate_bar_layout(
            canvas.width,
            canvas.height,
            model.candidates,
            model.selected_candidate_index,
            font_size_px,
            fonts,
        );
        if let Some(ref layout) = bar_layout {
            render_candidate_bar(canvas, fonts, layout);
        }
        bar_layout
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn render_vertical_rl(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    layout_view: &PhantomLayoutView<'_>,
    clause_spans: &[AbsoluteClauseSpan],
    sel_start: Option<usize>,
    sel_end: Option<usize>,
) {
    let cell_step_y = font_size_px * 1.12;
    let col_step_x = font_size_px * 1.65;
    let rows_per_col = ((bottom - top) / cell_step_y).floor().max(1.0) as usize;
    let cols_per_page = ((right - left) / col_step_x).floor().max(1.0) as usize;
    viewport.last_rows_per_col = rows_per_col;

    let content = layout_view.layout_content.as_ref();
    let placement = place_vertical(content, rows_per_col);
    let safe_cursor = layout_view.layout_cursor_byte.min(content.len());
    let cursor_col = placement.stop_cols[safe_cursor];
    let cursor_row = placement.stop_rows[safe_cursor];

    let total_cols = placement.total_cols.max(cursor_col + 1);
    let max_start_col = total_cols.saturating_sub(cols_per_page);
    let cursor_start_col = if cursor_col >= cols_per_page {
        cursor_col - cols_per_page + 1
    } else {
        0
    };

    viewport.last_total_units = total_cols;
    viewport.last_units_per_page = cols_per_page;
    viewport.last_cursor_start_unit = cursor_start_col;

    let start_col = viewport
        .manual_start_unit
        .unwrap_or(cursor_start_col)
        .min(max_start_col);
    if viewport.manual_start_unit.is_some() {
        viewport.manual_start_unit = Some(start_col);
    }
    viewport.last_displayed_start_unit = start_col;

    let end_col = start_col + cols_per_page - 1;
    let converting = clause_spans.iter().any(|s| s.is_focused);
    let sel_half_w = font_size_px * 0.56;
    let sel_half_h = cell_step_y * 0.5;

    for item in &placement.placed {
        if item.col < start_col || item.col > end_col {
            continue;
        }
        if layout_view.is_hidden(item.start_byte) {
            continue;
        }
        let vis_col = item.col - start_col;
        let center_x = right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let center_y = top + (item.row as f32) * cell_step_y + cell_step_y * 0.5;

        let is_selected = match (sel_start, sel_end) {
            (Some(s), Some(e)) => item.start_byte >= s && item.start_byte < e,
            _ => false,
        };
        let fg_gray = if is_selected {
            canvas.fill_rect(
                RectF::new(
                    center_x - sel_half_w,
                    center_y - sel_half_h,
                    center_x + sel_half_w,
                    center_y + sel_half_h,
                ),
                0x00,
            );
            0xFF
        } else {
            0x00
        };

        let glyph = map_for_vertical(item.as_str(content));
        if !glyph.text.is_empty() {
            let (gx, gy) = if glyph.shift_upper_right {
                (
                    center_x + font_size_px * 0.28,
                    center_y - font_size_px * 0.28,
                )
            } else if glyph.shift_small_kana {
                (
                    center_x + font_size_px * 0.10,
                    center_y - font_size_px * 0.12,
                )
            } else {
                (center_x, center_y)
            };
            fonts.draw_vertical_glyph_centered(
                canvas,
                &glyph.text,
                gx,
                gy,
                family,
                font_size_px,
                weight_level,
                glyph.rotate90,
                fg_gray,
            );
        }

        if let Some(span) = clause_spans
            .iter()
            .find(|s| item.start_byte >= s.start_byte && item.start_byte < s.end_byte)
        {
            let line_x = center_x + font_size_px * 0.58;
            if !converting {
                let half = cell_step_y * 0.30;
                canvas.draw_vline(line_x, center_y - half, center_y + half, 4.0, 0x00);
            } else {
                let top_gap = if item.start_byte == span.start_byte {
                    4.0
                } else {
                    0.0
                };
                let bot_gap = if item.end_byte >= span.end_byte {
                    4.0
                } else {
                    0.0
                };
                let thick = if span.is_focused { 7.0 } else { 3.0 };
                canvas.draw_vline(
                    line_x,
                    center_y - cell_step_y * 0.5 + top_gap,
                    center_y + cell_step_y * 0.5 - bot_gap,
                    thick,
                    0x00,
                );
            }
        }
    }

    if cursor_col >= start_col && cursor_col <= end_col {
        let vis_col = cursor_col - start_col;
        let cx = right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let cy = top + (cursor_row as f32) * cell_step_y + 4.0;
        canvas.draw_hline(
            cx - font_size_px * 0.42,
            cx + font_size_px * 0.42,
            cy,
            4.0,
            0x00,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_horizontal(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    layout_view: &PhantomLayoutView<'_>,
    clause_spans: &[AbsoluteClauseSpan],
    sel_start: Option<usize>,
    sel_end: Option<usize>,
) {
    let max_width = (right - left).max(font_size_px);
    let line_step_y = font_size_px * 1.52;
    let lines_per_page = ((bottom - top) / line_step_y).floor().max(1.0) as usize;
    viewport.last_horizontal_max_width = max_width;

    let content = layout_view.layout_content.as_ref();
    let placement = place_horizontal(content, max_width, font_size_px, |cluster| {
        fonts.measure_text(cluster, family, font_size_px, weight_level)
    });
    let safe_cursor = layout_view.layout_cursor_byte.min(content.len());
    let cursor_line = placement.stop_lines[safe_cursor];
    let cursor_x = placement.stop_x[safe_cursor];

    let total_lines = placement.total_lines.max(cursor_line + 1);
    let max_start_line = total_lines.saturating_sub(lines_per_page);
    let cursor_start_line = if cursor_line >= lines_per_page {
        cursor_line - lines_per_page + 1
    } else {
        0
    };

    viewport.last_total_units = total_lines;
    viewport.last_units_per_page = lines_per_page;
    viewport.last_cursor_start_unit = cursor_start_line;

    let start_line = viewport
        .manual_start_unit
        .unwrap_or(cursor_start_line)
        .min(max_start_line);
    if viewport.manual_start_unit.is_some() {
        viewport.manual_start_unit = Some(start_line);
    }
    viewport.last_displayed_start_unit = start_line;

    let end_line = start_line + lines_per_page - 1;
    let converting = clause_spans.iter().any(|s| s.is_focused);

    for item in &placement.placed {
        if item.line < start_line || item.line > end_line {
            continue;
        }
        if layout_view.is_hidden(item.start_byte) {
            continue;
        }
        let vis_line = item.line - start_line;
        let baseline_y = top + (vis_line as f32) * line_step_y + font_size_px;
        let gx = left + item.x;

        let is_selected = match (sel_start, sel_end) {
            (Some(s), Some(e)) => item.start_byte >= s && item.start_byte < e,
            _ => false,
        };
        let fg_gray = if is_selected {
            canvas.fill_rect(
                RectF::new(
                    gx,
                    baseline_y - font_size_px * 0.92,
                    gx + item.w,
                    baseline_y + font_size_px * 0.22,
                ),
                0x00,
            );
            0xFF
        } else {
            0x00
        };

        fonts.draw_text(
            canvas,
            item.as_str(content),
            gx,
            baseline_y,
            family,
            font_size_px,
            weight_level,
            fg_gray,
            None,
        );

        if let Some(span) = clause_spans
            .iter()
            .find(|s| item.start_byte >= s.start_byte && item.start_byte < s.end_byte)
        {
            let line_y = baseline_y + font_size_px * 0.16;
            if !converting {
                canvas.draw_hline(gx + 3.0, gx + item.w - 3.0, line_y, 4.0, 0x00);
            } else {
                let left_gap = if item.start_byte == span.start_byte {
                    3.0
                } else {
                    0.0
                };
                let right_gap = if item.end_byte >= span.end_byte {
                    3.0
                } else {
                    0.0
                };
                let thick = if span.is_focused { 7.0 } else { 3.0 };
                canvas.draw_hline(gx + left_gap, gx + item.w - right_gap, line_y, thick, 0x00);
            }
        }
    }

    if cursor_line >= start_line && cursor_line <= end_line {
        let vis_line = cursor_line - start_line;
        let baseline_y = top + (vis_line as f32) * line_step_y + font_size_px;
        let cx = left + cursor_x;
        canvas.draw_vline(
            cx,
            baseline_y - font_size_px * 0.88,
            baseline_y + font_size_px * 0.18,
            4.0,
            0x00,
        );
    }
}

fn render_status_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &WriterViewport,
    direction: WritingDirection,
    model: &WriterRenderModel<'_>,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let bar_top = h - STATUS_BAR_HEIGHT;
    let trig = menu_trigger_rect(canvas.width, canvas.height);
    let bt_rect = bt_badge_rect(canvas.width, canvas.height);

    canvas.fill_rect(RectF::new(0.0, bar_top, w, h), 0xFF);
    canvas.draw_hline(0.0, w, bar_top, 2.0, 0x00);

    // Right-most menu trigger (geometric 3-bar hamburger icon + "設定")
    canvas.draw_vline(trig.left, bar_top + 10.0, h - 10.0, 2.0, 0x00);
    let trig_font_size = 24.0;
    let label = "設定";
    let text_w = fonts.measure_text(label, WriterFontFamily::Gothic, trig_font_size, 2);
    let icon_w = 22.0f32;
    let bar_h = 3.0f32;
    let bar_gap = 5.0f32;
    let icon_h = 3.0 * bar_h + 2.0 * bar_gap;
    let icon_text_gap = 10.0f32;
    let total_w = icon_w + icon_text_gap + text_w;
    let start_x = trig.center_x() - total_w * 0.5;
    let icon_top = trig.center_y() - icon_h * 0.5;
    for i in 0..3 {
        let y = icon_top + (i as f32) * (bar_h + bar_gap);
        canvas.fill_rect(RectF::new(start_x, y, start_x + icon_w, y + bar_h), 0x00);
    }
    let text_baseline_y = trig.center_y() + trig_font_size * 0.34;
    fonts.draw_text(
        canvas,
        label,
        start_x + icon_w + icon_text_gap,
        text_baseline_y,
        WriterFontFamily::Gothic,
        trig_font_size,
        2,
        0x00,
        Some(trig),
    );

    if model.show_candidate_bar {
        return;
    }

    // BT keyboard status badge (tappable to open [ 接続 ] tab)
    canvas.draw_vline(bt_rect.left, bar_top + 14.0, h - 14.0, 1.5, 0x88);
    let bt_label = if model.bt_keyboard_connected {
        "KB接続"
    } else {
        "KB未接続"
    };
    let bt_weight = if model.bt_keyboard_connected { 2 } else { 0 };
    fonts.draw_text_centered(
        canvas,
        bt_label,
        bt_rect,
        WriterFontFamily::Gothic,
        21.0,
        bt_weight,
        if model.bt_keyboard_connected {
            0x00
        } else {
            0x55
        },
    );

    let baseline_y = bar_top + STATUS_BAR_HEIGHT * 0.64;
    let clip = RectF::new(16.0, bar_top, bt_rect.left - 12.0, h);

    if let Some(notice) = model.status_notice {
        fonts.draw_text(
            canvas,
            notice,
            24.0,
            baseline_y,
            WriterFontFamily::Gothic,
            24.0,
            2,
            0x00,
            Some(clip),
        );
        return;
    }

    let (cur_page, total_pages) = compute_page_numbers(
        viewport.last_displayed_start_unit,
        viewport.last_units_per_page,
        viewport.last_total_units,
    );
    let dirty_mark = if model.doc_dirty { "*" } else { "" };
    let focus_tag = if model.draft_focus_mode {
        " [集中]"
    } else {
        ""
    };
    let browse_tag = if viewport.is_browsing() {
        " [閲覧]"
    } else {
        ""
    };
    let bat_str = if model.battery_pct <= 100 {
        if model.is_charging {
            format!("充電{}%", model.battery_pct)
        } else {
            format!("{}%", model.battery_pct)
        }
    } else {
        String::new()
    };

    let status_line = format!(
        "[{}] {}  {}{}  {}字({}枚)  {}/{}{}{}{}",
        model.ime_mode_badge,
        direction.jp_short(),
        model.file_name,
        dirty_mark,
        model.committed_char_count,
        format_genko_sheets(model.committed_genko_cells),
        cur_page,
        total_pages,
        focus_tag,
        browse_tag,
        if bat_str.is_empty() {
            String::new()
        } else {
            format!("  {}", bat_str)
        }
    );

    fonts.draw_text(
        canvas,
        &status_line,
        24.0,
        baseline_y,
        WriterFontFamily::Gothic,
        23.0,
        0,
        0x00,
        Some(clip),
    );
}

pub fn compute_candidate_bar_layout(
    logical_w: usize,
    logical_h: usize,
    candidates: &[KkcCandidate],
    selected_index: usize,
    body_font_size_px: f32,
    fonts: &mut SwashFontEngine,
) -> Option<CandidateBarLayout> {
    if candidates.is_empty() {
        return None;
    }
    let safe_sel = selected_index.min(candidates.len() - 1);
    let bar_top = logical_h as f32 - STATUS_BAR_HEIGHT;
    let divider_x = menu_trigger_rect(logical_w, logical_h).left;
    let strip_left = 20.0f32;
    let strip_right = (divider_x - 12.0).max(strip_left + 160.0);
    let total_avail_w = strip_right - strip_left;

    let pill_top = bar_top + 9.0;
    let pill_bottom = logical_h as f32 - 9.0;
    let page_badge_w = 86.0f32;
    let page_badge_rect = RectF::new(
        strip_right - page_badge_w,
        pill_top,
        strip_right,
        pill_bottom,
    );

    let note_text_size = (body_font_size_px * 0.55).clamp(22.0, 30.0);
    let note_bar_h = (note_text_size + 14.0).clamp(38.0, 44.0);
    let active_note = candidates[safe_sel]
        .note
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("▶ {}", s));

    let note_rect = active_note.as_ref().map(|note| {
        let bottom = bar_top - 4.0;
        let top = bottom - note_bar_h;
        let desired_w =
            fonts.measure_text(note, WriterFontFamily::Gothic, note_text_size, 0) + 28.0;
        let nw = desired_w.clamp(120.0, total_avail_w);
        RectF::new(strip_left, top, strip_left + nw, bottom)
    });

    let cand_zone_right = (page_badge_rect.left - 12.0).max(strip_left + 120.0);
    let cand_zone_w = cand_zone_right - strip_left;

    // Partition candidates into pages of up to 5 items fitting cand_zone_w
    let mut pages: Vec<RangeInclusive<usize>> = Vec::new();
    let mut idx = 0usize;
    while idx < candidates.len() {
        let page_start = idx;
        let mut used_w = 0.0f32;
        let mut count = 0usize;
        while idx < candidates.len() && count < 5 {
            let label = format!("{}:{}", count + 1, candidates[idx].surface);
            let slot_w = (fonts.measure_text(&label, WriterFontFamily::Gothic, 26.0, 0) + 32.0)
                .min(cand_zone_w);
            let gap = if count > 0 { 10.0 } else { 0.0 };
            if count > 0 && used_w + gap + slot_w > cand_zone_w {
                break;
            }
            used_w += gap + slot_w;
            count += 1;
            idx += 1;
        }
        pages.push(page_start..=(idx - 1));
    }

    let page_idx = pages
        .iter()
        .position(|r| r.contains(&safe_sel))
        .unwrap_or(0);
    let visible_range = pages[page_idx].clone();
    let next_page_idx = (page_idx + 1) % pages.len();
    let next_page_start = *pages[next_page_idx].start();

    let mut slots = Vec::new();
    let mut x = strip_left;
    for (i, cand_idx) in visible_range.clone().enumerate() {
        let label = format!("{}:{}", i + 1, candidates[cand_idx].surface);
        let slot_w = (fonts.measure_text(&label, WriterFontFamily::Gothic, 26.0, 0) + 32.0)
            .min(cand_zone_right - x)
            .max(48.0);
        let rect = RectF::new(x, pill_top, (x + slot_w).min(cand_zone_right), pill_bottom);
        slots.push(CandidateSlotLayout {
            candidate_index: cand_idx,
            display_number: i + 1,
            surface: candidates[cand_idx].surface.clone(),
            selected: cand_idx == safe_sel,
            rect,
        });
        x = rect.right + 10.0;
    }

    Some(CandidateBarLayout {
        slots,
        visible_range,
        page_badge_label: format!("{}/{}", page_idx + 1, pages.len()),
        page_badge_rect,
        next_page_start_index: next_page_start,
        note_text: active_note,
        note_rect,
        note_text_size_px: note_text_size,
    })
}

fn render_candidate_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &CandidateBarLayout,
) {
    for slot in &layout.slots {
        if slot.selected {
            canvas.fill_rect(slot.rect, 0x00);
        } else {
            canvas.fill_rect(slot.rect, 0xFF);
            canvas.stroke_rect(slot.rect, 2.0, 0x00);
        }
        let label = format!("{}:{}", slot.display_number, slot.surface);
        fonts.draw_text_centered(
            canvas,
            &label,
            slot.rect,
            WriterFontFamily::Gothic,
            26.0,
            if slot.selected { 2 } else { 0 },
            if slot.selected { 0xFF } else { 0x00 },
        );
    }

    canvas.fill_rect(layout.page_badge_rect, 0xFF);
    canvas.stroke_rect(layout.page_badge_rect, 2.0, 0x00);
    fonts.draw_text_centered(
        canvas,
        &layout.page_badge_label,
        layout.page_badge_rect,
        WriterFontFamily::Gothic,
        22.0,
        0,
        0x00,
    );

    if let (Some(ref note), Some(rect)) = (&layout.note_text, layout.note_rect) {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
        let baseline_y = rect.center_y() + layout.note_text_size_px * 0.34;
        fonts.draw_text(
            canvas,
            note,
            rect.left + 14.0,
            baseline_y,
            WriterFontFamily::Gothic,
            layout.note_text_size_px,
            0,
            0x00,
            Some(rect),
        );
    }
}

/// Renders the native Japanese sleep screen ("一行書けば、一行進む。") directly on Kobo
/// matching the user's current orientation, writing direction, font family, and weight.
pub fn render_sleep_screen_native(
    native_w: usize,
    native_h: usize,
    orientation: ScreenOrientation,
    direction: WritingDirection,
    family: WriterFontFamily,
    weight_level: i8,
    fonts: &mut SwashFontEngine,
) -> Vec<u8> {
    let lines = ["一行書けば、", "一行進む。"];
    let (lw, lh) = orientation.logical_size(native_w, native_h);
    let mut canvas = GrayCanvas::new(lw, lh);
    canvas.clear(0xFF);

    let max_chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
    let line_count = lines.len() as f32;
    let target_px = 142.0f32;

    match direction {
        WritingDirection::VerticalRl => {
            let max_by_h = (lh as f32 * 0.90) / (max_chars * 1.04);
            let max_by_w = (lw as f32 * 0.84) / (1.0 + (line_count - 1.0) * 1.55);
            let fsize = target_px.min(max_by_h).min(max_by_w).max(48.0);
            let cell_y = fsize * 1.04;
            let col_x = fsize * 1.55;
            let total_w = (line_count - 1.0) * col_x;
            let right_center_x = lw as f32 * 0.5 + total_w * 0.5;
            let total_h = max_chars * cell_y;
            let start_y = (lh as f32 - total_h) * 0.5 + cell_y * 0.5;

            for (ci, line) in lines.iter().enumerate() {
                let cx = right_center_x - (ci as f32) * col_x;
                for (ri, ch) in line.chars().enumerate() {
                    let cy = start_y + (ri as f32) * cell_y;
                    let glyph_text = ch.to_string();
                    let g = map_for_vertical(&glyph_text);
                    let (gx, gy) = if g.shift_upper_right {
                        (cx + fsize * 0.28, cy - fsize * 0.28)
                    } else {
                        (cx, cy)
                    };
                    if !g.text.is_empty() {
                        fonts.draw_vertical_glyph_centered(
                            &mut canvas,
                            &g.text,
                            gx,
                            gy,
                            family,
                            fsize,
                            weight_level,
                            g.rotate90,
                            0x00,
                        );
                    }
                }
            }
        }
        WritingDirection::Horizontal => {
            let max_by_w = (lw as f32 * 0.90) / (max_chars * 1.02);
            let max_by_h = (lh as f32 * 0.84) / (1.0 + (line_count - 1.0) * 1.48);
            let fsize = target_px.min(max_by_w).min(max_by_h).max(48.0);
            let line_step = fsize * 1.48;
            let total_h = (line_count - 1.0) * line_step + fsize;
            let start_y = (lh as f32 - total_h) * 0.5 + fsize * 0.85;

            for (li, line) in lines.iter().enumerate() {
                let tw = fonts.measure_text(line, family, fsize, weight_level);
                let x = (lw as f32 - tw) * 0.5;
                let y = start_y + (li as f32) * line_step;
                fonts.draw_text(
                    &mut canvas,
                    line,
                    x,
                    y,
                    family,
                    fsize,
                    weight_level,
                    0x00,
                    None,
                );
            }
        }
    }

    let mut native = vec![0xFFu8; native_w * native_h];
    canvas.project_to_native(orientation, native_w, native_h, &mut native);
    native
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::font::ResolvedGlyph;

    fn render_vertical_sample(fonts: &mut SwashFontEngine, text: &str) -> GrayCanvas {
        let mut canvas = GrayCanvas::new(1448, 1072);
        let mut viewport = WriterViewport::default();
        let model = WriterRenderModel {
            content: text,
            cursor_byte: text.len(),
            clause_spans: &[],
            selection_start_byte: None,
            selection_end_byte: None,
            file_name: "draft.txt",
            doc_dirty: false,
            committed_char_count: 3,
            committed_genko_cells: 3,
            ime_mode_badge: "あ",
            draft_focus_mode: false,
            battery_pct: 90,
            is_charging: false,
            bt_keyboard_connected: true,
            status_notice: None,
            phantom_gap: None,
            show_candidate_bar: false,
            candidates: &[],
            selected_candidate_index: 0,
        };
        render_writer_screen(
            &mut canvas,
            fonts,
            &mut viewport,
            WritingDirection::VerticalRl,
            WriterFontFamily::Mincho,
            44.0,
            0,
            &model,
        );
        canvas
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

        let require_real_assets = crate::sys_util::env_flag_enabled("MOMOJI_REQUIRE_REAL_ASSETS");
        let fonts_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/momoji-assets")
            .join("fonts");
        let serif_path = fonts_dir.join("NotoSerifJP-VF.ttf");
        if serif_path.is_file() {
            let mut real_nfd = SwashFontEngine::load_from_dir(&fonts_dir);
            let mut real_nfc = SwashFontEngine::load_from_dir(&fonts_dir);
            let mut real_stripped = SwashFontEngine::load_from_dir(&fonts_dir);

            let canvas_nfd =
                render_vertical_sample(&mut real_nfd, "か\u{3099}は\u{309A}ウ\u{3099}");
            let canvas_nfc = render_vertical_sample(&mut real_nfc, "がぱヴ");
            let canvas_stripped = render_vertical_sample(&mut real_stripped, "かはウ");

            assert_eq!(canvas_nfd.pixels, canvas_nfc.pixels);
            assert_ne!(canvas_nfd.pixels, canvas_stripped.pixels);
        } else if require_real_assets {
            panic!(
                "MOMOJI_REQUIRE_REAL_ASSETS=1 requires {}; run `cargo run --release -p xtask -- prepare-assets` first",
                serif_path.display()
            );
        }
    }
}
