use super::{
    LexiconCandidateBadge, LexiconCandidateRowLayout, LexiconCandidateView, LexiconEntryView,
    LexiconOverlayLayout, LexiconOverlayView, LexiconSynonymGroupView, LexiconTab,
};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, truncate_to_width, wrap_text_lines, ButtonSpec};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;

const HEADER_HEIGHT: f32 = 56.0;
const TAB_BAR_HEIGHT: f32 = 42.0;
const FOOTER_HEIGHT: f32 = 42.0;
const CARD_PAD_X: f32 = 22.0;
const GROUP_HEADER_HEIGHT: f32 = 38.0;
const CANDIDATE_ROW_HEIGHT: f32 = 40.0;
const CANDIDATE_ROW_STRIDE: f32 = 44.0;
const BODY_FONT_SIZE: f32 = 20.0;
const HEADING_FONT_SIZE: f32 = 21.0;
const LINE_HEIGHT: f32 = 28.0;
const SMALL_BTN_W: f32 = 38.0;
const SMALL_BTN_H: f32 = 28.0;

enum VisualLine {
    Heading(String),
    Body(String),
    Divider,
    Blank,
}

struct BodyRenderResult {
    prev_group_btn: Option<RectF>,
    next_group_btn: Option<RectF>,
    candidate_rows: Vec<LexiconCandidateRowLayout>,
    scroll_offset: usize,
    scroll_page_lines: usize,
    scroll_total_lines: usize,
}

impl BodyRenderResult {
    fn empty() -> Self {
        Self {
            prev_group_btn: None,
            next_group_btn: None,
            candidate_rows: Vec::new(),
            scroll_offset: 0,
            scroll_page_lines: 0,
            scroll_total_lines: 0,
        }
    }
}

struct BodyBounds {
    inner_left: f32,
    inner_right: f32,
    top: f32,
    bottom: f32,
}

impl BodyBounds {
    fn width(&self) -> f32 {
        (self.inner_right - self.inner_left).max(40.0)
    }

    fn clip(&self) -> RectF {
        RectF::new(self.inner_left, self.top, self.inner_right, self.bottom)
    }
}

fn compute_card_rect(logical_w: usize, logical_h: usize) -> RectF {
    let avail_w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(240.0);
    let margin_x = if avail_w >= 900.0 { 48.0 } else { 20.0 };
    let card_w = (avail_w - margin_x * 2.0).clamp(260.0, 960.0).min(avail_w);
    let card_h = (avail_h * 0.84)
        .clamp(280.0, (avail_h - 24.0).max(260.0))
        .min(980.0)
        .min(avail_h);
    let left = ((avail_w - card_w) * 0.5).max(0.0);
    let top = (avail_h - card_h - 12.0).max(8.0);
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
    view: &LexiconOverlayView<'_>,
) -> RectF {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let header_div_y = card.top + HEADER_HEIGHT;
    let close_w = 42.0f32;
    let close_h = 36.0f32;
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
    let baseline = card.top + HEADER_HEIGHT * 0.65;
    fonts.draw_text(
        canvas,
        esc_label,
        esc_x,
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, esc_size, 0, 0x44),
        Some(card),
    );

    let mut title_right = esc_x - 10.0;
    if view.read_only {
        let ro_label = loc::LEXICON_READ_ONLY_BADGE;
        let ro_size = 18.0f32;
        let ro_text_w = fonts.measure_text(ro_label, WriterFontFamily::Gothic, ro_size, 2);
        let ro_w = ro_text_w + 18.0;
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

    let raw_title = match view.query_reading.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reading) if reading != view.query_word => {
            loc::format_lexicon_title_with_reading(view.query_word, reading)
        }
        _ => view.query_word.to_string(),
    };
    let title_size = 25.0f32;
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
        baseline,
        TextStyle::new(WriterFontFamily::Gothic, title_size, 2, 0x00),
        Some(title_clip),
    );
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, header_div_y, 2.0, 0x00);
    close_btn
}

fn render_tab_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    view: &LexiconOverlayView<'_>,
) -> (RectF, RectF, f32) {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let tab_top = card.top + HEADER_HEIGHT + 5.0;
    let tab_h = 32.0f32;
    let gap = 10.0f32;
    let inner_w = (inner_right - inner_left - gap).max(80.0);
    let half_w = inner_w * 0.5;
    let dict_tab_btn = RectF::new(inner_left, tab_top, inner_left + half_w, tab_top + tab_h);
    let thesaurus_tab_btn = RectF::new(
        dict_tab_btn.right + gap,
        tab_top,
        inner_right,
        tab_top + tab_h,
    );

    let dict_label = if view.dict_entry_count > 1 {
        loc::format_lexicon_tab_with_count(loc::LEXICON_TAB_DICTIONARY, view.dict_entry_count)
    } else {
        loc::LEXICON_TAB_DICTIONARY.to_string()
    };
    let thes_label = loc::format_lexicon_tab_with_count(
        loc::LEXICON_TAB_THESAURUS,
        view.thesaurus_candidate_count,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            dict_tab_btn,
            &dict_label,
            view.active_tab == LexiconTab::Dictionary,
            19.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            thesaurus_tab_btn,
            &thes_label,
            view.active_tab == LexiconTab::Thesaurus,
            19.0,
        ),
    );
    let tab_div_y = card.top + HEADER_HEIGHT + TAB_BAR_HEIGHT;
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, tab_div_y, 1.5, 0x00);
    (dict_tab_btn, thesaurus_tab_btn, tab_div_y)
}

fn draw_visual_lines(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: &BodyBounds,
    lines: &[VisualLine],
    scroll_line: usize,
) -> (usize, usize, usize) {
    let total = lines.len();
    let page_lines = (((bounds.bottom - bounds.top) / LINE_HEIGHT).floor() as usize).max(1);
    let max_scroll = total.saturating_sub(page_lines);
    let offset = scroll_line.min(max_scroll);
    let end = (offset + page_lines).min(total);
    let clip = bounds.clip();

    for (slot, line) in lines[offset..end].iter().enumerate() {
        let y = bounds.top + slot as f32 * LINE_HEIGHT;
        match line {
            VisualLine::Heading(text) => {
                fonts.draw_text(
                    canvas,
                    text,
                    bounds.inner_left,
                    y + LINE_HEIGHT * 0.76,
                    TextStyle::new(WriterFontFamily::Gothic, HEADING_FONT_SIZE, 2, 0x00),
                    Some(clip),
                );
            }
            VisualLine::Body(text) => {
                fonts.draw_text(
                    canvas,
                    text,
                    bounds.inner_left,
                    y + LINE_HEIGHT * 0.76,
                    TextStyle::new(WriterFontFamily::Gothic, BODY_FONT_SIZE, 0, 0x00),
                    Some(clip),
                );
            }
            VisualLine::Divider => {
                canvas.draw_hline(
                    bounds.inner_left,
                    bounds.inner_right,
                    y + LINE_HEIGHT * 0.5,
                    1.0,
                    0x66,
                );
            }
            VisualLine::Blank => {}
        }
    }
    (offset, page_lines, total)
}

fn build_dictionary_lines(
    fonts: &mut SwashFontEngine,
    entries: &[LexiconEntryView<'_>],
    max_width: f32,
) -> Vec<VisualLine> {
    let mut lines = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            lines.push(VisualLine::Divider);
        }
        let reading = entry.reading.trim();
        if !reading.is_empty() {
            lines.push(VisualLine::Heading(loc::format_lexicon_entry_heading(
                reading,
            )));
        }
        let body = if !entry.definition.trim().is_empty() {
            entry.definition.trim()
        } else {
            entry.brief_note.trim()
        };
        if !body.is_empty() {
            for wrapped in wrap_text_lines(fonts, body, max_width, BODY_FONT_SIZE, 0) {
                if wrapped.is_empty() {
                    lines.push(VisualLine::Blank);
                } else {
                    lines.push(VisualLine::Body(wrapped));
                }
            }
        }
    }
    lines
}

fn render_dictionary_tab(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    bounds: &BodyBounds,
    view: &LexiconOverlayView<'_>,
) -> BodyRenderResult {
    if view.entries.is_empty() {
        let msg = if view.thesaurus_candidate_count == 0 {
            loc::LEXICON_NOT_FOUND
        } else {
            loc::LEXICON_NO_DEFINITIONS
        };
        fonts.draw_text(
            canvas,
            msg,
            bounds.inner_left,
            bounds.top + 28.0,
            TextStyle::new(WriterFontFamily::Gothic, 21.0, 0, 0x33),
            Some(bounds.clip()),
        );
        return BodyRenderResult::empty();
    }
    let lines = build_dictionary_lines(fonts, view.entries, bounds.width());
    let (scroll_offset, scroll_page_lines, scroll_total_lines) =
        draw_visual_lines(canvas, fonts, bounds, &lines, view.dict_scroll_line);
    BodyRenderResult {
        prev_group_btn: None,
        next_group_btn: None,
        candidate_rows: Vec::new(),
        scroll_offset,
        scroll_page_lines,
        scroll_total_lines,
    }
}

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
    let max_visible =
        (((bounds.bottom - bounds.top) / CANDIDATE_ROW_STRIDE).floor() as usize).max(1);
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
        if row_bottom - row_top < 16.0 {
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
        let label = truncate_to_width(fonts, &raw_label, row_rect.width() - 20.0, 20.0, weight);
        fonts.draw_text(
            canvas,
            &label,
            row_rect.left + 10.0,
            row_rect.center_y() + 20.0 * 0.34,
            TextStyle::new(WriterFontFamily::Gothic, 20.0, weight, fg),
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
        draw_button(canvas, fonts, ButtonSpec::new(prev, "◀", false, 16.0));
        draw_button(canvas, fonts, ButtonSpec::new(next, "▶", false, 16.0));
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
        19.0,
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
        header_top + GROUP_HEADER_HEIGHT * 0.66,
        TextStyle::new(WriterFontFamily::Gothic, 19.0, 2, 0x00),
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

fn render_thesaurus_tab(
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
            bounds.top + 28.0,
            TextStyle::new(WriterFontFamily::Gothic, 21.0, 0, 0x33),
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
        let max_rows = (view.candidates.len().min(5) as f32) * CANDIDATE_ROW_STRIDE;
        let min_notes_h = (LINE_HEIGHT * 3.0).min(rem_h * 0.48);
        let cand_h = (rem_h * 0.42)
            .max(CANDIDATE_ROW_STRIDE * 2.0)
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

fn render_footer(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    card: RectF,
    view: &LexiconOverlayView<'_>,
    body: &BodyRenderResult,
) -> (Option<RectF>, Option<RectF>) {
    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let footer_top = card.bottom - FOOTER_HEIGHT;
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, footer_top, 2.0, 0x00);

    let (prev_page_btn, next_page_btn, hint_right) =
        if body.scroll_page_lines > 0 && body.scroll_total_lines > body.scroll_page_lines {
            let step = body.scroll_page_lines.saturating_sub(1).max(1);
            let max_scroll = body
                .scroll_total_lines
                .saturating_sub(body.scroll_page_lines);
            let cur_page = (body.scroll_offset / step) + 1;
            let total_pages = max_scroll.div_ceil(step) + 1;
            let page_text = loc::format_lexicon_page_indicator(cur_page, total_pages);
            let page_w = fonts.measure_text(&page_text, WriterFontFamily::Gothic, 18.0, 0);
            let btn_top = footer_top + (FOOTER_HEIGHT - SMALL_BTN_H) * 0.5;
            let next = RectF::new(
                inner_right - SMALL_BTN_W,
                btn_top,
                inner_right,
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
            (Some(prev), Some(next), prev.left - 10.0)
        } else {
            (None, None, inner_right)
        };

    #[deny(clippy::wildcard_enum_match_arm)]
    let hint_raw = match view.active_tab {
        LexiconTab::Dictionary => loc::LEXICON_HINT_DICT,
        LexiconTab::Thesaurus if view.read_only => loc::LEXICON_HINT_THESAURUS_READ_ONLY,
        LexiconTab::Thesaurus => loc::LEXICON_HINT_THESAURUS_REPLACE,
    };
    let hint_max_w = (hint_right - inner_left).max(40.0);
    let hint = truncate_to_width(fonts, hint_raw, hint_max_w, 17.0, 0);
    let footer_clip = RectF::new(
        inner_left,
        footer_top + 2.0,
        hint_right.max(inner_left),
        card.bottom - 2.0,
    );
    fonts.draw_text(
        canvas,
        &hint,
        inner_left,
        footer_top + FOOTER_HEIGHT * 0.65,
        TextStyle::new(WriterFontFamily::Gothic, 17.0, 0, 0x33),
        Some(footer_clip),
    );
    (prev_page_btn, next_page_btn)
}

/// Renders the dual-tab dictionary / synonym / homophone lookup bottom sheet
/// into `canvas` and returns its exact hit-test geometry.
pub fn render_lexicon_overlay(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    view: &LexiconOverlayView<'_>,
) -> LexiconOverlayLayout {
    let card = compute_card_rect(canvas.width, canvas.height);
    canvas.fill_rect(card, 0xFF);
    canvas.stroke_rect(card, 4.0, 0x00);

    let close_btn = render_header(canvas, fonts, card, view);
    let (dict_tab_btn, thesaurus_tab_btn, tab_div_y) = render_tab_bar(canvas, fonts, card, view);
    let body_bounds = BodyBounds {
        inner_left: card.left + CARD_PAD_X,
        inner_right: card.right - CARD_PAD_X,
        top: tab_div_y + 8.0,
        bottom: card.bottom - FOOTER_HEIGHT - 8.0,
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    let body = match view.active_tab {
        LexiconTab::Dictionary => render_dictionary_tab(canvas, fonts, &body_bounds, view),
        LexiconTab::Thesaurus => render_thesaurus_tab(canvas, fonts, &body_bounds, view),
    };
    let (prev_page_btn, next_page_btn) = render_footer(canvas, fonts, card, view, &body);

    LexiconOverlayLayout {
        card,
        close_btn,
        dict_tab_btn,
        thesaurus_tab_btn,
        prev_group_btn: body.prev_group_btn,
        next_group_btn: body.next_group_btn,
        prev_page_btn,
        next_page_btn,
        candidate_rows: body.candidate_rows,
        scroll_page_lines: body.scroll_page_lines,
        scroll_total_lines: body.scroll_total_lines,
    }
}
