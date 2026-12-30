use super::{
    ZhuyinCandidateRowLayout, ZhuyinCandidateView, ZhuyinOverlayLayout, ZhuyinOverlayView,
};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, truncate_to_width, ButtonSpec};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;

const HEADER_HEIGHT: f32 = 64.0;
const INPUT_STRIP_HEIGHT: f32 = 74.0;
const FOOTER_HEIGHT: f32 = 44.0;
const CARD_PAD_X: f32 = 24.0;
const CANDIDATE_ROW_HEIGHT: f32 = 92.0;
const CANDIDATE_ROW_STRIDE: f32 = 98.0;
const INPUT_FONT_SIZE: f32 = 42.0;
const CAND_TITLE_SIZE: f32 = 40.0;
const CAND_NOTE_SIZE: f32 = 28.0;
const BADGE_FONT_SIZE: f32 = 20.0;
const SMALL_BTN_W: f32 = 40.0;
const SMALL_BTN_H: f32 = 30.0;

struct CandidateRenderOut {
    rows: Vec<ZhuyinCandidateRowLayout>,
    visible_rows: usize,
    win_start: usize,
}

fn compute_card_rect(logical_w: usize, logical_h: usize) -> RectF {
    let avail_w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(240.0);
    let margin_x = if avail_w >= 900.0 { 40.0 } else { 16.0 };
    let card_w = (avail_w - margin_x * 2.0).clamp(260.0, 1240.0).min(avail_w);
    let card_h = (avail_h * 0.88)
        .clamp(280.0, (avail_h - 20.0).max(260.0))
        .min(1280.0)
        .min(avail_h);
    let left = ((avail_w - card_w) * 0.5).max(0.0);
    let top = (avail_h - card_h - 10.0).max(8.0);
    RectF::new(
        left,
        top,
        (left + card_w).min(avail_w),
        (top + card_h).min(avail_h),
    )
}

fn render_header(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    read_only: bool,
) -> RectF {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let header_div_y = card.top + HEADER_HEIGHT;
    let close_w = 44.0f32;
    let close_h = 38.0f32;
    let close_top = card.top + (HEADER_HEIGHT - close_h) * 0.5;
    let close_btn = RectF::new(
        inner_right - close_w,
        close_top,
        inner_right,
        close_top + close_h,
    );
    canvas.fill_rect(close_btn, 0xFF);
    canvas.stroke_rect(close_btn, 2.0, 0x00);
    canvas.draw_cross(close_btn.center_x(), close_btn.center_y(), 16.0, 2.5, 0x00);

    let esc_label = "[Esc]";
    let esc_size = 18.0f32;
    let esc_w = fonts.measure_text(esc_label, WriterFontFamily::Gothic, esc_size, 0);
    let esc_x = close_btn.left - esc_w - 10.0;
    let baseline = card.top + HEADER_HEIGHT * 0.66;
    fonts.draw_text(
        canvas,
        esc_label,
        esc_x,
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, esc_size, 0, 0x44),
        Some(card),
    );

    let mut title_right = esc_x - 10.0;
    if read_only {
        let ro_label = loc::LEXICON_READ_ONLY_BADGE;
        let ro_size = 18.0f32;
        let ro_w = fonts.measure_text(ro_label, WriterFontFamily::Gothic, ro_size, 2) + 18.0;
        let ro_h = 28.0f32;
        let ro_top = card.top + (HEADER_HEIGHT - ro_h) * 0.5;
        let ro_rect = RectF::new(title_right - ro_w, ro_top, title_right, ro_top + ro_h);
        canvas.fill_rect(ro_rect, 0x00);
        fonts.draw_text_centered(
            canvas,
            ro_label,
            ro_rect,
            TextStyle::new(WriterFontFamily::Gothic, ro_size, 2, 0xFF),
        );
        title_right = ro_rect.left - 10.0;
    }

    let title_size = 34.0f32;
    let title = truncate_to_width(
        fonts,
        loc::ZHUYIN_TITLE,
        (title_right - inner_left).max(40.0),
        title_size,
        2,
    );
    let title_clip = RectF::new(
        inner_left,
        card.top + 4.0,
        title_right.max(inner_left),
        header_div_y,
    );
    fonts.draw_text(
        canvas,
        &title,
        inner_left,
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, title_size, 2, 0x00),
        Some(title_clip),
    );
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, header_div_y, 2.0, 0x00);
    close_btn
}

fn render_input_strip(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    view: &ZhuyinOverlayView<'_>,
) -> (Option<RectF>, f32) {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let strip_top = card.top + HEADER_HEIGHT + 10.0;
    let strip_box = RectF::new(
        inner_left,
        strip_top,
        inner_right,
        strip_top + INPUT_STRIP_HEIGHT,
    );
    canvas.fill_rect(strip_box, 0xFF);
    canvas.stroke_rect(strip_box, 2.0, 0x00);

    let (clear_btn, text_right) = if !view.zhuyin_display.is_empty() || view.invalid_active {
        let btn_w = 88.0f32;
        let btn_h = 44.0f32;
        let btn_top = strip_box.top + (INPUT_STRIP_HEIGHT - btn_h) * 0.5;
        let rect = RectF::new(
            strip_box.right - 12.0 - btn_w,
            btn_top,
            strip_box.right - 12.0,
            btn_top + btn_h,
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(rect, loc::ZHUYIN_CLEAR_BTN, false, 20.0),
        );
        (Some(rect), rect.left - 12.0)
    } else {
        (None, strip_box.right - 14.0)
    };

    let text_left = strip_box.left + 16.0;
    let max_w = (text_right - text_left).max(40.0);
    let clip = RectF::new(
        text_left,
        strip_box.top + 2.0,
        text_right.max(text_left),
        strip_box.bottom - 2.0,
    );
    if view.zhuyin_display.is_empty() {
        let placeholder = truncate_to_width(fonts, loc::ZHUYIN_PLACEHOLDER, max_w, 26.0, 0);
        fonts.draw_text(
            canvas,
            &placeholder,
            text_left,
            strip_box.center_y() + 26.0 * 0.35,
            TextStyle::new(WriterFontFamily::Gothic, 26.0, 0, 0x55),
            Some(clip),
        );
    } else {
        let suffix = if view.invalid_active { " | [?]" } else { " |" };
        let display = format!("{}{}", view.zhuyin_display, suffix);
        let text = truncate_to_width(fonts, &display, max_w, INPUT_FONT_SIZE, 2);
        fonts.draw_text(
            canvas,
            &text,
            text_left,
            strip_box.center_y() + INPUT_FONT_SIZE * 0.34,
            TextStyle::new(WriterFontFamily::Gothic, INPUT_FONT_SIZE, 2, 0x00),
            Some(clip),
        );
    }
    (clear_btn, strip_box.bottom + 10.0)
}

fn format_candidate_badges(cand: &ZhuyinCandidateView<'_>) -> String {
    let mut parts = Vec::with_capacity(3);
    if cand.has_okurigana {
        parts.push(loc::ZHUYIN_BADGE_OKURIGANA);
    }
    if cand.in_lexicon {
        parts.push(loc::ZHUYIN_BADGE_LEXICON);
    }
    if !cand.tone_exact {
        parts.push(loc::ZHUYIN_BADGE_RELAXED);
    }
    parts.join(" ")
}

fn render_candidates(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: RectF,
    view: &ZhuyinOverlayView<'_>,
) -> CandidateRenderOut {
    if !view.index_available {
        let msg = truncate_to_width(fonts, loc::ZHUYIN_NO_INDEX, bounds.width(), 32.0, 0);
        fonts.draw_text(
            canvas,
            &msg,
            bounds.left,
            bounds.top + 48.0,
            TextStyle::new(WriterFontFamily::Gothic, 32.0, 0, 0x33),
            Some(bounds),
        );
        return CandidateRenderOut {
            rows: Vec::new(),
            visible_rows: 0,
            win_start: 0,
        };
    }
    if view.zhuyin_display.is_empty() {
        let msg = truncate_to_width(fonts, loc::ZHUYIN_EMPTY_GUIDE, bounds.width(), 32.0, 0);
        fonts.draw_text(
            canvas,
            &msg,
            bounds.left,
            bounds.top + 48.0,
            TextStyle::new(WriterFontFamily::Gothic, 32.0, 0, 0x44),
            Some(bounds),
        );
        return CandidateRenderOut {
            rows: Vec::new(),
            visible_rows: 0,
            win_start: 0,
        };
    }
    if view.candidates.is_empty() {
        let msg = truncate_to_width(fonts, loc::ZHUYIN_NO_MATCH, bounds.width(), 34.0, 0);
        fonts.draw_text(
            canvas,
            &msg,
            bounds.left,
            bounds.top + 48.0,
            TextStyle::new(WriterFontFamily::Gothic, 34.0, 0, 0x33),
            Some(bounds),
        );
        return CandidateRenderOut {
            rows: Vec::new(),
            visible_rows: 0,
            win_start: 0,
        };
    }

    let visible_rows = ((bounds.height() / CANDIDATE_ROW_STRIDE).floor() as usize).max(1);
    let safe_sel = view.selected_index.min(view.candidates.len() - 1);
    let win_start = (safe_sel / visible_rows) * visible_rows;
    let win_end = (win_start + visible_rows).min(view.candidates.len());

    let mut rows = Vec::with_capacity(win_end - win_start);
    for (slot, cand_idx) in (win_start..win_end).enumerate() {
        let cand = &view.candidates[cand_idx];
        let row_top = bounds.top + slot as f32 * CANDIDATE_ROW_STRIDE;
        let row_bottom = (row_top + CANDIDATE_ROW_HEIGHT).min(bounds.bottom);
        if row_bottom - row_top < 32.0 {
            break;
        }
        let row_rect = RectF::new(bounds.left, row_top, bounds.right, row_bottom);
        let is_selected = cand_idx == safe_sel;
        if is_selected {
            canvas.fill_rect(row_rect, 0x00);
        } else {
            canvas.fill_rect(row_rect, 0xFF);
            canvas.stroke_rect(row_rect, 1.0, 0x00);
        }
        let fg = if is_selected { 0xFF } else { 0x00 };
        let note_fg = if is_selected { 0xFF } else { 0x33 };
        let weight = if is_selected { 2 } else { 0 };

        let badges = format_candidate_badges(cand);
        let mut title_right = row_rect.right - 14.0;
        if !badges.is_empty() {
            let bw = fonts.measure_text(&badges, WriterFontFamily::Gothic, BADGE_FONT_SIZE, 0);
            let bx = row_rect.right - 14.0 - bw;
            fonts.draw_text(
                canvas,
                &badges,
                bx,
                row_rect.top + 38.0,
                TextStyle::new(WriterFontFamily::Gothic, BADGE_FONT_SIZE, 0, note_fg),
                Some(row_rect),
            );
            title_right = bx - 12.0;
        }

        let title_raw =
            loc::format_zhuyin_candidate_title(cand_idx + 1, cand.surface, cand.reading);
        let title_max_w = (title_right - (row_rect.left + 14.0)).max(40.0);
        let title = truncate_to_width(fonts, &title_raw, title_max_w, CAND_TITLE_SIZE, weight);
        fonts.draw_text(
            canvas,
            &title,
            row_rect.left + 14.0,
            row_rect.top + 44.0,
            TextStyle::new(WriterFontFamily::Gothic, CAND_TITLE_SIZE, weight, fg),
            Some(row_rect),
        );

        let note_line = cand.brief_note.lines().next().unwrap_or("").trim();
        if !note_line.is_empty() && row_rect.height() >= 76.0 {
            let note = truncate_to_width(
                fonts,
                note_line,
                (row_rect.width() - 28.0).max(40.0),
                CAND_NOTE_SIZE,
                0,
            );
            fonts.draw_text(
                canvas,
                &note,
                row_rect.left + 16.0,
                row_rect.top + 80.0,
                TextStyle::new(WriterFontFamily::Gothic, CAND_NOTE_SIZE, 0, note_fg),
                Some(row_rect),
            );
        }

        rows.push(ZhuyinCandidateRowLayout {
            candidate_index: cand_idx,
            rect: row_rect,
        });
    }

    CandidateRenderOut {
        rows,
        visible_rows,
        win_start,
    }
}

fn render_footer(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    view: &ZhuyinOverlayView<'_>,
    cand_out: &CandidateRenderOut,
) -> (Option<RectF>, Option<RectF>, Option<RectF>) {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let footer_top = card.bottom - FOOTER_HEIGHT;
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, footer_top, 2.0, 0x00);

    let btn_top = footer_top + (FOOTER_HEIGHT - SMALL_BTN_H) * 0.5;
    let mut right_cursor = inner_right;
    let (prev_page_btn, next_page_btn) =
        if cand_out.visible_rows > 0 && view.candidates.len() > cand_out.visible_rows {
            let cur_page = (cand_out.win_start / cand_out.visible_rows) + 1;
            let total_pages = view.candidates.len().div_ceil(cand_out.visible_rows);
            let page_text = loc::format_lexicon_page_indicator(cur_page, total_pages);
            let page_w = fonts.measure_text(&page_text, WriterFontFamily::Gothic, 18.0, 0);
            let next = RectF::new(
                right_cursor - SMALL_BTN_W,
                btn_top,
                right_cursor,
                btn_top + SMALL_BTN_H,
            );
            let page_right = next.left - 8.0;
            let page_left = page_right - page_w;
            let prev = RectF::new(
                page_left - 8.0 - SMALL_BTN_W,
                btn_top,
                page_left - 8.0,
                btn_top + SMALL_BTN_H,
            );
            draw_button(canvas, fonts, ButtonSpec::new(prev, "◀", false, 16.0));
            fonts.draw_text(
                canvas,
                &page_text,
                page_left,
                footer_top + FOOTER_HEIGHT * 0.65,
                TextStyle::new(WriterFontFamily::Gothic, 18.0, 0, 0x00),
                Some(card),
            );
            draw_button(canvas, fonts, ButtonSpec::new(next, "▶", false, 16.0));
            right_cursor = prev.left - 10.0;
            (Some(prev), Some(next))
        } else {
            (None, None)
        };

    let lexicon_btn = if !view.candidates.is_empty() {
        let btn_w = 128.0f32;
        let rect = RectF::new(
            right_cursor - btn_w,
            btn_top,
            right_cursor,
            btn_top + SMALL_BTN_H,
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(rect, loc::ZHUYIN_LEXICON_BTN, false, 17.0),
        );
        right_cursor = rect.left - 10.0;
        Some(rect)
    } else {
        None
    };

    let hint_raw = if view.read_only {
        loc::ZHUYIN_HINT_READ_ONLY
    } else {
        loc::ZHUYIN_HINT_INSERT
    };
    let hint_max_w = (right_cursor - inner_left).max(40.0);
    let hint = truncate_to_width(fonts, hint_raw, hint_max_w, 18.0, 0);
    let footer_clip = RectF::new(
        inner_left,
        footer_top + 2.0,
        right_cursor.max(inner_left),
        card.bottom - 2.0,
    );
    fonts.draw_text(
        canvas,
        &hint,
        inner_left,
        footer_top + FOOTER_HEIGHT * 0.65,
        TextStyle::new(WriterFontFamily::Gothic, 18.0, 0, 0x33),
        Some(footer_clip),
    );
    (lexicon_btn, prev_page_btn, next_page_btn)
}

/// Renders the Daqian Zhuyin reverse-lookup E-Ink card into `canvas` and
/// returns its exact hit-test layout.
pub fn render_zhuyin_overlay(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    view: &ZhuyinOverlayView<'_>,
) -> ZhuyinOverlayLayout {
    let card = compute_card_rect(canvas.width, canvas.height);
    canvas.fill_rect(card, 0xFF);
    canvas.stroke_rect(card, 4.0, 0x00);

    let close_btn = render_header(canvas, fonts, card, view.read_only);
    let (clear_btn, list_top) = render_input_strip(canvas, fonts, card, view);
    let list_bounds = RectF::new(
        card.left + CARD_PAD_X,
        list_top,
        card.right - CARD_PAD_X,
        (card.bottom - FOOTER_HEIGHT - 8.0).max(list_top + 40.0),
    );
    let cand_out = render_candidates(canvas, fonts, list_bounds, view);
    let (lexicon_btn, prev_page_btn, next_page_btn) =
        render_footer(canvas, fonts, card, view, &cand_out);

    ZhuyinOverlayLayout {
        card,
        close_btn,
        clear_btn,
        lexicon_btn,
        prev_page_btn,
        next_page_btn,
        candidate_rows: cand_out.rows,
        visible_rows: cand_out.visible_rows,
    }
}
