//! Pure read-only E-Ink card widget for the isolated furigana (Ruby) editor
//! (`FuriganaEdit`).
//!
//! Accepts borrowed view-model structs only; has zero dependency on
//! `crate::app` or `crate::lexicon` and holds no mutable state.

use crate::ime::{ImePhase, ImeRenderState};
use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;
use unicode_segmentation::UnicodeSegmentation;

/// Bottom margin reserved strictly below the card so `CandidateBar` and its
/// optional homophone note strip never overlap the card on any orientation.
const CANDIDATE_RESERVE_H: f32 = STATUS_BAR_HEIGHT + 56.0;
const CARD_PAD_X: f32 = 24.0;
const HEADER_HEIGHT: f32 = 54.0;
const PREVIEW_HEIGHT: f32 = 96.0;
const INPUT_ROW_HEIGHT: f32 = 66.0;
const ACTION_ROW_HEIGHT: f32 = 48.0;
const FOOTER_HEIGHT: f32 = 36.0;
const BTN_GAP: f32 = 12.0;

/// Pure borrowed view-model rendered by [`render_furigana_overlay`].
#[derive(Debug, Clone, Copy)]
pub struct FuriganaOverlayView<'a> {
    pub base_text: &'a str,
    pub reading_before_cursor: &'a str,
    pub reading_after_cursor: &'a str,
    pub ime_state: &'a ImeRenderState,
    pub ime_mode_label: &'a str,
    pub had_existing_ruby: bool,
}

/// Cached geometry returned by [`render_furigana_overlay`] for touch hit-testing.
#[derive(Debug, Clone, PartialEq)]
pub struct FuriganaOverlayLayout {
    pub card: RectF,
    pub confirm_btn: RectF,
    pub remove_btn: Option<RectF>,
    pub cancel_btn: RectF,
}

/// Logical hit-test result for a tap while `FuriganaEdit` is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuriganaTouchAction {
    Confirm,
    Remove,
    Cancel,
    CardBackground,
    OutsideCard,
}

impl FuriganaOverlayLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> FuriganaTouchAction {
        if self.confirm_btn.contains(x, y) {
            return FuriganaTouchAction::Confirm;
        }
        if let Some(remove_btn) = self.remove_btn {
            if remove_btn.contains(x, y) {
                return FuriganaTouchAction::Remove;
            }
        }
        if self.cancel_btn.contains(x, y) {
            return FuriganaTouchAction::Cancel;
        }
        if self.card.contains(x, y) {
            FuriganaTouchAction::CardBackground
        } else {
            FuriganaTouchAction::OutsideCard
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
    let avail_h = (logical_h as f32 - CANDIDATE_RESERVE_H).max(240.0);
    let margin_x = if avail_w >= 900.0 { 120.0 } else { 24.0 };
    let card_w = (avail_w - margin_x * 2.0).clamp(320.0, 760.0).min(avail_w);
    let card_h = 356.0f32.min((avail_h - 16.0).max(240.0));
    let left = ((avail_w - card_w) * 0.5).max(0.0);
    let top = ((avail_h - card_h) * 0.5).max(8.0);
    RectF::new(
        left,
        top,
        (left + card_w).min(avail_w),
        (top + card_h).min(avail_h),
    )
}

fn draw_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    primary: bool,
) {
    if primary {
        canvas.fill_rect(rect, 0x00);
        fonts.draw_text_centered(
            canvas,
            label,
            rect,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 2, 0xFF),
        );
    } else {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
        fonts.draw_text_centered(
            canvas,
            label,
            rect,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x00),
        );
    }
}

fn render_header(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    ime_mode_label: &str,
) -> f32 {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let header_div_y = card.top + HEADER_HEIGHT;
    let baseline = card.top + HEADER_HEIGHT * 0.65;

    let esc_label = "[Esc]";
    let esc_size = 19.0f32;
    let esc_w = fonts.measure_text(esc_label, WriterFontFamily::Gothic, esc_size, 0);
    let esc_x = inner_right - esc_w;
    fonts.draw_text(
        canvas,
        esc_label,
        esc_x,
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, esc_size, 0, 0x44),
        Some(card),
    );

    let badge_text = if ime_mode_label.trim().is_empty() {
        "あ"
    } else {
        ime_mode_label
    };
    let badge_size = 20.0f32;
    let badge_text_w = fonts.measure_text(badge_text, WriterFontFamily::Gothic, badge_size, 2);
    let badge_w = (badge_text_w + 18.0).max(34.0);
    let badge_h = 30.0f32;
    let badge_right = esc_x - 12.0;
    let badge_top = card.top + (HEADER_HEIGHT - badge_h) * 0.5;
    let badge_rect = RectF::new(
        badge_right - badge_w,
        badge_top,
        badge_right,
        badge_top + badge_h,
    );
    canvas.fill_rect(badge_rect, 0x00);
    fonts.draw_text_centered(
        canvas,
        badge_text,
        badge_rect,
        TextStyle::new(WriterFontFamily::Gothic, badge_size, 2, 0xFF),
    );

    let title_clip = RectF::new(
        inner_left,
        card.top + 4.0,
        (badge_rect.left - 12.0).max(inner_left),
        header_div_y,
    );
    fonts.draw_text(
        canvas,
        "ルビ編集",
        inner_left,
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, 24.0, 2, 0x00),
        Some(title_clip),
    );
    canvas.draw_hline(card.left + 12.0, card.right - 12.0, header_div_y, 2.0, 0x00);
    header_div_y
}

fn render_preview(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    preview_rect: RectF,
    view: &FuriganaOverlayView<'_>,
) {
    canvas.fill_rect(preview_rect, 0xFF);
    canvas.stroke_rect(preview_rect, 1.0, 0x88);

    let inner_w = (preview_rect.width() - 28.0).max(40.0);
    let mut base_size = 36.0f32;
    while base_size > 22.0
        && fonts.measure_text(view.base_text, WriterFontFamily::Gothic, base_size, 0) > inner_w
    {
        base_size -= 2.0;
    }
    let base_text = truncate_to_width(fonts, view.base_text, inner_w, base_size, 0);
    let base_w = fonts.measure_text(&base_text, WriterFontFamily::Gothic, base_size, 0);

    let ruby_size = (base_size * 0.45).clamp(13.0, 18.0);
    let live_reading = format!(
        "{}{}{}",
        view.reading_before_cursor, view.ime_state.inline_text, view.reading_after_cursor
    );
    let is_placeholder = live_reading.is_empty();
    let ruby_raw = if is_placeholder {
        "(読みを入力)"
    } else {
        live_reading.as_str()
    };
    let ruby_text = truncate_to_width(fonts, ruby_raw, inner_w, ruby_size, 0);
    let ruby_w = fonts.measure_text(&ruby_text, WriterFontFamily::Gothic, ruby_size, 0);

    let ruby_baseline = preview_rect.top + 30.0;
    let base_baseline = preview_rect.top + 38.0 + base_size * 1.02;
    let center_x = preview_rect.center_x();
    fonts.draw_text(
        canvas,
        &ruby_text,
        center_x - ruby_w * 0.5,
        ruby_baseline,
        TextStyle::new(
            WriterFontFamily::Gothic,
            ruby_size,
            0,
            if is_placeholder { 0x66 } else { 0x00 },
        ),
        Some(preview_rect),
    );
    fonts.draw_text(
        canvas,
        &base_text,
        center_x - base_w * 0.5,
        base_baseline,
        TextStyle::new(WriterFontFamily::Gothic, base_size, 0, 0x00),
        Some(preview_rect),
    );
}

fn render_input_box(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    row_rect: RectF,
    view: &FuriganaOverlayView<'_>,
) {
    let label = "読み";
    let label_size = 20.0f32;
    let label_w = fonts.measure_text(label, WriterFontFamily::Gothic, label_size, 2);
    fonts.draw_text(
        canvas,
        label,
        row_rect.left,
        row_rect.center_y() + label_size * 0.34,
        TextStyle::new(WriterFontFamily::Gothic, label_size, 2, 0x00),
        Some(row_rect),
    );

    let box_rect = RectF::new(
        (row_rect.left + label_w + 14.0).min(row_rect.right - 80.0),
        row_rect.top + 10.0,
        row_rect.right,
        row_rect.bottom - 10.0,
    );
    canvas.fill_rect(box_rect, 0xFF);
    canvas.stroke_rect(box_rect, 2.0, 0x00);

    let text_size = 24.0f32;
    let pad_x = 12.0f32;
    let inner_clip = RectF::new(
        box_rect.left + pad_x,
        box_rect.top + 2.0,
        box_rect.right - pad_x,
        box_rect.bottom - 2.0,
    );
    let inner_w = inner_clip.width().max(20.0);

    let before_w = fonts.measure_text(
        view.reading_before_cursor,
        WriterFontFamily::Gothic,
        text_size,
        0,
    );
    let composing = view.ime_state.is_composing();
    let ime_w = if composing {
        fonts.measure_text(
            &view.ime_state.inline_text,
            WriterFontFamily::Gothic,
            text_size,
            0,
        )
    } else {
        0.0
    };
    let scroll_x = (before_w + ime_w - inner_w + 6.0).max(0.0);
    let mut pen_x = inner_clip.left - scroll_x;
    let baseline = box_rect.center_y() + text_size * 0.34;
    let underline_y = baseline + 5.0;

    if !view.reading_before_cursor.is_empty() {
        pen_x += fonts.draw_text(
            canvas,
            view.reading_before_cursor,
            pen_x,
            baseline,
            TextStyle::new(WriterFontFamily::Gothic, text_size, 0, 0x00),
            Some(inner_clip),
        );
    }

    if composing {
        let inline = &view.ime_state.inline_text;
        let is_pre_edit = view.ime_state.phase == ImePhase::PreEdit;
        if view.ime_state.clause_spans.is_empty() {
            let w = fonts.draw_text(
                canvas,
                inline,
                pen_x,
                baseline,
                TextStyle::new(WriterFontFamily::Gothic, text_size, 0, 0x00),
                Some(inner_clip),
            );
            canvas.with_clip(inner_clip, |canvas| {
                canvas.draw_hline(pen_x, pen_x + w, underline_y, 2.0, 0x00);
            });
            pen_x += w;
        } else {
            for span in &view.ime_state.clause_spans {
                let Some(seg) = inline.get(span.start_byte..span.end_byte) else {
                    continue;
                };
                if seg.is_empty() {
                    continue;
                }
                let focused_convert = span.is_focused && !is_pre_edit;
                let weight = if focused_convert { 2 } else { 0 };
                let seg_w = fonts.measure_text(seg, WriterFontFamily::Gothic, text_size, weight);
                if focused_convert {
                    let hl = RectF::new(
                        pen_x,
                        box_rect.top + 6.0,
                        pen_x + seg_w,
                        box_rect.bottom - 6.0,
                    );
                    canvas.with_clip(inner_clip, |canvas| {
                        canvas.fill_rect(hl, 0x00);
                    });
                    fonts.draw_text(
                        canvas,
                        seg,
                        pen_x,
                        baseline,
                        TextStyle::new(WriterFontFamily::Gothic, text_size, weight, 0xFF),
                        Some(inner_clip),
                    );
                } else {
                    fonts.draw_text(
                        canvas,
                        seg,
                        pen_x,
                        baseline,
                        TextStyle::new(WriterFontFamily::Gothic, text_size, 0, 0x00),
                        Some(inner_clip),
                    );
                    let (thick, gray) = if is_pre_edit {
                        (2.0, 0x00)
                    } else {
                        (1.5, 0x44)
                    };
                    canvas.with_clip(inner_clip, |canvas| {
                        canvas.draw_hline(pen_x, pen_x + seg_w, underline_y, thick, gray);
                    });
                }
                pen_x += seg_w;
            }
        }
    } else {
        canvas.with_clip(inner_clip, |canvas| {
            canvas.draw_vline(pen_x, box_rect.top + 8.0, box_rect.bottom - 8.0, 2.5, 0x00);
        });
    }

    if !view.reading_after_cursor.is_empty() {
        fonts.draw_text(
            canvas,
            view.reading_after_cursor,
            pen_x,
            baseline,
            TextStyle::new(WriterFontFamily::Gothic, text_size, 0, 0x00),
            Some(inner_clip),
        );
    }
}

/// Renders the isolated furigana (Ruby) editing card into `canvas` and returns
/// its exact hit-test geometry.
pub fn render_furigana_overlay(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    view: &FuriganaOverlayView<'_>,
) -> FuriganaOverlayLayout {
    let card = compute_card_rect(canvas.width, canvas.height);
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let inner_w = (inner_right - inner_left).max(40.0);

    canvas.fill_rect(card, 0xFF);
    canvas.stroke_rect(card, 4.0, 0x00);

    let header_div_y = render_header(canvas, fonts, card, view.ime_mode_label);
    let footer_top = card.bottom - FOOTER_HEIGHT;
    let avail_mid = (footer_top - header_div_y).max(160.0);
    let gap = ((avail_mid - PREVIEW_HEIGHT - INPUT_ROW_HEIGHT - ACTION_ROW_HEIGHT) / 4.0)
        .clamp(4.0, 14.0);

    let preview_top = header_div_y + gap;
    let preview_rect = RectF::new(
        inner_left,
        preview_top,
        inner_right,
        preview_top + PREVIEW_HEIGHT,
    );
    render_preview(canvas, fonts, preview_rect, view);

    let input_top = preview_rect.bottom + gap;
    let input_row = RectF::new(
        inner_left,
        input_top,
        inner_right,
        input_top + INPUT_ROW_HEIGHT,
    );
    render_input_box(canvas, fonts, input_row, view);

    let btn_top = input_row.bottom + gap;
    let btn_bottom = (btn_top + ACTION_ROW_HEIGHT).min(footer_top - 4.0);
    let (confirm_btn, remove_btn, cancel_btn) = if view.had_existing_ruby {
        let btn_w = ((inner_w - BTN_GAP * 2.0) / 3.0).max(40.0);
        let confirm = RectF::new(inner_left, btn_top, inner_left + btn_w, btn_bottom);
        let remove = RectF::new(
            confirm.right + BTN_GAP,
            btn_top,
            confirm.right + BTN_GAP + btn_w,
            btn_bottom,
        );
        let cancel = RectF::new(remove.right + BTN_GAP, btn_top, inner_right, btn_bottom);
        draw_button(canvas, fonts, confirm, "確定", true);
        draw_button(canvas, fonts, remove, "ルビ削除", false);
        draw_button(canvas, fonts, cancel, "キャンセル", false);
        (confirm, Some(remove), cancel)
    } else {
        let btn_w = ((inner_w - BTN_GAP) / 2.0).max(40.0);
        let confirm = RectF::new(inner_left, btn_top, inner_left + btn_w, btn_bottom);
        let cancel = RectF::new(confirm.right + BTN_GAP, btn_top, inner_right, btn_bottom);
        draw_button(canvas, fonts, confirm, "確定", true);
        draw_button(canvas, fonts, cancel, "キャンセル", false);
        (confirm, None, cancel)
    };

    canvas.draw_hline(card.left + 12.0, card.right - 12.0, footer_top, 1.5, 0x00);
    let hint_raw = if view.had_existing_ruby {
        "Enter 確定 / 空欄で削除 / Esc 取消"
    } else {
        "Enter 確定 / Esc 取消"
    };
    let hint_text = truncate_to_width(fonts, hint_raw, inner_w, 18.0, 0);
    let footer_clip = RectF::new(inner_left, footer_top + 2.0, inner_right, card.bottom - 2.0);
    fonts.draw_text(
        canvas,
        &hint_text,
        inner_left,
        footer_top + FOOTER_HEIGHT * 0.66,
        TextStyle::new(WriterFontFamily::Gothic, 18.0, 0, 0x33),
        Some(footer_clip),
    );

    FuriganaOverlayLayout {
        card,
        confirm_btn,
        remove_btn,
        cancel_btn,
    }
}
