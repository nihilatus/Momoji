//! Thesaurus tab rendering (candidate list, group header, usage notes) for
//! `LexiconOverlay`.

use super::render::{
    draw_visual_lines, BodyBounds, BodyRenderResult, VisualLine, BODY_FONT_SIZE, LINE_HEIGHT,
    SMALL_BTN_H, SMALL_BTN_W,
};
use super::{
    LexiconCandidateBadge, LexiconCandidateRowLayout, LexiconCandidateView, LexiconOverlayView,
    LexiconSynonymGroupView,
};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, truncate_to_width, wrap_text_lines, ButtonSpec};

const GROUP_HEADER_HEIGHT: f32 = 50.0;
const CANDIDATE_FONT_SIZE: f32 = 40.0;
const CANDIDATE_ROW_HEIGHT: f32 = 58.0;
const CANDIDATE_ROW_STRIDE: f32 = 64.0;

fn render_candidate_list(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: &BodyBounds,
    candidates: &[LexiconCandidateView<'_>],
    selected_index: usize,
) -> Vec<LexiconCandidateRowLayout> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let row_gap = CANDIDATE_ROW_STRIDE - CANDIDATE_ROW_HEIGHT;
    let max_visible =
        (((bounds.bottom - bounds.top + row_gap) / CANDIDATE_ROW_STRIDE).floor() as usize).max(1);
    let safe_sel = selected_index.min(candidates.len() - 1);
    let win_start = if safe_sel >= max_visible {
        safe_sel + 1 - max_visible
    } else {
        0
    };
    let win_end = (win_start + max_visible).min(candidates.len());

    let mut rows = Vec::with_capacity(win_end - win_start);
    for (slot, cand_idx) in (win_start..win_end).enumerate() {
        let cand = &candidates[cand_idx];
        let row_top = bounds.top + slot as f32 * CANDIDATE_ROW_STRIDE;
        let row_bottom = (row_top + CANDIDATE_ROW_HEIGHT).min(bounds.bottom);
        if row_bottom - row_top < 20.0 {
            break;
        }
        let row_rect = RectF::new(bounds.inner_left, row_top, bounds.inner_right, row_bottom);
        let is_selected = cand_idx == safe_sel;
        if is_selected {
            canvas.fill_rect(row_rect, 0x00);
        } else {
            canvas.fill_rect(row_rect, 0xFF);
            canvas.stroke_rect(row_rect, 1.0, 0x00);
        }
        let fg = if is_selected { 0xFF } else { 0x00 };
        let weight = if is_selected { 2 } else { 0 };
        let surface_label = if !cand.reading.trim().is_empty() {
            format!("{}({})", cand.surface, cand.reading.trim())
        } else {
            cand.surface.to_string()
        };
        let note_line = cand.note.lines().next().unwrap_or("").trim();
        let raw_label = if !note_line.is_empty() {
            format!(
                "{}. {} {} — {}",
                cand_idx + 1,
                cand.badge.label(),
                surface_label,
                note_line
            )
        } else {
            format!("{}. {} {}", cand_idx + 1, cand.badge.label(), surface_label)
        };
        let label = truncate_to_width(
            fonts,
            &raw_label,
            row_rect.width() - 20.0,
            CANDIDATE_FONT_SIZE,
            weight,
        );
        fonts.draw_text(
            canvas,
            &label,
            row_rect.left + 10.0,
            row_rect.center_y() + CANDIDATE_FONT_SIZE * 0.34,
            TextStyle::new(WriterFontFamily::Gothic, CANDIDATE_FONT_SIZE, weight, fg),
            Some(row_rect),
        );
        rows.push(LexiconCandidateRowLayout {
            candidate_index: cand_idx,
            rect: row_rect,
        });
    }
    rows
}

fn render_group_header(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: &BodyBounds,
    group: LexiconSynonymGroupView<'_>,
) -> (Option<RectF>, Option<RectF>, f32) {
    let header_top = bounds.top;
    let btn_top = header_top + (GROUP_HEADER_HEIGHT - SMALL_BTN_H) * 0.5;
    let (prev_btn, next_btn, text_right) = if group.total > 1 {
        let next = RectF::new(
            bounds.inner_right - SMALL_BTN_W,
            btn_top,
            bounds.inner_right,
            btn_top + SMALL_BTN_H,
        );
        let prev = RectF::new(
            next.left - 8.0 - SMALL_BTN_W,
            btn_top,
            next.left - 8.0,
            btn_top + SMALL_BTN_H,
        );
        draw_button(canvas, fonts, ButtonSpec::new(prev, "◀", false, 18.0));
        draw_button(canvas, fonts, ButtonSpec::new(next, "▶", false, 18.0));
        (Some(prev), Some(next), prev.left - 10.0)
    } else {
        (None, None, bounds.inner_right)
    };
    let raw_label = if group.total > 1 {
        loc::format_lexicon_group_header(group.index + 1, group.total, group.label.trim())
    } else {
        format!("{}{}", loc::LEXICON_GROUP_COMMON_PREFIX, group.label.trim())
    };
    let label = truncate_to_width(
        fonts,
        &raw_label,
        (text_right - bounds.inner_left).max(40.0),
        32.0,
        2,
    );
    let clip = RectF::new(
        bounds.inner_left,
        header_top,
        text_right.max(bounds.inner_left),
        header_top + GROUP_HEADER_HEIGHT,
    );
    fonts.draw_text(
        canvas,
        &label,
        bounds.inner_left,
        header_top + GROUP_HEADER_HEIGHT * 0.72,
        TextStyle::new(WriterFontFamily::Gothic, 32.0, 2, 0x00),
        Some(clip),
    );
    let div_y = header_top + GROUP_HEADER_HEIGHT;
    canvas.draw_hline(bounds.inner_left, bounds.inner_right, div_y, 1.0, 0x00);
    (prev_btn, next_btn, div_y + 6.0)
}

fn build_thesaurus_note_lines(
    fonts: &mut SwashFontEngine,
    selected_cand: Option<&LexiconCandidateView<'_>>,
    usage_notes: &str,
    max_width: f32,
) -> Vec<VisualLine> {
    let mut lines = Vec::new();
    if let Some(cand) = selected_cand {
        if cand.badge == LexiconCandidateBadge::Synonym && !cand.note.trim().is_empty() {
            let text = format!("{}{}", loc::LEXICON_USAGE_PREFIX, cand.note.trim());
            for wrapped in wrap_text_lines(fonts, &text, max_width, BODY_FONT_SIZE, 0) {
                lines.push(if wrapped.is_empty() {
                    VisualLine::Blank
                } else {
                    VisualLine::Body(wrapped)
                });
            }
        }
    }
    let trimmed_notes = usage_notes.trim();
    if !trimmed_notes.is_empty() {
        if !lines.is_empty() {
            lines.push(VisualLine::Divider);
        }
        for wrapped in wrap_text_lines(fonts, trimmed_notes, max_width, BODY_FONT_SIZE, 0) {
            lines.push(if wrapped.is_empty() {
                VisualLine::Blank
            } else {
                VisualLine::Body(wrapped)
            });
        }
    }
    lines
}

pub(super) fn render_thesaurus_tab(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: &BodyBounds,
    view: &LexiconOverlayView<'_>,
) -> BodyRenderResult {
    let Some(group) = view.active_group else {
        if !view.candidates.is_empty() {
            let rows =
                render_candidate_list(canvas, fonts, bounds, view.candidates, view.selected_index);
            return BodyRenderResult {
                prev_group_btn: None,
                next_group_btn: None,
                candidate_rows: rows,
                scroll_offset: 0,
                scroll_page_lines: 0,
                scroll_total_lines: 0,
            };
        }
        let msg = if view.dict_entry_count == 0 {
            loc::LEXICON_NOT_FOUND
        } else {
            loc::LEXICON_NO_THESAURUS
        };
        fonts.draw_text(
            canvas,
            msg,
            bounds.inner_left,
            bounds.top + 46.0,
            TextStyle::new(WriterFontFamily::Gothic, 36.0, 0, 0x33),
            Some(bounds.clip()),
        );
        return BodyRenderResult::empty();
    };

    let (prev_group_btn, next_group_btn, content_top) =
        render_group_header(canvas, fonts, bounds, group);
    let selected_cand = view.candidates.get(
        view.selected_index
            .min(view.candidates.len().saturating_sub(1)),
    );
    let note_lines =
        build_thesaurus_note_lines(fonts, selected_cand, group.usage_notes, bounds.width());

    let rem_h = (bounds.bottom - content_top).max(0.0);
    let (cand_rows, notes_top) = if view.candidates.is_empty() {
        (Vec::new(), content_top)
    } else if note_lines.is_empty() {
        let cand_bounds = BodyBounds {
            inner_left: bounds.inner_left,
            inner_right: bounds.inner_right,
            top: content_top,
            bottom: bounds.bottom,
        };
        let rows = render_candidate_list(
            canvas,
            fonts,
            &cand_bounds,
            view.candidates,
            view.selected_index,
        );
        (rows, bounds.bottom)
    } else {
        let max_rows = (view.candidates.len().min(4) as f32) * CANDIDATE_ROW_STRIDE;
        let min_notes_h = (LINE_HEIGHT * 2.0).min(rem_h * 0.40);
        let cand_h = (rem_h * 0.48)
            .max(CANDIDATE_ROW_STRIDE)
            .min(max_rows)
            .min((rem_h - min_notes_h).max(CANDIDATE_ROW_HEIGHT));
        let cand_bounds = BodyBounds {
            inner_left: bounds.inner_left,
            inner_right: bounds.inner_right,
            top: content_top,
            bottom: content_top + cand_h,
        };
        let rows = render_candidate_list(
            canvas,
            fonts,
            &cand_bounds,
            view.candidates,
            view.selected_index,
        );
        let div_y = cand_bounds.bottom + 4.0;
        canvas.draw_hline(bounds.inner_left, bounds.inner_right, div_y, 1.0, 0x00);
        (rows, div_y + 6.0)
    };

    let (scroll_offset, scroll_page_lines, scroll_total_lines) =
        if !note_lines.is_empty() && notes_top + LINE_HEIGHT <= bounds.bottom {
            let note_bounds = BodyBounds {
                inner_left: bounds.inner_left,
                inner_right: bounds.inner_right,
                top: notes_top,
                bottom: bounds.bottom,
            };
            draw_visual_lines(
                canvas,
                fonts,
                &note_bounds,
                &note_lines,
                view.notes_scroll_line,
            )
        } else {
            (0, 0, 0)
        };

    BodyRenderResult {
        prev_group_btn,
        next_group_btn,
        candidate_rows: cand_rows,
        scroll_offset,
        scroll_page_lines,
        scroll_total_lines,
    }
}
