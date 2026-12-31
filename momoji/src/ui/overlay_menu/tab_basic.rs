use super::layout::{
    draw_bar, pair_row_rects, slider_row_rects, MenuLayout, SliderHit, SliderRowRects,
};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{RectF, ScreenOrientation, WriterFontFamily, WritingDirection};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

const WARMTH_ROW_OFFSET: f32 = 116.0;
const DIRECTION_ROW_OFFSET: f32 = 232.0;
const ORIENTATION_ROW_OFFSET: f32 = 350.0;
const LABEL_BASELINE_OFFSET: f32 = 24.0;
const CONTROL_TOP_OFFSET: f32 = 36.0;
const SLIDER_HEIGHT: f32 = 56.0;
const DIRECTION_BTN_HEIGHT: f32 = 58.0;
const ORIENTATION_BTN_HEIGHT: f32 = 58.0;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BasicTabLayout {
    pub label_x: f32,
    pub brightness_label_y: f32,
    pub brightness: SliderRowRects,
    pub warmth_label_y: f32,
    pub warmth: SliderRowRects,
    pub direction_label_y: f32,
    pub vertical_btn: RectF,
    pub horizontal_btn: RectF,
    pub orientation_label_y: f32,
    pub orientation_btns: [(ScreenOrientation, RectF); 4],
}

fn orientation_rect(left: f32, right: f32, y4: f32, idx: usize) -> RectF {
    let ow = (right - left - 30.0) / 4.0;
    let x0 = left + (idx as f32) * (ow + 10.0);
    RectF::new(
        x0,
        y4 + CONTROL_TOP_OFFSET,
        x0 + ow,
        y4 + CONTROL_TOP_OFFSET + ORIENTATION_BTN_HEIGHT,
    )
}

pub(super) fn compute_layout(layout: &MenuLayout) -> BasicTabLayout {
    let (left, right, top) = layout.body_bounds();
    let y2 = top + WARMTH_ROW_OFFSET;
    let y3 = top + DIRECTION_ROW_OFFSET;
    let y4 = top + ORIENTATION_ROW_OFFSET;
    let (vertical_btn, horizontal_btn) =
        pair_row_rects(left, right, y3 + CONTROL_TOP_OFFSET, DIRECTION_BTN_HEIGHT);
    let orientation_btns = std::array::from_fn(|i| {
        let orient = ScreenOrientation::ALL[i];
        (orient, orientation_rect(left, right, y4, i))
    });
    BasicTabLayout {
        label_x: left,
        brightness_label_y: top + LABEL_BASELINE_OFFSET,
        brightness: slider_row_rects(left, right, top + CONTROL_TOP_OFFSET, SLIDER_HEIGHT),
        warmth_label_y: y2 + LABEL_BASELINE_OFFSET,
        warmth: slider_row_rects(left, right, y2 + CONTROL_TOP_OFFSET, SLIDER_HEIGHT),
        direction_label_y: y3 + LABEL_BASELINE_OFFSET,
        vertical_btn,
        horizontal_btn,
        orientation_label_y: y4 + LABEL_BASELINE_OFFSET,
        orientation_btns,
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
fn apply_percent_slider(row: SliderRowRects, current: u8, x: f32, y: f32) -> Option<u8> {
    match row.hit_test(x, y)? {
        SliderHit::Reset => Some(0),
        SliderHit::Minus => Some(current.saturating_sub(10)),
        SliderHit::Plus => Some((current + 10).min(100)),
        SliderHit::Bar(ratio) => Some(((ratio * 100.0).round() as u8).min(100)),
    }
}

impl BasicTabLayout {
    pub(super) fn hit_test(&self, state: &OverlayMenuState, x: f32, y: f32) -> MenuTouchAction {
        if let Some(pct) = apply_percent_slider(self.brightness, state.brightness, x, y) {
            return MenuTouchAction::SetBrightness(pct);
        }
        if let Some(pct) = apply_percent_slider(self.warmth, state.warmth, x, y) {
            return MenuTouchAction::SetWarmth(pct);
        }
        if self.vertical_btn.contains(x, y) {
            return MenuTouchAction::SetDirection(WritingDirection::VerticalRl);
        }
        if self.horizontal_btn.contains(x, y) {
            return MenuTouchAction::SetDirection(WritingDirection::Horizontal);
        }
        for &(orient, rect) in &self.orientation_btns {
            if rect.contains(x, y) {
                return MenuTouchAction::SetOrientation(orient);
            }
        }
        MenuTouchAction::None
    }
}

pub(super) fn render_from_layout(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    tab: &BasicTabLayout,
    state: &OverlayMenuState,
) {
    let b_label = loc::format_menu_brightness(state.brightness, state.has_brightness);
    fonts.draw_text(
        canvas,
        &b_label,
        tab.label_x,
        tab.brightness_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.brightness.reset,
            loc::MENU_LABEL_LIGHT_OFF,
            state.brightness == 0,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.brightness.minus, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    draw_bar(canvas, tab.brightness.bar, state.brightness as f32 / 100.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.brightness.plus, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let w_label = loc::format_menu_warmth(state.warmth, state.has_warmth);
    fonts.draw_text(
        canvas,
        &w_label,
        tab.label_x,
        tab.warmth_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.warmth.reset,
            loc::MENU_LABEL_STANDARD,
            state.warmth == 0,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.warmth.minus, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    draw_bar(canvas, tab.warmth.bar, state.warmth as f32 / 100.0);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.warmth.plus, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    fonts.draw_text(
        canvas,
        loc::MENU_DIRECTION_TITLE,
        tab.label_x,
        tab.direction_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.vertical_btn,
            loc::MENU_DIRECTION_VERTICAL,
            state.direction == WritingDirection::VerticalRl,
            24.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.horizontal_btn,
            loc::MENU_DIRECTION_HORIZONTAL,
            state.direction == WritingDirection::Horizontal,
            24.0,
        ),
    );

    fonts.draw_text(
        canvas,
        loc::MENU_ORIENTATION_TITLE,
        tab.label_x,
        tab.orientation_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    for &(orient, rect) in &tab.orientation_btns {
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(
                rect,
                loc::screen_orientation_label(orient),
                state.orientation == orient,
                22.0,
            ),
        );
    }
}
