use super::{
    LexiconCandidateRowLayout, LexiconEntryView, LexiconOverlayLayout, LexiconOverlayView,
    LexiconTab,
};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, truncate_to_width, wrap_text_lines, ButtonSpec};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;

const HEADER_HEIGHT: f32 = 64.0;
const TAB_BAR_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 44.0;
const CARD_PAD_X: f32 = 24.0;
pub(super) const BODY_FONT_SIZE: f32 = 48.0;
const HEADING_FONT_SIZE: f32 = 48.0;
pub(super) const LINE_HEIGHT: f32 = 62.0;
pub(super) const SMALL_BTN_W: f32 = 40.0;
pub(super) const SMALL_BTN_H: f32 = 30.0;

pub(super) enum VisualLine {
    Heading(String),
    Body(String),
    Divider,
    Blank,
}

pub(super) struct BodyRenderResult {
    pub(super) prev_group_btn: Option<RectF>,
    pub(super) next_group_btn: Option<RectF>,
    pub(super) candidate_rows: Vec<LexiconCandidateRowLayout>,
    pub(super) scroll_offset: usize,
    pub(super) scroll_page_lines: usize,
    pub(super) scroll_total_lines: usize,
}

impl BodyRenderResult {
    pub(super) fn empty() -> Self {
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

pub(super) struct BodyBounds {
    pub(super) inner_left: f32,
    pub(super) inner_right: f32,
    pub(super) top: f32,
    pub(super) bottom: f32,
}

impl BodyBounds {
    pub(super) fn width(&self) -> f32 {
        (self.inner_right - self.inner_left).max(40.0)
    }

    pub(super) fn clip(&self) -> RectF {
        RectF::new(self.inner_left, self.top, self.inner_right, self.bottom)
    }
}

fn compute_card_rect(logical_w: usize, logical_h: usize) -> RectF {
    let avail_w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(240.0);
    let margin_x = if avail_w >= 900.0 { 40.0 } else { 16.0 };
    let card_w = (avail_w - margin_x * 2.0).clamp(260.0, 1240.0).min(avail_w);
    let card_h = (avail_h * 0.96)
        .clamp(280.0, (avail_h - 16.0).max(260.0))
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
    view: &LexiconOverlayView<'_>,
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
    let title_size = 34.0f32;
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
    let tab_h = 34.0f32;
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
            20.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            thesaurus_tab_btn,
            &thes_label,
            view.active_tab == LexiconTab::Thesaurus,
            20.0,
        ),
    );
    let tab_div_y = card.top + HEADER_HEIGHT + TAB_BAR_HEIGHT;
    canvas.draw_hline(card.left + 10.0, card.right - 10.0, tab_div_y, 1.5, 0x00);
    (dict_tab_btn, thesaurus_tab_btn, tab_div_y)
}

pub(super) fn draw_visual_lines(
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
                    y + LINE_HEIGHT * 0.78,
                    TextStyle::new(WriterFontFamily::Gothic, HEADING_FONT_SIZE, 2, 0x00),
                    Some(clip),
                );
            }
            VisualLine::Body(text) => {
                fonts.draw_text(
                    canvas,
                    text,
                    bounds.inner_left,
                    y + LINE_HEIGHT * 0.78,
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
            bounds.top + 46.0,
            TextStyle::new(WriterFontFamily::Gothic, 36.0, 0, 0x33),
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
    let hint = truncate_to_width(fonts, hint_raw, hint_max_w, 18.0, 0);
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
        TextStyle::new(WriterFontFamily::Gothic, 18.0, 0, 0x33),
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
        LexiconTab::Thesaurus => {
            super::thesaurus::render_thesaurus_tab(canvas, fonts, &body_bounds, view)
        }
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
