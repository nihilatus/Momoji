use super::layout::{draw_bar, slider_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{
    RectF, WriterFontFamily, FONT_SIZE_DEFAULT_PX, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX,
    FONT_SIZE_STEP_PX, FONT_WEIGHT_DEFAULT, FONT_WEIGHT_MAX, FONT_WEIGHT_MIN,
};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

const SIZE_ROW_OFFSET: f32 = 170.0;
const WEIGHT_ROW_OFFSET: f32 = 286.0;
const FAMILY_ROW_OFFSET: f32 = 402.0;

fn family_rect(left: f32, right: f32, y4: f32, idx: usize) -> RectF {
    let fw = (right - left - 24.0) / 3.0;
    let x0 = left + (idx as f32) * (fw + 12.0);
    RectF::new(x0, y4 + 36.0, x0 + fw, y4 + 98.0)
}

pub(super) fn render(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &MenuLayout,
    state: &OverlayMenuState,
) {
    let (left, right, top) = layout.body_bounds();

    fonts.draw_text(
        canvas,
        loc::MENU_PREVIEW_TITLE,
        left,
        top + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let preview_box = RectF::new(left, top + 34.0, right, top + 150.0);
    canvas.fill_rect(preview_box, 0xFF);
    canvas.stroke_rect(preview_box, 2.0, 0x00);
    fonts.draw_text_centered(
        canvas,
        loc::MENU_PREVIEW_SAMPLE,
        preview_box,
        TextStyle::new(
            state.font_family,
            (state.font_size_px as f32).min(54.0),
            state.font_weight,
            0x00,
        ),
    );

    let y2 = top + SIZE_ROW_OFFSET;
    let s_label = loc::format_menu_font_size(state.font_size_px);
    fonts.draw_text(
        canvas,
        &s_label,
        left,
        y2 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let (s_rst, s_m, s_bar, s_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            s_rst,
            loc::MENU_LABEL_STANDARD,
            state.font_size_px == FONT_SIZE_DEFAULT_PX,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(s_m, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    let s_ratio = (state.font_size_px - FONT_SIZE_MIN_PX) as f32
        / (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32;
    draw_bar(canvas, s_bar, s_ratio);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(s_p, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let y3 = top + WEIGHT_ROW_OFFSET;
    let w_label = loc::format_menu_font_weight(&loc::font_weight_label(state.font_weight));
    fonts.draw_text(
        canvas,
        &w_label,
        left,
        y3 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y3 + 36.0, 56.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            w_rst,
            loc::MENU_LABEL_STANDARD,
            state.font_weight == FONT_WEIGHT_DEFAULT,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(w_m, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    let w_ratio =
        (state.font_weight - FONT_WEIGHT_MIN) as f32 / (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32;
    draw_bar(canvas, w_bar, w_ratio);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(w_p, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let y4 = top + FAMILY_ROW_OFFSET;
    fonts.draw_text(
        canvas,
        loc::MENU_FONT_FAMILY_TITLE,
        left,
        y4 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    for (i, fam) in WriterFontFamily::ALL.iter().enumerate() {
        let r = family_rect(left, right, y4, i);
        let selected = state.font_family == *fam;
        if selected {
            canvas.fill_rect(r, 0x00);
        } else {
            canvas.fill_rect(r, 0xFF);
            canvas.stroke_rect(r, 2.0, 0x00);
        }
        fonts.draw_text_centered(
            canvas,
            loc::writer_font_family_label(*fam),
            r,
            TextStyle::new(
                *fam,
                26.0,
                if selected { 2 } else { 0 },
                if selected { 0xFF } else { 0x00 },
            ),
        );
    }
}

pub(super) fn hit_test(
    layout: &MenuLayout,
    state: &OverlayMenuState,
    x: f32,
    y: f32,
) -> MenuTouchAction {
    let (left, right, top) = layout.body_bounds();

    let y2 = top + SIZE_ROW_OFFSET;
    let (s_rst, s_m, s_bar, s_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
    if s_rst.contains(x, y) {
        return MenuTouchAction::SetFontSize(FONT_SIZE_DEFAULT_PX);
    }
    if s_m.contains(x, y) {
        return MenuTouchAction::SetFontSize(
            state
                .font_size_px
                .saturating_sub(FONT_SIZE_STEP_PX)
                .max(FONT_SIZE_MIN_PX),
        );
    }
    if s_p.contains(x, y) {
        return MenuTouchAction::SetFontSize(
            (state.font_size_px + FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX),
        );
    }
    if s_bar.contains(x, y) {
        let ratio = ((x - s_bar.left) / s_bar.width().max(1.0)).clamp(0.0, 1.0);
        let steps = ((ratio * (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32)
            / FONT_SIZE_STEP_PX as f32)
            .round() as u16;
        return MenuTouchAction::SetFontSize(
            (FONT_SIZE_MIN_PX + steps * FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX),
        );
    }

    let y3 = top + WEIGHT_ROW_OFFSET;
    let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y3 + 36.0, 56.0);
    if w_rst.contains(x, y) {
        return MenuTouchAction::SetFontWeight(FONT_WEIGHT_DEFAULT);
    }
    if w_m.contains(x, y) {
        return MenuTouchAction::SetFontWeight((state.font_weight - 1).max(FONT_WEIGHT_MIN));
    }
    if w_p.contains(x, y) {
        return MenuTouchAction::SetFontWeight((state.font_weight + 1).min(FONT_WEIGHT_MAX));
    }
    if w_bar.contains(x, y) {
        let ratio = ((x - w_bar.left) / w_bar.width().max(1.0)).clamp(0.0, 1.0);
        let idx = (ratio * (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32).round() as i8;
        return MenuTouchAction::SetFontWeight(
            (FONT_WEIGHT_MIN + idx).clamp(FONT_WEIGHT_MIN, FONT_WEIGHT_MAX),
        );
    }

    let y4 = top + FAMILY_ROW_OFFSET;
    for (i, fam) in WriterFontFamily::ALL.iter().enumerate() {
        if family_rect(left, right, y4, i).contains(x, y) {
            return MenuTouchAction::SetFontFamily(*fam);
        }
    }

    MenuTouchAction::None
}
