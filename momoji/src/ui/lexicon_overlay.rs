//! Pure read-only E-Ink bottom-sheet widget for dictionary, synonym, and
//! homophone lookup (`LexiconOverlay`).
//!
//! Accepts borrowed view-model structs only; has zero dependency on
//! `crate::lexicon` or `crate::app` and holds no mutable state.

use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;
use unicode_segmentation::UnicodeSegmentation;

const HEADER_HEIGHT: f32 = 62.0;
const FOOTER_HEIGHT: f32 = 42.0;
const CARD_PAD_X: f32 = 24.0;
const CANDIDATE_ROW_HEIGHT: f32 = 44.0;
const CANDIDATE_ROW_STRIDE: f32 = 48.0;
const ENTRY_LINE_HEIGHT: f32 = 30.0;
const MAX_DISPLAY_ENTRIES: usize = 3;

/// Visual tag describing why a replacement candidate was suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconCandidateBadge {
    Synonym,
    Homophone,
}

impl LexiconCandidateBadge {
    pub fn label(self) -> &'static str {
        match self {
            Self::Synonym => "[類]",
            Self::Homophone => "[同]",
        }
    }
}

/// Borrowed view-model for a single dictionary definition line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexiconEntryView<'a> {
    pub reading: &'a str,
    pub brief_note: &'a str,
    pub definition: &'a str,
}

/// Borrowed view-model for a selectable synonym/homophone candidate row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexiconCandidateView<'a> {
    pub surface: &'a str,
    pub badge: LexiconCandidateBadge,
    pub note: &'a str,
}

/// Pure borrowed view-model rendered by [`render_lexicon_overlay`].
#[derive(Debug, Clone, Copy)]
pub struct LexiconOverlayView<'a> {
    pub query_word: &'a str,
    pub query_reading: Option<&'a str>,
    pub read_only: bool,
    pub entries: &'a [LexiconEntryView<'a>],
    pub candidates: &'a [LexiconCandidateView<'a>],
    pub selected_index: usize,
}

/// Hit-test rectangle for one visible candidate row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LexiconCandidateRowLayout {
    pub candidate_index: usize,
    pub rect: RectF,
}

/// Cached geometry returned by [`render_lexicon_overlay`] for touch hit-testing.
#[derive(Debug, Clone, PartialEq)]
pub struct LexiconOverlayLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub candidate_rows: Vec<LexiconCandidateRowLayout>,
}

/// Logical hit-test result for a tap while [`LexiconOverlay`] is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconTouchAction {
    Close,
    SelectCandidate(usize),
    CardBackground,
    OutsideCard,
}

impl LexiconOverlayLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> LexiconTouchAction {
        if self.close_btn.contains(x, y) {
            return LexiconTouchAction::Close;
        }
        for row in &self.candidate_rows {
            if row.rect.contains(x, y) {
                return LexiconTouchAction::SelectCandidate(row.candidate_index);
            }
        }
        if self.card.contains(x, y) {
            LexiconTouchAction::CardBackground
        } else {
            LexiconTouchAction::OutsideCard
        }
    }
}

fn truncate_to_width(
    fonts: &mut SwashFontEngine,
    text: &str,
    max_width: f32,
    size_px: f32,
    weight_level: i8,
) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if fonts.measure_text(text, WriterFontFamily::Gothic, size_px, weight_level) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_w = fonts.measure_text(ellipsis, WriterFontFamily::Gothic, size_px, weight_level);
    let budget = (max_width - ellipsis_w).max(0.0);
    let mut out = String::new();
    let mut used_w = 0.0f32;
    for cluster in text.graphemes(true) {
        let cluster_w =
            fonts.measure_text(cluster, WriterFontFamily::Gothic, size_px, weight_level);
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

fn compute_card_rect(logical_w: usize, logical_h: usize) -> RectF {
    let avail_w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(240.0);
    let margin_x = if avail_w >= 900.0 { 48.0 } else { 20.0 };
    let card_w = (avail_w - margin_x * 2.0).clamp(260.0, 920.0).min(avail_w);
    let card_h = (avail_h * 0.74)
        .clamp(260.0, (avail_h - 32.0).max(240.0))
        .min(760.0)
        .min(avail_h);
    let left = ((avail_w - card_w) * 0.5).max(0.0);
    let top = (avail_h - card_h - 16.0).max(8.0);
    RectF::new(
        left,
        top,
        (left + card_w).min(avail_w),
        (top + card_h).min(avail_h),
    )
}

/// Renders the dictionary / synonym / homophone lookup bottom sheet into
/// `canvas` and returns its exact hit-test geometry.
pub fn render_lexicon_overlay(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    view: &LexiconOverlayView<'_>,
) -> LexiconOverlayLayout {
    let card = compute_card_rect(canvas.width, canvas.height);
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let inner_w = (inner_right - inner_left).max(40.0);
    let header_div_y = card.top + HEADER_HEIGHT;
    let footer_top = card.bottom - FOOTER_HEIGHT;

    // High-contrast E-Ink modal card.
    canvas.fill_rect(card, 0xFF);
    canvas.stroke_rect(card, 4.0, 0x00);

    // Header: close button, [Esc] hint, optional [読取専用] badge, and query title.
    let close_w = 44.0f32;
    let close_h = 40.0f32;
    let close_top = card.top + (HEADER_HEIGHT - close_h) * 0.5;
    let close_btn = RectF::new(
        inner_right - close_w,
        close_top,
        inner_right,
        close_top + close_h,
    );
    canvas.fill_rect(close_btn, 0xFF);
    canvas.stroke_rect(close_btn, 2.0, 0x00);
    canvas.draw_cross(close_btn.center_x(), close_btn.center_y(), 18.0, 2.5, 0x00);

    let esc_label = "[Esc]";
    let esc_size = 19.0f32;
    let esc_w = fonts.measure_text(esc_label, WriterFontFamily::Gothic, esc_size, 0);
    let esc_x = close_btn.left - esc_w - 12.0;
    let header_baseline = card.top + HEADER_HEIGHT * 0.64;
    fonts.draw_text(
        canvas,
        esc_label,
        esc_x,
        header_baseline,
        TextStyle::new(WriterFontFamily::Gothic, esc_size, 0, 0x44),
        Some(card),
    );

    let mut title_right = esc_x - 12.0;
    if view.read_only {
        let ro_label = "読取専用";
        let ro_size = 19.0f32;
        let ro_text_w = fonts.measure_text(ro_label, WriterFontFamily::Gothic, ro_size, 2);
        let ro_pad_x = 10.0f32;
        let ro_w = ro_text_w + ro_pad_x * 2.0;
        let ro_h = 30.0f32;
        let ro_top = card.top + (HEADER_HEIGHT - ro_h) * 0.5;
        let ro_rect = RectF::new(title_right - ro_w, ro_top, title_right, ro_top + ro_h);
        canvas.fill_rect(ro_rect, 0x00);
        fonts.draw_text_centered(
            canvas,
            ro_label,
            ro_rect,
            TextStyle::new(WriterFontFamily::Gothic, ro_size, 2, 0xFF),
        );
        title_right = ro_rect.left - 12.0;
    }

    let raw_title = match view.query_reading.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reading) if reading != view.query_word => {
            format!("{}（{}）", view.query_word, reading)
        }
        _ => view.query_word.to_string(),
    };
    let title_size = 26.0f32;
    let title_max_w = (title_right - inner_left).max(40.0);
    let title_text = truncate_to_width(fonts, &raw_title, title_max_w, title_size, 2);
    let title_clip = RectF::new(
        inner_left,
        card.top + 4.0,
        title_right.max(inner_left),
        header_div_y,
    );
    fonts.draw_text(
        canvas,
        &title_text,
        inner_left,
        header_baseline,
        TextStyle::new(WriterFontFamily::Gothic, title_size, 2, 0x00),
        Some(title_clip),
    );
    canvas.draw_hline(card.left + 12.0, card.right - 12.0, header_div_y, 2.0, 0x00);

    // Body: definitions + selectable candidates.
    let body_top = header_div_y + 10.0;
    let body_bottom = footer_top - 8.0;
    let body_clip = RectF::new(inner_left, body_top, inner_right, body_bottom);
    let mut y = body_top;
    let has_entries = !view.entries.is_empty();
    let has_candidates = !view.candidates.is_empty();

    if !has_entries && !has_candidates {
        fonts.draw_text(
            canvas,
            "辞書の項目が見つかりませんでした",
            inner_left,
            y + 28.0,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x33),
            Some(body_clip),
        );
    } else if !has_entries {
        fonts.draw_text(
            canvas,
            "見出し語の解説はありません",
            inner_left,
            y + 22.0,
            TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x44),
            Some(body_clip),
        );
        y += ENTRY_LINE_HEIGHT + 4.0;
    } else {
        // Reserve enough space for at least the header and one candidate row when candidates exist.
        let reserve_for_cands = if has_candidates {
            16.0 + 26.0 + CANDIDATE_ROW_HEIGHT
        } else {
            0.0
        };
        let entry_limit_y = (body_bottom - reserve_for_cands).max(body_top + ENTRY_LINE_HEIGHT);
        for entry in view.entries.iter().take(MAX_DISPLAY_ENTRIES) {
            if y + ENTRY_LINE_HEIGHT > entry_limit_y {
                break;
            }
            let body_text = if !entry.definition.trim().is_empty() {
                entry.definition.trim()
            } else {
                entry.brief_note.trim()
            };
            let line_raw = if !entry.reading.trim().is_empty() {
                format!("・【{}】{}", entry.reading.trim(), body_text)
            } else {
                format!("・{}", body_text)
            };
            let line = truncate_to_width(fonts, &line_raw, inner_w, 21.0, 0);
            fonts.draw_text(
                canvas,
                &line,
                inner_left,
                y + 22.0,
                TextStyle::new(WriterFontFamily::Gothic, 21.0, 0, 0x00),
                Some(body_clip),
            );
            y += ENTRY_LINE_HEIGHT;
        }
        y += 6.0;
    }

    let mut candidate_rows = Vec::new();
    if has_candidates {
        canvas.draw_hline(inner_left, inner_right, y + 4.0, 1.0, 0x00);
        y += 14.0;
        let section_label = if view.read_only {
            "類語・同音語（読取専用）"
        } else {
            "置換候補（類語・同音語）"
        };
        fonts.draw_text(
            canvas,
            section_label,
            inner_left,
            y + 18.0,
            TextStyle::new(WriterFontFamily::Gothic, 19.0, 0, 0x33),
            Some(body_clip),
        );
        let list_top = y + 28.0;
        let max_visible_rows = ((body_bottom - list_top) / CANDIDATE_ROW_STRIDE)
            .floor()
            .max(1.0) as usize;
        let safe_sel = view.selected_index.min(view.candidates.len() - 1);
        let win_start = if safe_sel >= max_visible_rows {
            safe_sel + 1 - max_visible_rows
        } else {
            0
        };
        let win_end = (win_start + max_visible_rows).min(view.candidates.len());

        for (slot, (cand_idx, cand)) in view.candidates[win_start..win_end]
            .iter()
            .enumerate()
            .map(|(slot, cand)| (slot, (win_start + slot, cand)))
        {
            let row_top = list_top + slot as f32 * CANDIDATE_ROW_STRIDE;
            let row_bottom = (row_top + CANDIDATE_ROW_HEIGHT).min(body_bottom);
            if row_bottom - row_top < 16.0 {
                break;
            }
            let row_rect = RectF::new(inner_left, row_top, inner_right, row_bottom);
            let is_selected = cand_idx == safe_sel;
            if is_selected {
                canvas.fill_rect(row_rect, 0x00);
            } else {
                canvas.fill_rect(row_rect, 0xFF);
                canvas.stroke_rect(row_rect, 1.0, 0x00);
            }
            let fg = if is_selected { 0xFF } else { 0x00 };
            let weight = if is_selected { 2 } else { 0 };
            let raw_label = if !cand.note.trim().is_empty() {
                format!(
                    "{}. {} {} — {}",
                    cand_idx + 1,
                    cand.badge.label(),
                    cand.surface,
                    cand.note.trim()
                )
            } else {
                format!("{}. {} {}", cand_idx + 1, cand.badge.label(), cand.surface)
            };
            let label = truncate_to_width(fonts, &raw_label, row_rect.width() - 24.0, 22.0, weight);
            fonts.draw_text(
                canvas,
                &label,
                row_rect.left + 12.0,
                row_rect.center_y() + 22.0 * 0.34,
                TextStyle::new(WriterFontFamily::Gothic, 22.0, weight, fg),
                Some(row_rect),
            );
            candidate_rows.push(LexiconCandidateRowLayout {
                candidate_index: cand_idx,
                rect: row_rect,
            });
        }
    } else if has_entries {
        fonts.draw_text(
            canvas,
            "置換候補はありません",
            inner_left,
            y + 24.0,
            TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x44),
            Some(body_clip),
        );
    }

    // Footer hint bar.
    canvas.draw_hline(card.left + 12.0, card.right - 12.0, footer_top, 2.0, 0x00);
    let footer_hint = if view.read_only {
        "↑↓ 閲覧 / Esc 閉じる (読取専用)"
    } else if has_candidates {
        "↑↓ 選択 / Enter 置換 / Esc 閉じる"
    } else {
        "Esc 閉じる"
    };
    let footer_clip = RectF::new(inner_left, footer_top + 2.0, inner_right, card.bottom - 2.0);
    fonts.draw_text(
        canvas,
        footer_hint,
        inner_left,
        footer_top + FOOTER_HEIGHT * 0.65,
        TextStyle::new(WriterFontFamily::Gothic, 19.0, 0, 0x33),
        Some(footer_clip),
    );

    LexiconOverlayLayout {
        card,
        close_btn,
        candidate_rows,
    }
}
