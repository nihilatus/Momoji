use super::layout::{draw_bar, pair_row_rects, slider_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{RectF, ScreenOrientation, WriterFontFamily, WritingDirection};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

const WARMTH_ROW_OFFSET: f32 = 116.0;
const DIRECTION_ROW_OFFSET: f32 = 232.0;
const ORIENTATION_ROW_OFFSET: f32 = 350.0;

fn orientation_rect(left: f32, right: f32, y4: f32, idx: usize) -> RectF {
    let ow = (right - left - 30.0) / 4.0;
    let x0 = left + (idx as f32) * (ow + 10.0);
    RectF::new(x0, y4 + 36.0, x0 + ow, y4 + 94.0)
}

fn hit_test_percent_slider(
    left: f32,
    right: f32,
    y: f32,
    current: u8,
    tx: f32,
    ty: f32,
) -> Option<u8> {
    let (rst, minus, bar, plus) = slider_row_rects(left, right, y, 56.0);
    if rst.contains(tx, ty) {
        return Some(0);
    }
    if minus.contains(tx, ty) {
        return Some(current.saturating_sub(10));
    }
    if plus.contains(tx, ty) {
        return Some((current + 10).min(100));
    }
    if bar.contains(tx, ty) {
        let pct = (((tx - bar.left) / bar.width().max(1.0)) * 100.0).round() as u8;
        return Some(pct.min(100));
    }
    None
}

pub(super) fn render(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &MenuLayout,
    state: &OverlayMenuState,
) {
    let (left, right, top) = layout.body_bounds();

    let b_label = loc::format_menu_brightness(state.brightness, state.has_brightness);
    fonts.draw_text(
        canvas,
        &b_label,
        left,
        top + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let (b_off, b_m, b_bar, b_p) = slider_row_rects(left, right, top + 36.0, 56.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            b_off,
            loc::MENU_LABEL_LIGHT_OFF,
            state.brightness == 0,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(b_m, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    draw_bar(canvas, b_bar, state.brightness as f32 / 100.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(b_p, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let y2 = top + WARMTH_ROW_OFFSET;
    let w_label = loc::format_menu_warmth(state.warmth, state.has_warmth);
    fonts.draw_text(
        canvas,
        &w_label,
        left,
        y2 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(w_rst, loc::MENU_LABEL_STANDARD, state.warmth == 0, 22.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(w_m, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    draw_bar(canvas, w_bar, state.warmth as f32 / 100.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(w_p, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let y3 = top + DIRECTION_ROW_OFFSET;
    fonts.draw_text(
        canvas,
        loc::MENU_DIRECTION_TITLE,
        left,
        y3 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    let (v_btn, h_btn) = pair_row_rects(left, right, y3 + 36.0, 58.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            v_btn,
            loc::MENU_DIRECTION_VERTICAL,
            state.direction == WritingDirection::VerticalRl,
            24.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            h_btn,
            loc::MENU_DIRECTION_HORIZONTAL,
            state.direction == WritingDirection::Horizontal,
            24.0,
        ),
    );

    let y4 = top + ORIENTATION_ROW_OFFSET;
    fonts.draw_text(
        canvas,
        loc::MENU_ORIENTATION_TITLE,
        left,
        y4 + 24.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    for (i, orient) in ScreenOrientation::ALL.iter().enumerate() {
        let r = orientation_rect(left, right, y4, i);
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(
                r,
                loc::screen_orientation_label(*orient),
                state.orientation == *orient,
                22.0,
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

    if let Some(pct) = hit_test_percent_slider(left, right, top + 36.0, state.brightness, x, y) {
        return MenuTouchAction::SetBrightness(pct);
    }

    let y2 = top + WARMTH_ROW_OFFSET;
    if let Some(pct) = hit_test_percent_slider(left, right, y2 + 36.0, state.warmth, x, y) {
        return MenuTouchAction::SetWarmth(pct);
    }

    let y3 = top + DIRECTION_ROW_OFFSET;
    let (v_btn, h_btn) = pair_row_rects(left, right, y3 + 36.0, 58.0);
    if v_btn.contains(x, y) {
        return MenuTouchAction::SetDirection(WritingDirection::VerticalRl);
    }
    if h_btn.contains(x, y) {
        return MenuTouchAction::SetDirection(WritingDirection::Horizontal);
    }

    let y4 = top + ORIENTATION_ROW_OFFSET;
    for (i, orient) in ScreenOrientation::ALL.iter().enumerate() {
        if orientation_rect(left, right, y4, i).contains(x, y) {
            return MenuTouchAction::SetOrientation(*orient);
        }
    }

    MenuTouchAction::None
}
