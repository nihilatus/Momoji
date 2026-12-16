use crate::config::{ScreenOrientation, WriterFontFamily};
use crate::ime::{ImeRenderState, KkcCandidate, WritingDirection};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{
    compute_page_numbers, diff_hunk_index_at, diff_paragraph_inline, format_genko_sheets,
    map_for_vertical, map_para_across_diff, page_step_next, page_step_prev, place_horizontal,
    place_horizontal_paragraph, place_vertical, place_vertical_paragraph, AbsoluteClauseSpan,
    DiffHunk, DiffKind, HorizontalClusterStop, LayoutKey, PaneLayoutCache, ParagraphLayout,
    ParagraphPlaced, ParagraphTree, PhantomDeletionGap, PhantomLayoutView, RecoveryCandidate,
    RecoveryKind, UnitParaLocation, VerticalClusterStop, ViewportAnchor, WriterDocumentBuffer,
};
use std::cmp::Ordering;
use std::ops::{Range, RangeInclusive};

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

/// Phase 4A split-screen constants: title bar height and divider thickness.
pub const SPLIT_TITLE_HEIGHT: f32 = 34.0;
pub const SPLIT_DIVIDER_THICKNESS: f32 = 3.0;

/// Geometry of the two split panes in logical coordinates. Pane rects
/// exclude the global status bar strip at the bottom of the screen and
/// exclude the 3px divider between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitGeometry {
    pub primary: RectF,
    pub secondary: RectF,
    pub divider: RectF,
    /// True when panes sit side by side (vertical divider).
    pub vertical_divider: bool,
}

impl SplitGeometry {
    pub fn pane_rect(self, primary: bool) -> RectF {
        if primary {
            self.primary
        } else {
            self.secondary
        }
    }

    pub fn title_rect(self, primary: bool) -> RectF {
        let r = self.pane_rect(primary);
        RectF::new(r.left, r.top, r.right, r.top + SPLIT_TITLE_HEIGHT)
    }
}

/// Computes split geometry per Phase 4A rules:
/// - Landscape logical screen (`w >= h`) or vertical-RL writing: side-by-side
///   panes. Vertical-RL places Primary on the right / Secondary on the left
///   (right-to-left reading flow); horizontal places Primary left.
/// - Portrait logical screen with horizontal writing: stacked panes,
///   Primary on top, Secondary below.
pub fn compute_split_geometry(
    logical_w: usize,
    logical_h: usize,
    direction: WritingDirection,
) -> SplitGeometry {
    let w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(0.0);
    let side_by_side = logical_w >= logical_h || direction == WritingDirection::VerticalRl;
    if side_by_side {
        let first_w = ((logical_w as f32 - SPLIT_DIVIDER_THICKNESS) * 0.5)
            .floor()
            .max(0.0);
        let divider = RectF::new(first_w, 0.0, first_w + SPLIT_DIVIDER_THICKNESS, avail_h);
        let left = RectF::new(0.0, 0.0, first_w, avail_h);
        let right = RectF::new(first_w + SPLIT_DIVIDER_THICKNESS, 0.0, w, avail_h);
        let (primary, secondary) = if direction == WritingDirection::VerticalRl {
            (right, left)
        } else {
            (left, right)
        };
        SplitGeometry {
            primary,
            secondary,
            divider,
            vertical_divider: true,
        }
    } else {
        let first_h = ((avail_h - SPLIT_DIVIDER_THICKNESS) * 0.5).floor().max(0.0);
        let divider = RectF::new(0.0, first_h, w, first_h + SPLIT_DIVIDER_THICKNESS);
        let top = RectF::new(0.0, 0.0, w, first_h);
        let bottom = RectF::new(0.0, first_h + SPLIT_DIVIDER_THICKNESS, w, avail_h);
        SplitGeometry {
            primary: top,
            secondary: bottom,
            divider,
            vertical_divider: false,
        }
    }
}

/// Draws a pane title bar: active = solid black with white text, inactive =
/// white with a black frame and black text. Pure black/white only, per the
/// Phase 4A high-contrast e-ink rules.
pub fn render_split_title_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    active: bool,
    label: &str,
) {
    let title = RectF::new(
        rect.left,
        rect.top,
        rect.right,
        rect.top + SPLIT_TITLE_HEIGHT,
    );
    if active {
        canvas.fill_rect(title, 0x00);
        canvas.stroke_rect(title, 3.0, 0x00);
    } else {
        canvas.fill_rect(title, 0xFF);
        canvas.stroke_rect(title, 3.0, 0x00);
    }
    let fg = if active { 0xFF } else { 0x00 };
    let clip = RectF::new(
        title.left + 10.0,
        title.top,
        title.right - 10.0,
        title.bottom,
    );
    let baseline_y = title.center_y() + 7.0;
    fonts.draw_text(
        canvas,
        label,
        clip.left,
        baseline_y,
        WriterFontFamily::Gothic,
        20.0,
        if active { 2 } else { 0 },
        fg,
        Some(clip),
    );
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

#[derive(Clone, Copy)]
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
    manual_anchor: Option<ViewportAnchor>,
    pending_manual_unit: Option<usize>,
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
            manual_anchor: None,
            pending_manual_unit: None,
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
        self.pending_manual_unit = Some(next);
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
        self.pending_manual_unit = Some(next);
        true
    }

    pub fn reset_to_cursor(&mut self) -> bool {
        self.manual_anchor = None;
        self.pending_manual_unit = None;
        self.manual_start_unit.take().is_some()
    }

    /// Phase 4C split-diff synchronized scrolling: jump this viewport to
    /// the page starting at `unit`, discarding any stale manual anchor so
    /// the next render resolves the new start instead of the old anchor.
    pub fn set_manual_start_unit(&mut self, unit: usize) {
        self.manual_start_unit = Some(unit);
        self.pending_manual_unit = Some(unit);
        self.manual_anchor = None;
    }

    pub(crate) fn refresh_after_layout_refinement(&mut self, cache: &PaneLayoutCache) {
        let total_units = cache.total_units();
        self.last_total_units = total_units;
        let start = resolve_cached_start_unit(
            self,
            cache,
            None,
            total_units,
            self.last_units_per_page,
            self.last_cursor_start_unit,
        );
        self.last_displayed_start_unit = start;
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

struct ActiveParagraphOverlay {
    para_idx: usize,
    para_start_byte: usize,
    text: String,
    layout: ParagraphLayout,
    cursor_rel_byte: usize,
    clause_spans: Vec<AbsoluteClauseSpan>,
    hidden_range: Option<(usize, usize)>,
    unit_delta: isize,
}

impl ActiveParagraphOverlay {
    #[allow(clippy::too_many_arguments)]
    fn build(
        buf: &WriterDocumentBuffer,
        ime: &ImeRenderState,
        phantom_gap: Option<&PhantomDeletionGap>,
        direction: WritingDirection,
        family: WriterFontFamily,
        font_size_px: f32,
        weight_level: i8,
        constraint: usize,
        max_width: f32,
        cache: &mut PaneLayoutCache,
        fonts: &mut SwashFontEngine,
    ) -> Option<Self> {
        let composing = ime.is_composing();
        let gap = phantom_gap.filter(|gap| !gap.hidden_text.is_empty());
        if !composing && gap.is_none() {
            return None;
        }
        let anchor_global = if composing {
            buf.cursor()
        } else {
            gap.unwrap().anchor_byte
        };
        let anchor_global = buf.snap_to_cluster_boundary_at(anchor_global.min(buf.byte_len()));
        let (para_idx, para_start_byte) = cache.byte_to_para(anchor_global);
        let info = cache.paragraph_info(para_idx)?;
        let committed_units = cache
            .ensure_paragraph_layout_buf(buf, para_idx, fonts)
            .visual_units as usize;
        let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
        let body: &str = &body_cow;

        let (text, cursor_rel_byte, clause_spans, hidden_range) = if composing {
            let insert_global = buf.cursor().min(info.para_body_end_byte);
            let insert_rel = insert_global
                .saturating_sub(info.para_start_byte)
                .min(body.len());
            let mut text = String::with_capacity(body.len() + ime.inline_text.len());
            text.push_str(&body[..insert_rel]);
            text.push_str(&ime.inline_text);
            text.push_str(&body[insert_rel..]);
            let spans = ime
                .clause_spans
                .iter()
                .map(|span| AbsoluteClauseSpan {
                    start_byte: insert_global + span.start_byte,
                    end_byte: insert_global + span.end_byte,
                    is_focused: span.is_focused,
                })
                .collect();
            (text, insert_rel + ime.inline_cursor_byte, spans, None)
        } else {
            let gap = gap.unwrap();
            let anchor = buf.snap_to_cluster_boundary_at(gap.anchor_byte.min(buf.byte_len()));
            let safe_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
            let anchor_rel = anchor.saturating_sub(info.para_start_byte).min(body.len());
            let mut text = String::with_capacity(body.len() + gap.hidden_text.len());
            text.push_str(&body[..anchor_rel]);
            text.push_str(&gap.hidden_text);
            text.push_str(&body[anchor_rel..]);
            let cursor_global =
                if safe_cursor > anchor || (safe_cursor == anchor && gap.cursor_at_gap_end) {
                    safe_cursor + gap.hidden_text.len()
                } else {
                    safe_cursor
                };
            (
                text,
                cursor_global.saturating_sub(info.para_start_byte),
                Vec::new(),
                Some((anchor, anchor + gap.hidden_text.len())),
            )
        };
        let layout = match direction {
            WritingDirection::VerticalRl => place_vertical_paragraph(&text, constraint),
            WritingDirection::Horizontal => {
                place_horizontal_paragraph(&text, max_width, font_size_px, |cluster| {
                    fonts.measure_text(cluster, family, font_size_px, weight_level)
                })
            }
        };
        let unit_delta = layout.visual_units as isize - committed_units as isize;
        Some(Self {
            para_idx,
            para_start_byte,
            text,
            layout,
            cursor_rel_byte,
            clause_spans,
            hidden_range,
            unit_delta,
        })
    }

    fn visual_units(&self) -> usize {
        self.layout.visual_units as usize
    }

    fn is_hidden(&self, global_byte: usize) -> bool {
        self.hidden_range
            .is_some_and(|(start, end)| global_byte >= start && global_byte < end)
    }
}

fn add_unit_delta(value: usize, delta: isize) -> usize {
    if delta >= 0 {
        value.saturating_add(delta as usize)
    } else {
        value.saturating_sub(delta.unsigned_abs())
    }
}

fn virtual_total_units(cache: &PaneLayoutCache, overlay: Option<&ActiveParagraphOverlay>) -> usize {
    add_unit_delta(
        cache.total_units(),
        overlay.map_or(0, |overlay| overlay.unit_delta),
    )
}

fn virtual_para_start_unit(
    cache: &PaneLayoutCache,
    overlay: Option<&ActiveParagraphOverlay>,
    para_idx: usize,
) -> usize {
    let committed = cache.paragraph_info(para_idx).unwrap().para_start_unit;
    if overlay.is_some_and(|overlay| para_idx > overlay.para_idx) {
        add_unit_delta(committed, overlay.unwrap().unit_delta)
    } else {
        committed
    }
}

fn virtual_unit_to_para(
    cache: &PaneLayoutCache,
    overlay: Option<&ActiveParagraphOverlay>,
    global_unit: usize,
) -> UnitParaLocation {
    let Some(overlay) = overlay else {
        return cache.unit_to_para(global_unit);
    };
    let active_start = cache
        .paragraph_info(overlay.para_idx)
        .unwrap()
        .para_start_unit;
    if global_unit < active_start {
        return cache.unit_to_para(global_unit);
    }
    if global_unit < active_start + overlay.visual_units() {
        return UnitParaLocation {
            para_idx: overlay.para_idx,
            para_start_byte: overlay.para_start_byte,
            para_start_unit: active_start,
            local_unit: global_unit - active_start,
        };
    }
    let committed_unit = if overlay.unit_delta >= 0 {
        global_unit.saturating_sub(overlay.unit_delta as usize)
    } else {
        global_unit.saturating_add(overlay.unit_delta.unsigned_abs())
    };
    let mut location = cache.unit_to_para(committed_unit);
    location.para_start_unit = add_unit_delta(location.para_start_unit, overlay.unit_delta);
    location
}

fn peek_cached_start_unit(
    viewport: &WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&ActiveParagraphOverlay>,
    total_units: usize,
    units_per_page: usize,
    cursor_start_unit: usize,
) -> usize {
    let max_start = total_units.saturating_sub(units_per_page);
    if let Some(pending) = viewport.pending_manual_unit {
        return pending.min(max_start);
    }
    if let Some(anchor) = viewport.manual_anchor {
        let resolved = if overlay.is_some_and(|overlay| {
            anchor.para_id == cache.paragraph_info(overlay.para_idx).unwrap().para_id
        }) {
            let overlay = overlay.unwrap();
            cache
                .locate_para_id(anchor.para_id, anchor.para_idx_hint)
                .map(|para_idx| {
                    let local_unit = anchor.local_unit.min(overlay.visual_units() - 1);
                    virtual_para_start_unit(cache, Some(overlay), para_idx) + local_unit
                })
        } else {
            cache.resolve_anchor(anchor).map(|(committed, resolved)| {
                if overlay.is_some_and(|overlay| resolved.para_idx_hint > overlay.para_idx) {
                    add_unit_delta(committed, overlay.unwrap().unit_delta)
                } else {
                    committed
                }
            })
        };
        if let Some(start) = resolved {
            return start.min(max_start);
        }
        // The mutating resolver drops an invalid manual position and follows
        // the cursor; the read-only peek must make the same choice.
        return cursor_start_unit.min(max_start);
    }
    if let Some(manual) = viewport.manual_start_unit {
        return manual.min(max_start);
    }
    cursor_start_unit.min(max_start)
}

#[allow(clippy::too_many_arguments)]
fn pre_materialize_visible_window(
    viewport: &WriterViewport,
    cache: &mut PaneLayoutCache,
    buf: &WriterDocumentBuffer,
    overlay: Option<&ActiveParagraphOverlay>,
    fonts: &mut SwashFontEngine,
    cursor_para: usize,
    cursor_local_unit: usize,
    units_per_page: usize,
) {
    loop {
        let cursor_unit = virtual_para_start_unit(cache, overlay, cursor_para) + cursor_local_unit;
        let total_units = virtual_total_units(cache, overlay).max(cursor_unit + 1);
        let cursor_start_unit = cursor_unit.saturating_sub(units_per_page.saturating_sub(1));
        let start_unit = peek_cached_start_unit(
            viewport,
            cache,
            overlay,
            total_units,
            units_per_page,
            cursor_start_unit,
        );
        let end_unit = start_unit + units_per_page - 1;
        let first = virtual_unit_to_para(cache, overlay, start_unit);
        let mut para_idx = first.para_idx;
        let mut changed = false;
        while para_idx < cache.total_paras() {
            let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
            if para_start_unit > end_unit {
                break;
            }
            if overlay.is_some_and(|overlay| overlay.para_idx == para_idx) {
                para_idx += 1;
                continue;
            }
            let info = cache.paragraph_info(para_idx).unwrap();
            if !info.is_exact {
                let exact_units = cache
                    .ensure_paragraph_layout_buf(buf, para_idx, fonts)
                    .visual_units as usize;
                changed |= exact_units != info.visual_units;
            }
            para_idx += 1;
        }
        if !changed {
            break;
        }
    }
}

fn resolve_cached_start_unit(
    viewport: &mut WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&ActiveParagraphOverlay>,
    total_units: usize,
    units_per_page: usize,
    cursor_start_unit: usize,
) -> usize {
    let max_start = total_units.saturating_sub(units_per_page);
    if let Some(pending) = viewport.pending_manual_unit.take() {
        let start = pending.min(max_start);
        let location = virtual_unit_to_para(cache, overlay, start);
        let para_id = cache.paragraph_info(location.para_idx).unwrap().para_id;
        viewport.manual_start_unit = Some(start);
        viewport.manual_anchor = Some(ViewportAnchor {
            para_id,
            para_idx_hint: location.para_idx,
            local_unit: location.local_unit,
        });
        return start;
    }
    if let Some(anchor) = viewport.manual_anchor {
        let resolved = if overlay.is_some_and(|overlay| {
            anchor.para_id == cache.paragraph_info(overlay.para_idx).unwrap().para_id
        }) {
            let overlay = overlay.unwrap();
            cache
                .locate_para_id(anchor.para_id, anchor.para_idx_hint)
                .map(|para_idx| {
                    let local_unit = anchor.local_unit.min(overlay.visual_units() - 1);
                    let start =
                        virtual_para_start_unit(cache, Some(overlay), para_idx) + local_unit;
                    (
                        start,
                        ViewportAnchor {
                            para_id: anchor.para_id,
                            para_idx_hint: para_idx,
                            local_unit,
                        },
                    )
                })
        } else {
            cache.resolve_anchor(anchor).map(|(committed, resolved)| {
                let start =
                    if overlay.is_some_and(|overlay| resolved.para_idx_hint > overlay.para_idx) {
                        add_unit_delta(committed, overlay.unwrap().unit_delta)
                    } else {
                        committed
                    };
                (start, resolved)
            })
        };
        if let Some((resolved_start, resolved_anchor)) = resolved {
            let start = resolved_start.min(max_start);
            viewport.manual_anchor = Some(resolved_anchor);
            viewport.manual_start_unit = Some(start);
            return start;
        }
        viewport.manual_anchor = None;
        viewport.manual_start_unit = None;
    }
    if let Some(manual) = viewport.manual_start_unit {
        // Compatibility with a viewport paged by the legacy stateless renderer.
        let start = manual.min(max_start);
        let location = virtual_unit_to_para(cache, overlay, start);
        let para_id = cache.paragraph_info(location.para_idx).unwrap().para_id;
        viewport.manual_anchor = Some(ViewportAnchor {
            para_id,
            para_idx_hint: location.para_idx,
            local_unit: location.local_unit,
        });
        viewport.manual_start_unit = Some(start);
        return start;
    }
    cursor_start_unit.min(max_start)
}

/// Phase 4C optional diff rendering context for one split pane. `None`
/// (single-pane and ordinary split rendering) draws exactly as before;
/// `Some` additionally paints the pure black/white diff marks:
/// `Inserted` = 4px solid side bar, `Deleted` = double-line side bar,
/// `Modified` = 2px side bar plus 2px inline underlines (horizontal) /
/// left guide lines (vertical, opposite the IME right guide).
/// `from_left` selects this pane's side (`true` = Secondary/left,
/// baseline; `false` = Primary/right, current manuscript).
#[derive(Clone, Copy)]
pub struct DiffRenderContext<'a> {
    pub hunks: &'a [DiffHunk],
    pub from_left: bool,
    pub other_tree: &'a ParagraphTree,
}

/// Per-layout-paragraph diff mark: the hunk kind plus, for `Modified`
/// paragraphs, the changed byte ranges clipped to this layout paragraph's
/// body (a `\n` paragraph may be split into several layout paragraphs by
/// lone `\r`, so ranges are intersected, never assumed to align).
struct ParaDiffMark {
    kind: DiffKind,
    inline_ranges: Vec<Range<usize>>,
}

fn para_diff_mark(
    buf: &WriterDocumentBuffer,
    diff: Option<DiffRenderContext<'_>>,
    layout_para_start_byte: usize,
    layout_body_len: usize,
    include_inline: bool,
) -> Option<ParaDiffMark> {
    let diff = diff?;
    let tree = buf.paragraph_tree();
    if tree.para_count() == 0 {
        return None;
    }
    // Byte-offset bridge: layout paragraphs (\r-aware) must never be
    // equated with ParagraphTree paragraphs (\n-only).
    let tree_para = tree.para_idx_at_byte(layout_para_start_byte.min(tree.byte_len()));
    let hunk_idx = diff_hunk_index_at(diff.hunks, diff.from_left, tree_para)?;
    let hunk = &diff.hunks[hunk_idx];
    if hunk.kind == DiffKind::Equal {
        return None;
    }
    let mut inline_ranges: Vec<Range<usize>> = Vec::new();
    if include_inline && hunk.kind == DiffKind::Modified {
        let (tree_start, _) = tree.paragraph_meta(tree_para);
        let rel_start = layout_para_start_byte.saturating_sub(tree_start);
        let rel_end = rel_start.saturating_add(layout_body_len);
        let other_para = map_para_across_diff(diff.hunks, diff.from_left, tree_para);
        if other_para < diff.other_tree.para_count() {
            let this_body = tree.paragraph_body(tree_para);
            let other_body = diff.other_tree.paragraph_body(other_para);
            let (left_ranges, right_ranges) = if diff.from_left {
                diff_paragraph_inline(this_body, other_body)
            } else {
                diff_paragraph_inline(other_body, this_body)
            };
            let ranges = if diff.from_left {
                &left_ranges
            } else {
                &right_ranges
            };
            for range in ranges {
                let start = range.start.max(rel_start);
                let end = range.end.min(rel_end);
                if start < end {
                    inline_ranges.push((start - rel_start)..(end - rel_start));
                }
            }
        }
    }
    Some(ParaDiffMark {
        kind: hunk.kind,
        inline_ranges,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn render_writer_screen_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    direction: WritingDirection,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    model: &WriterRenderModel<'_>,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    phantom_gap: Option<&PhantomDeletionGap>,
    cache: &mut PaneLayoutCache,
) -> Option<CandidateBarLayout> {
    render_writer_screen_cached_inner(
        canvas,
        fonts,
        viewport,
        direction,
        family,
        font_size_px,
        weight_level,
        model,
        buf,
        ime,
        phantom_gap,
        cache,
        None,
    )
}

/// [`render_writer_screen_cached`] with an optional Phase 4C diff context
/// (used only for split-diff panes).
#[allow(clippy::too_many_arguments)]
pub fn render_writer_screen_cached_with_diff(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    direction: WritingDirection,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    model: &WriterRenderModel<'_>,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    phantom_gap: Option<&PhantomDeletionGap>,
    cache: &mut PaneLayoutCache,
    diff: Option<DiffRenderContext<'_>>,
) -> Option<CandidateBarLayout> {
    render_writer_screen_cached_inner(
        canvas,
        fonts,
        viewport,
        direction,
        family,
        font_size_px,
        weight_level,
        model,
        buf,
        ime,
        phantom_gap,
        cache,
        diff,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_writer_screen_cached_inner(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    direction: WritingDirection,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    model: &WriterRenderModel<'_>,
    buf: &WriterDocumentBuffer,
    ime: &ImeRenderState,
    phantom_gap: Option<&PhantomDeletionGap>,
    cache: &mut PaneLayoutCache,
    diff_ctx: Option<DiffRenderContext<'_>>,
) -> Option<CandidateBarLayout> {
    // Cross-paragraph transient text is outside the single-paragraph overlay
    // contract. Preserve exact behavior through the existing full-layout path.
    let unsupported_transient = (ime.is_composing() && ime.inline_text.contains(['\n', '\r']))
        || phantom_gap.is_some_and(|gap| {
            !gap.hidden_text.is_empty() && gap.hidden_text.contains(['\n', '\r'])
        })
        || (ime.is_composing() && phantom_gap.is_some_and(|gap| !gap.hidden_text.is_empty()));
    if unsupported_transient {
        let snapshot = buf.build_display_snapshot(ime);
        let legacy_model = WriterRenderModel {
            content: snapshot.display_text.as_ref(),
            cursor_byte: snapshot.display_cursor_byte,
            clause_spans: &snapshot.clause_spans,
            selection_start_byte: snapshot.selection_start_byte,
            selection_end_byte: snapshot.selection_end_byte,
            phantom_gap,
            ..*model
        };
        return render_writer_screen(
            canvas,
            fonts,
            viewport,
            direction,
            family,
            font_size_px,
            weight_level,
            &legacy_model,
        );
    }

    canvas.clear(0xFF);
    let width = canvas.width as f32;
    let height = canvas.height as f32;
    let margin_bottom = MARGIN_BOTTOM_BASE + STATUS_BAR_HEIGHT;
    let left = MARGIN_H;
    let top = MARGIN_TOP;
    let right = width - MARGIN_H;
    let bottom = height - margin_bottom;
    let cell_step_y = font_size_px * 1.12;
    let rows_per_col = ((bottom - top) / cell_step_y).floor().max(1.0) as usize;
    let max_width = (right - left).max(font_size_px);
    let key = match direction {
        WritingDirection::VerticalRl => LayoutKey::vertical(rows_per_col),
        WritingDirection::Horizontal => {
            LayoutKey::horizontal(max_width, family, font_size_px, weight_level)
        }
    };
    cache.sync_and_prepare(buf, key, fonts);
    let overlay = ActiveParagraphOverlay::build(
        buf,
        ime,
        phantom_gap,
        direction,
        family,
        font_size_px,
        weight_level,
        rows_per_col,
        max_width,
        cache,
        fonts,
    );
    let (selection_start, selection_end) = if ime.is_composing() {
        (None, None)
    } else {
        buf.selection_range()
            .map_or((None, None), |(start, end)| (Some(start), Some(end)))
    };

    match direction {
        WritingDirection::VerticalRl => render_vertical_cached(
            canvas,
            fonts,
            viewport,
            left,
            top,
            right,
            bottom,
            family,
            font_size_px,
            weight_level,
            buf,
            overlay.as_ref(),
            selection_start,
            selection_end,
            cache,
            diff_ctx,
        ),
        WritingDirection::Horizontal => render_horizontal_cached(
            canvas,
            fonts,
            viewport,
            left,
            top,
            right,
            bottom,
            family,
            font_size_px,
            weight_level,
            buf,
            overlay.as_ref(),
            selection_start,
            selection_end,
            cache,
            diff_ctx,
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

fn vertical_stop_at(stops: &[VerticalClusterStop], rel_byte: usize) -> VerticalClusterStop {
    match stops.binary_search_by_key(&(rel_byte as u32), |stop| stop.rel_byte) {
        Ok(idx) => stops[idx],
        Err(insertion) => stops[insertion.saturating_sub(1)],
    }
}

#[allow(clippy::too_many_arguments)]
fn render_vertical_cached(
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
    buf: &WriterDocumentBuffer,
    overlay: Option<&ActiveParagraphOverlay>,
    sel_start: Option<usize>,
    sel_end: Option<usize>,
    cache: &mut PaneLayoutCache,
    diff_ctx: Option<DiffRenderContext<'_>>,
) {
    let cell_step_y = font_size_px * 1.12;
    let col_step_x = font_size_px * 1.65;
    let rows_per_col = ((bottom - top) / cell_step_y).floor().max(1.0) as usize;
    let cols_per_page = ((right - left) / col_step_x).floor().max(1.0) as usize;
    viewport.last_rows_per_col = rows_per_col;

    let safe_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
    let (cursor_para, cursor_para_start) = cache.byte_to_para(safe_cursor);
    let (cursor_local_col, cursor_row) =
        if overlay.is_some_and(|overlay| overlay.para_idx == cursor_para) {
            let overlay = overlay.unwrap();
            let ParagraphPlaced::Vertical { stops, .. } = &overlay.layout.data else {
                unreachable!()
            };
            let stop = vertical_stop_at(stops, overlay.cursor_rel_byte);
            (stop.local_col as usize, stop.row as usize)
        } else {
            let layout = cache.ensure_paragraph_layout_buf(buf, cursor_para, fonts);
            let ParagraphPlaced::Vertical { stops, .. } = &layout.data else {
                unreachable!()
            };
            let stop = vertical_stop_at(stops, safe_cursor - cursor_para_start);
            (stop.local_col as usize, stop.row as usize)
        };
    pre_materialize_visible_window(
        viewport,
        cache,
        buf,
        overlay,
        fonts,
        cursor_para,
        cursor_local_col,
        cols_per_page,
    );
    let cursor_col = virtual_para_start_unit(cache, overlay, cursor_para) + cursor_local_col;

    let total_cols = virtual_total_units(cache, overlay).max(cursor_col + 1);
    let max_start_col = total_cols.saturating_sub(cols_per_page);
    let cursor_start_col = if cursor_col >= cols_per_page {
        cursor_col - cols_per_page + 1
    } else {
        0
    };
    viewport.last_total_units = total_cols;
    viewport.last_units_per_page = cols_per_page;
    viewport.last_cursor_start_unit = cursor_start_col;
    let start_col = resolve_cached_start_unit(
        viewport,
        cache,
        overlay,
        total_cols,
        cols_per_page,
        cursor_start_col,
    )
    .min(max_start_col);
    viewport.last_displayed_start_unit = start_col;
    let end_col = start_col + cols_per_page - 1;

    let first = virtual_unit_to_para(cache, overlay, start_col);
    let mut para_idx = first.para_idx;
    while para_idx < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
        if para_start_unit > end_col {
            break;
        }
        if overlay.is_some_and(|overlay| overlay.para_idx == para_idx) {
            let overlay = overlay.unwrap();
            let info = cache.paragraph_info(para_idx).unwrap();
            // Overlay text (IME/phantom) shifts byte offsets after the
            // cursor: paint the side bar from the committed paragraph but
            // skip the inline marks for this paragraph.
            let mark = para_diff_mark(
                buf,
                diff_ctx,
                info.para_start_byte,
                info.para_body_end_byte - info.para_start_byte,
                false,
            );
            draw_vertical_paragraph_cached(
                canvas,
                fonts,
                &overlay.text,
                &overlay.layout,
                overlay.para_start_byte,
                para_start_unit,
                start_col,
                end_col,
                right,
                top,
                bottom,
                family,
                font_size_px,
                weight_level,
                &overlay.clause_spans,
                sel_start,
                sel_end,
                Some(overlay),
                mark.as_ref(),
            );
        } else {
            let info = cache.paragraph_info(para_idx).unwrap();
            let layout = cache.ensure_paragraph_layout_buf(buf, para_idx, fonts);
            let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let mark = para_diff_mark(buf, diff_ctx, info.para_start_byte, body_cow.len(), true);
            draw_vertical_paragraph_cached(
                canvas,
                fonts,
                &body_cow,
                layout,
                info.para_start_byte,
                para_start_unit,
                start_col,
                end_col,
                right,
                top,
                bottom,
                family,
                font_size_px,
                weight_level,
                &[],
                sel_start,
                sel_end,
                None,
                mark.as_ref(),
            );
        }
        para_idx += 1;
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
fn draw_vertical_paragraph_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    content: &str,
    layout: &ParagraphLayout,
    para_start_byte: usize,
    para_start_unit: usize,
    start_col: usize,
    end_col: usize,
    right: f32,
    top: f32,
    bottom: f32,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    clause_spans: &[AbsoluteClauseSpan],
    sel_start: Option<usize>,
    sel_end: Option<usize>,
    overlay: Option<&ActiveParagraphOverlay>,
    diff_mark: Option<&ParaDiffMark>,
) {
    let ParagraphPlaced::Vertical {
        placed,
        unit_starts,
        ..
    } = &layout.data
    else {
        unreachable!()
    };
    let visual_units = layout.visual_units as usize;
    if para_start_unit + visual_units <= start_col || para_start_unit > end_col {
        return;
    }
    let first_local = start_col
        .saturating_sub(para_start_unit)
        .min(visual_units - 1);
    let last_local = end_col
        .saturating_sub(para_start_unit)
        .min(visual_units - 1);
    let item_start = unit_starts[first_local] as usize;
    let item_end = unit_starts[last_local + 1] as usize;
    let cell_step_y = font_size_px * 1.12;
    let col_step_x = font_size_px * 1.65;
    let converting = clause_spans.iter().any(|span| span.is_focused);
    let sel_half_w = font_size_px * 0.56;
    let sel_half_h = cell_step_y * 0.5;

    // Phase 4C side bar in the slot right of this paragraph's first
    // visible column (never over glyphs): Inserted = 4px solid,
    // Modified = 2px solid, Deleted = double 2px lines.
    if let Some(mark) = diff_mark {
        let first_vis_col = para_start_unit.max(start_col);
        let vis_col = first_vis_col - start_col;
        let center_x = right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let bar_x = center_x + font_size_px * 0.62;
        match mark.kind {
            DiffKind::Inserted => {
                canvas.fill_rect(RectF::new(bar_x - 2.0, top, bar_x + 2.0, bottom), 0x00);
            }
            DiffKind::Modified => {
                canvas.fill_rect(RectF::new(bar_x - 1.0, top, bar_x + 1.0, bottom), 0x00);
            }
            DiffKind::Deleted => {
                canvas.fill_rect(RectF::new(bar_x - 4.0, top, bar_x - 2.0, bottom), 0x00);
                canvas.fill_rect(RectF::new(bar_x + 2.0, top, bar_x + 4.0, bottom), 0x00);
            }
            DiffKind::Equal => {}
        }
    }

    for item in &placed[item_start..item_end] {
        let global_col = para_start_unit + item.local_col as usize;
        let global_start_byte = para_start_byte + item.rel_start_byte as usize;
        let global_end_byte = para_start_byte + item.rel_end_byte as usize;
        if overlay.is_some_and(|overlay| overlay.is_hidden(global_start_byte)) {
            continue;
        }
        let vis_col = global_col - start_col;
        let center_x = right - (vis_col as f32) * col_step_x - col_step_x * 0.5;
        let center_y = top + (item.row as f32) * cell_step_y + cell_step_y * 0.5;
        let is_selected = match (sel_start, sel_end) {
            (Some(start), Some(end)) => global_start_byte >= start && global_start_byte < end,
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
        let cluster = &content[item.rel_start_byte as usize..item.rel_end_byte as usize];
        let glyph = map_for_vertical(cluster);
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
            .find(|span| global_start_byte >= span.start_byte && global_start_byte < span.end_byte)
        {
            let line_x = center_x + font_size_px * 0.58;
            if !converting {
                let half = cell_step_y * 0.30;
                canvas.draw_vline(line_x, center_y - half, center_y + half, 4.0, 0x00);
            } else {
                let top_gap = if global_start_byte == span.start_byte {
                    4.0
                } else {
                    0.0
                };
                let bot_gap = if global_end_byte >= span.end_byte {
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
        // Phase 4C inline mark: 2px guide on the LEFT of the glyph
        // (the IME clause guide sits on the right, so they never merge).
        if let Some(mark) = diff_mark {
            let rel_byte = item.rel_start_byte as usize;
            if mark
                .inline_ranges
                .iter()
                .any(|range| rel_byte >= range.start && rel_byte < range.end)
            {
                let line_x = center_x - font_size_px * 0.58;
                canvas.draw_vline(
                    line_x,
                    center_y - cell_step_y * 0.5 + 2.0,
                    center_y + cell_step_y * 0.5 - 2.0,
                    2.0,
                    0x00,
                );
            }
        }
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
    viewport.manual_anchor = None;
    viewport.pending_manual_unit = None;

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

fn horizontal_stop_at(stops: &[HorizontalClusterStop], rel_byte: usize) -> HorizontalClusterStop {
    match stops.binary_search_by_key(&(rel_byte as u32), |stop| stop.rel_byte) {
        Ok(idx) => stops[idx],
        Err(insertion) => stops[insertion.saturating_sub(1)],
    }
}

#[allow(clippy::too_many_arguments)]
fn render_horizontal_cached(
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
    buf: &WriterDocumentBuffer,
    overlay: Option<&ActiveParagraphOverlay>,
    sel_start: Option<usize>,
    sel_end: Option<usize>,
    cache: &mut PaneLayoutCache,
    diff_ctx: Option<DiffRenderContext<'_>>,
) {
    let max_width = (right - left).max(font_size_px);
    let line_step_y = font_size_px * 1.52;
    let lines_per_page = ((bottom - top) / line_step_y).floor().max(1.0) as usize;
    viewport.last_horizontal_max_width = max_width;

    let safe_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
    let (cursor_para, cursor_para_start) = cache.byte_to_para(safe_cursor);
    let (cursor_local_line, cursor_x) =
        if overlay.is_some_and(|overlay| overlay.para_idx == cursor_para) {
            let overlay = overlay.unwrap();
            let ParagraphPlaced::Horizontal { stops, .. } = &overlay.layout.data else {
                unreachable!()
            };
            let stop = horizontal_stop_at(stops, overlay.cursor_rel_byte);
            (stop.local_line as usize, stop.x)
        } else {
            let layout = cache.ensure_paragraph_layout_buf(buf, cursor_para, fonts);
            let ParagraphPlaced::Horizontal { stops, .. } = &layout.data else {
                unreachable!()
            };
            let stop = horizontal_stop_at(stops, safe_cursor - cursor_para_start);
            (stop.local_line as usize, stop.x)
        };
    pre_materialize_visible_window(
        viewport,
        cache,
        buf,
        overlay,
        fonts,
        cursor_para,
        cursor_local_line,
        lines_per_page,
    );
    let cursor_line = virtual_para_start_unit(cache, overlay, cursor_para) + cursor_local_line;

    let total_lines = virtual_total_units(cache, overlay).max(cursor_line + 1);
    let max_start_line = total_lines.saturating_sub(lines_per_page);
    let cursor_start_line = if cursor_line >= lines_per_page {
        cursor_line - lines_per_page + 1
    } else {
        0
    };
    viewport.last_total_units = total_lines;
    viewport.last_units_per_page = lines_per_page;
    viewport.last_cursor_start_unit = cursor_start_line;
    let start_line = resolve_cached_start_unit(
        viewport,
        cache,
        overlay,
        total_lines,
        lines_per_page,
        cursor_start_line,
    )
    .min(max_start_line);
    viewport.last_displayed_start_unit = start_line;
    let end_line = start_line + lines_per_page - 1;

    let first = virtual_unit_to_para(cache, overlay, start_line);
    let mut para_idx = first.para_idx;
    while para_idx < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
        if para_start_unit > end_line {
            break;
        }
        if overlay.is_some_and(|overlay| overlay.para_idx == para_idx) {
            let overlay = overlay.unwrap();
            let info = cache.paragraph_info(para_idx).unwrap();
            let mark = para_diff_mark(
                buf,
                diff_ctx,
                info.para_start_byte,
                info.para_body_end_byte - info.para_start_byte,
                false,
            );
            draw_horizontal_paragraph_cached(
                canvas,
                fonts,
                &overlay.text,
                &overlay.layout,
                overlay.para_start_byte,
                para_start_unit,
                start_line,
                end_line,
                left,
                top,
                family,
                font_size_px,
                weight_level,
                &overlay.clause_spans,
                sel_start,
                sel_end,
                Some(overlay),
                mark.as_ref(),
            );
        } else {
            let info = cache.paragraph_info(para_idx).unwrap();
            let layout = cache.ensure_paragraph_layout_buf(buf, para_idx, fonts);
            let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let mark = para_diff_mark(buf, diff_ctx, info.para_start_byte, body_cow.len(), true);
            draw_horizontal_paragraph_cached(
                canvas,
                fonts,
                &body_cow,
                layout,
                info.para_start_byte,
                para_start_unit,
                start_line,
                end_line,
                left,
                top,
                family,
                font_size_px,
                weight_level,
                &[],
                sel_start,
                sel_end,
                None,
                mark.as_ref(),
            );
        }
        para_idx += 1;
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

#[allow(clippy::too_many_arguments)]
fn draw_horizontal_paragraph_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    content: &str,
    layout: &ParagraphLayout,
    para_start_byte: usize,
    para_start_unit: usize,
    start_line: usize,
    end_line: usize,
    left: f32,
    top: f32,
    family: WriterFontFamily,
    font_size_px: f32,
    weight_level: i8,
    clause_spans: &[AbsoluteClauseSpan],
    sel_start: Option<usize>,
    sel_end: Option<usize>,
    overlay: Option<&ActiveParagraphOverlay>,
    diff_mark: Option<&ParaDiffMark>,
) {
    let ParagraphPlaced::Horizontal {
        placed,
        unit_starts,
        ..
    } = &layout.data
    else {
        unreachable!()
    };
    let visual_units = layout.visual_units as usize;
    if para_start_unit + visual_units <= start_line || para_start_unit > end_line {
        return;
    }
    let first_local = start_line
        .saturating_sub(para_start_unit)
        .min(visual_units - 1);
    let last_local = end_line
        .saturating_sub(para_start_unit)
        .min(visual_units - 1);
    let item_start = unit_starts[first_local] as usize;
    let item_end = unit_starts[last_local + 1] as usize;
    let line_step_y = font_size_px * 1.52;
    let converting = clause_spans.iter().any(|span| span.is_focused);

    // Phase 4C side bar in the left margin slot (left of the text column,
    // never over glyphs): Inserted = 4px solid, Modified = 2px solid,
    // Deleted = double 2px lines.
    if let Some(mark) = diff_mark {
        let first_vis_line = para_start_unit.max(start_line);
        let last_vis_line = (para_start_unit + visual_units - 1).min(end_line);
        let y0 = top + (first_vis_line - start_line) as f32 * line_step_y;
        let y1 = top + (last_vis_line - start_line + 1) as f32 * line_step_y - line_step_y * 0.25;
        match mark.kind {
            DiffKind::Inserted => {
                canvas.fill_rect(RectF::new(left - 14.0, y0, left - 10.0, y1), 0x00);
            }
            DiffKind::Modified => {
                canvas.fill_rect(RectF::new(left - 12.0, y0, left - 10.0, y1), 0x00);
            }
            DiffKind::Deleted => {
                canvas.fill_rect(RectF::new(left - 16.0, y0, left - 14.0, y1), 0x00);
                canvas.fill_rect(RectF::new(left - 10.0, y0, left - 8.0, y1), 0x00);
            }
            DiffKind::Equal => {}
        }
    }

    for item in &placed[item_start..item_end] {
        let global_line = para_start_unit + item.local_line as usize;
        let global_start_byte = para_start_byte + item.rel_start_byte as usize;
        let global_end_byte = para_start_byte + item.rel_end_byte as usize;
        if overlay.is_some_and(|overlay| overlay.is_hidden(global_start_byte)) {
            continue;
        }
        let vis_line = global_line - start_line;
        let baseline_y = top + (vis_line as f32) * line_step_y + font_size_px;
        let gx = left + item.x;
        let is_selected = match (sel_start, sel_end) {
            (Some(start), Some(end)) => global_start_byte >= start && global_start_byte < end,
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
            &content[item.rel_start_byte as usize..item.rel_end_byte as usize],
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
            .find(|span| global_start_byte >= span.start_byte && global_start_byte < span.end_byte)
        {
            let line_y = baseline_y + font_size_px * 0.16;
            if !converting {
                canvas.draw_hline(gx + 3.0, gx + item.w - 3.0, line_y, 4.0, 0x00);
            } else {
                let left_gap = if global_start_byte == span.start_byte {
                    3.0
                } else {
                    0.0
                };
                let right_gap = if global_end_byte >= span.end_byte {
                    3.0
                } else {
                    0.0
                };
                let thick = if span.is_focused { 7.0 } else { 3.0 };
                canvas.draw_hline(gx + left_gap, gx + item.w - right_gap, line_y, thick, 0x00);
            }
        }
        // Phase 4C inline mark: 2px underline below the glyph box.
        if let Some(mark) = diff_mark {
            let rel_byte = item.rel_start_byte as usize;
            if mark
                .inline_ranges
                .iter()
                .any(|range| rel_byte >= range.start && rel_byte < range.end)
            {
                canvas.draw_hline(
                    gx + 1.0,
                    gx + item.w - 1.0,
                    baseline_y + font_size_px * 0.34,
                    2.0,
                    0x00,
                );
            }
        }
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
    viewport.manual_anchor = None;
    viewport.pending_manual_unit = None;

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

pub(crate) fn render_status_bar(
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

pub(crate) fn render_candidate_bar(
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

    fn idle_ime() -> ImeRenderState {
        use crate::ime::ImePhase;
        ImeRenderState {
            phase: ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        }
    }

    fn assert_cached_pixels_match_legacy(
        direction: WritingDirection,
        buf: &WriterDocumentBuffer,
        ime: &ImeRenderState,
        phantom_gap: Option<&PhantomDeletionGap>,
    ) {
        let snapshot = buf.build_display_snapshot(ime);
        let metrics = buf.text_metrics();
        let model = WriterRenderModel {
            content: snapshot.display_text.as_ref(),
            cursor_byte: snapshot.display_cursor_byte,
            clause_spans: &snapshot.clause_spans,
            selection_start_byte: snapshot.selection_start_byte,
            selection_end_byte: snapshot.selection_end_byte,
            file_name: "pixel.txt",
            doc_dirty: true,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: "あ",
            draft_focus_mode: false,
            battery_pct: 88,
            is_charging: false,
            bt_keyboard_connected: true,
            status_notice: None,
            phantom_gap,
            show_candidate_bar: ime.show_candidate_bar(),
            candidates: &ime.active_candidates,
            selected_candidate_index: ime.selected_candidate_index,
        };
        let mut legacy_canvas = GrayCanvas::new(420, 360);
        let mut cached_canvas = GrayCanvas::new(420, 360);
        let mut legacy_viewport = WriterViewport::default();
        let mut cached_viewport = WriterViewport::default();
        let mut legacy_fonts = SwashFontEngine::empty();
        let mut cached_fonts = SwashFontEngine::empty();
        let mut cache = PaneLayoutCache::new();
        render_writer_screen(
            &mut legacy_canvas,
            &mut legacy_fonts,
            &mut legacy_viewport,
            direction,
            WriterFontFamily::Mincho,
            22.0,
            0,
            &model,
        );
        render_writer_screen_cached(
            &mut cached_canvas,
            &mut cached_fonts,
            &mut cached_viewport,
            direction,
            WriterFontFamily::Mincho,
            22.0,
            0,
            &model,
            buf,
            ime,
            phantom_gap,
            &mut cache,
        );
        assert_eq!(
            cached_viewport.last_total_units,
            legacy_viewport.last_total_units
        );
        assert_eq!(
            cached_viewport.last_displayed_start_unit,
            legacy_viewport.last_displayed_start_unit
        );
        if cached_canvas.pixels != legacy_canvas.pixels {
            let differences: Vec<usize> = cached_canvas
                .pixels
                .iter()
                .zip(&legacy_canvas.pixels)
                .enumerate()
                .filter_map(|(idx, (actual, expected))| (actual != expected).then_some(idx))
                .collect();
            let first_difference = differences[0];
            let last_difference = *differences.last().unwrap();
            panic!(
                "cached pixels differ at {} pixels, first={first_difference} ({:?}), last={last_difference} ({:?}): actual={} legacy={} direction={direction:?}",
                differences.len(),
                (first_difference / 420, first_difference % 420),
                (last_difference / 420, last_difference % 420),
                cached_canvas.pixels[first_difference], legacy_canvas.pixels[first_difference]
            );
        }
    }

    #[test]
    fn single_paragraph_ime_and_phantom_overlays_are_pixel_identical() {
        use crate::ime::controller::{ImePhase, InlineClauseSpan};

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
                    vec![KkcCandidate {
                        surface: "変換".into(),
                        yomi: "へんかん".into(),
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
                assert_cached_pixels_match_legacy(direction, &buf, &ime, None);
            }

            let mut buf = WriterDocumentBuffer::new("あいう。\nえおかっ、！？\n末尾");
            buf.move_cursor("あいう。\nえ".len(), false);
            let gap = PhantomDeletionGap {
                anchor_byte: "あ".len(),
                hidden_text: "ＸＹＺＱ".into(),
                cursor_at_gap_end: false,
            };
            assert_cached_pixels_match_legacy(direction, &buf, &idle_ime(), Some(&gap));

            let mut selected = WriterDocumentBuffer::new(text);
            selected.move_cursor("あいう".len(), false);
            selected.move_cursor("あいう。\nえおか".len(), true);
            assert_cached_pixels_match_legacy(direction, &selected, &idle_ime(), None);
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
            // The cached renderer reads paragraphs via the buffer; the legacy
            // fallback overrides `content` from the display snapshot.
            content: "",
            cursor_byte: buf.cursor(),
            clause_spans: &[],
            selection_start_byte: None,
            selection_end_byte: None,
            file_name: "long.txt",
            doc_dirty: false,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: "あ",
            draft_focus_mode: false,
            battery_pct: 100,
            is_charging: true,
            bt_keyboard_connected: false,
            status_notice: None,
            phantom_gap: None,
            show_candidate_bar: false,
            candidates: &[],
            selected_candidate_index: 0,
        };
        render_writer_screen_cached(
            canvas,
            fonts,
            viewport,
            direction,
            WriterFontFamily::Mincho,
            22.0,
            0,
            &model,
            buf,
            ime,
            None,
            cache,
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

        let target_idx = 200;
        let target_id = cache.paragraph_info(target_idx).unwrap().para_id;
        let target_start = cache.paragraph_info(target_idx).unwrap().para_start_unit;
        let mut viewport = WriterViewport {
            manual_start_unit: Some(target_start),
            pending_manual_unit: Some(target_start),
            ..WriterViewport::default()
        };
        let initial_start =
            resolve_cached_start_unit(&mut viewport, &cache, None, cache.total_units(), 7, 0);
        assert_eq!(initial_start, target_start);
        assert_eq!(viewport.manual_anchor.unwrap().para_id, target_id);

        let mut batches = 0;
        while cache.has_unmeasured() {
            assert!(cache.refine_batch_buf(&buf, &mut fonts, 11, Duration::from_secs(60)));
            resolve_cached_start_unit(&mut viewport, &cache, None, cache.total_units(), 7, 0);
            let anchor = viewport.manual_anchor.unwrap();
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
        assert_eq!(viewport.manual_start_unit, Some(expected_start));
    }

    #[test]
    fn unmeasured_long_document_first_frame_matches_legacy_body_pixels() {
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
                    content: &text,
                    cursor_byte: buf.cursor(),
                    clause_spans: &[],
                    selection_start_byte: None,
                    selection_end_byte: None,
                    file_name: "first-frame.txt",
                    doc_dirty: false,
                    committed_char_count: metrics.visible_grapheme_count,
                    committed_genko_cells: metrics.genko_cells,
                    ime_mode_badge: "あ",
                    draft_focus_mode: false,
                    battery_pct: 100,
                    is_charging: true,
                    bt_keyboard_connected: false,
                    status_notice: None,
                    phantom_gap: None,
                    show_candidate_bar: false,
                    candidates: &[],
                    selected_candidate_index: 0,
                };
                let mut legacy_canvas = GrayCanvas::new(420, 360);
                let mut cached_canvas = GrayCanvas::new(420, 360);
                let mut legacy_viewport = WriterViewport::default();
                let mut cached_viewport = WriterViewport::default();
                let mut legacy_fonts = SwashFontEngine::empty();
                let mut cached_fonts = SwashFontEngine::empty();
                let mut cache = PaneLayoutCache::new();
                render_writer_screen(
                    &mut legacy_canvas,
                    &mut legacy_fonts,
                    &mut legacy_viewport,
                    direction,
                    WriterFontFamily::Mincho,
                    22.0,
                    0,
                    &model,
                );
                render_writer_screen_cached(
                    &mut cached_canvas,
                    &mut cached_fonts,
                    &mut cached_viewport,
                    direction,
                    WriterFontFamily::Mincho,
                    22.0,
                    0,
                    &model,
                    &buf,
                    &idle,
                    None,
                    &mut cache,
                );
                assert!(cache.total_paras() > 500);
                assert!(
                    cache.has_unmeasured(),
                    "off-screen paragraphs must stay lazy"
                );
                assert!(cache.layout_computations() < cache.total_paras());

                let body_height = cached_canvas.height - STATUS_BAR_HEIGHT as usize;
                let body_len = body_height * cached_canvas.width;
                if cached_canvas.pixels[..body_len] != legacy_canvas.pixels[..body_len] {
                    let difference = cached_canvas.pixels[..body_len]
                        .iter()
                        .zip(&legacy_canvas.pixels[..body_len])
                        .position(|(actual, expected)| actual != expected)
                        .unwrap();
                    panic!(
                        "first-frame body pixel mismatch at ({}, {}), cursor={cursor}, direction={direction:?}: actual={} legacy={}",
                        difference % cached_canvas.width,
                        difference / cached_canvas.width,
                        cached_canvas.pixels[difference],
                        legacy_canvas.pixels[difference],
                    );
                }
            }
        }
    }

    #[test]
    fn long_document_edits_relayout_at_most_two_paragraphs_per_key() {
        use crate::ime::ImePhase;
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
        for para_idx in [0, 1_000, 2_000] {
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
            let target = cache.move_cursor_vertical_rl(&buf, 6, crate::ime::KeyCode::Left);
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
        diff: Option<DiffRenderContext<'_>>,
    ) -> GrayCanvas {
        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        let mut viewport = WriterViewport::default();
        let mut cache = PaneLayoutCache::new();
        let metrics = buf.text_metrics();
        let model = WriterRenderModel {
            content: "",
            cursor_byte: buf.cursor(),
            clause_spans: &[],
            selection_start_byte: None,
            selection_end_byte: None,
            file_name: "diff.txt",
            doc_dirty: false,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: "あ",
            draft_focus_mode: false,
            battery_pct: 100,
            is_charging: false,
            bt_keyboard_connected: false,
            status_notice: None,
            phantom_gap: None,
            show_candidate_bar: false,
            candidates: &[],
            selected_candidate_index: 0,
        };
        render_writer_screen_cached_with_diff(
            &mut canvas,
            &mut fonts,
            &mut viewport,
            direction,
            WriterFontFamily::Mincho,
            44.0,
            0,
            &model,
            buf,
            &idle_ime(),
            None,
            &mut cache,
            diff,
        );
        canvas
    }

    #[test]
    fn split_diff_rendering_paints_marks_both_directions_and_screen_shapes() {
        use crate::writer::{diff_paragraph_trees, DiffKind};
        // Each change is isolated by equal anchor paragraphs so the
        // Deleted / Modified / Inserted kinds stay distinct.
        let left_text = "共通行\n旧行\n間隔一\n変更前の文です\n間隔二\n末尾行";
        let right_text = "共通行\n間隔一\n変更後の文です\n間隔二\n新行\n末尾行";
        let left_tree = ParagraphTree::from_str(left_text);
        let right_tree = ParagraphTree::from_str(right_text);
        let hunks = diff_paragraph_trees(&left_tree, &right_tree);
        let kinds: Vec<DiffKind> = hunks.iter().map(|h| h.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffKind::Equal,
                DiffKind::Deleted,
                DiffKind::Equal,
                DiffKind::Modified,
                DiffKind::Equal,
                DiffKind::Inserted,
                DiffKind::Equal,
            ]
        );

        let mut left_buf = WriterDocumentBuffer::new(left_text);
        left_buf.move_cursor(0, false);
        let mut right_buf = WriterDocumentBuffer::new(right_text);
        right_buf.move_cursor(0, false);

        for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
            for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
                // Right (current manuscript) pane: Deleted side has no
                // paragraph here; Modified + Inserted marks must paint.
                let with_diff = render_diff_pane(
                    &right_buf,
                    direction,
                    w,
                    h,
                    Some(DiffRenderContext {
                        hunks: &hunks,
                        from_left: false,
                        other_tree: &left_tree,
                    }),
                );
                let without = render_diff_pane(&right_buf, direction, w, h, None);
                assert_ne!(
                    with_diff.pixels, without.pixels,
                    "right pane diff marks missing {direction:?} {w}x{h}"
                );

                // Left (baseline) pane: Deleted + Modified marks must paint.
                let with_diff = render_diff_pane(
                    &left_buf,
                    direction,
                    w,
                    h,
                    Some(DiffRenderContext {
                        hunks: &hunks,
                        from_left: true,
                        other_tree: &right_tree,
                    }),
                );
                let without = render_diff_pane(&left_buf, direction, w, h, None);
                assert_ne!(
                    with_diff.pixels, without.pixels,
                    "left pane diff marks missing {direction:?} {w}x{h}"
                );
            }
        }

        // Single-pane rendering (no diff context) is byte-identical to the
        // legacy renderer for the same buffers.
        for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
            let snapshot = right_buf.build_display_snapshot(&idle_ime());
            let metrics = right_buf.text_metrics();
            let model = WriterRenderModel {
                content: snapshot.display_text.as_ref(),
                cursor_byte: snapshot.display_cursor_byte,
                clause_spans: &[],
                selection_start_byte: None,
                selection_end_byte: None,
                file_name: "diff.txt",
                doc_dirty: false,
                committed_char_count: metrics.visible_grapheme_count,
                committed_genko_cells: metrics.genko_cells,
                ime_mode_badge: "あ",
                draft_focus_mode: false,
                battery_pct: 100,
                is_charging: false,
                bt_keyboard_connected: false,
                status_notice: None,
                phantom_gap: None,
                show_candidate_bar: false,
                candidates: &[],
                selected_candidate_index: 0,
            };
            let mut legacy = GrayCanvas::new(800, 600);
            let mut legacy_viewport = WriterViewport::default();
            let mut fonts = SwashFontEngine::empty();
            render_writer_screen(
                &mut legacy,
                &mut fonts,
                &mut legacy_viewport,
                direction,
                WriterFontFamily::Mincho,
                44.0,
                0,
                &model,
            );
            let cached = render_diff_pane(&right_buf, direction, 800, 600, None);
            assert_eq!(
                cached.pixels, legacy.pixels,
                "single-pane changed {direction:?}"
            );
        }

        // A Modified paragraph containing a lone '\r' splits into several
        // layout paragraphs; inline ranges must clip safely (no panic).
        let left_cr = "共通\r変更前の文です\n末尾";
        let right_cr = "共通\r変更後の文です\n末尾";
        let left_cr_tree = ParagraphTree::from_str(left_cr);
        let right_cr_tree = ParagraphTree::from_str(right_cr);
        let cr_hunks = diff_paragraph_trees(&left_cr_tree, &right_cr_tree);
        let mut cr_buf = WriterDocumentBuffer::new(right_cr);
        cr_buf.move_cursor(0, false);
        for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
            let with_diff = render_diff_pane(
                &cr_buf,
                direction,
                800,
                600,
                Some(DiffRenderContext {
                    hunks: &cr_hunks,
                    from_left: false,
                    other_tree: &left_cr_tree,
                }),
            );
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
