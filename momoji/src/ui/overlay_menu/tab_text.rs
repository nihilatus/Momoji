use super::layout::{draw_bar, slider_row_rects, MenuLayout, SliderHit, SliderRowRects};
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
const LABEL_BASELINE_OFFSET: f32 = 24.0;
const PREVIEW_TOP_OFFSET: f32 = 34.0;
const PREVIEW_HEIGHT: f32 = 116.0;
const CONTROL_TOP_OFFSET: f32 = 36.0;
const SLIDER_HEIGHT: f32 = 56.0;
const FAMILY_BTN_HEIGHT: f32 = 62.0;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TextTabLayout {
    pub label_x: f32,
    pub preview_label_y: f32,
    pub preview_box: RectF,
    pub size_label_y: f32,
    pub size: SliderRowRects,
    pub weight_label_y: f32,
    pub weight: SliderRowRects,
    pub family_label_y: f32,
    pub family_btns: [(WriterFontFamily, RectF); 3],
}

fn family_rect(left: f32, right: f32, y4: f32, idx: usize) -> RectF {
    let fw = (right - left - 24.0) / 3.0;
    let x0 = left + (idx as f32) * (fw + 12.0);
    RectF::new(
        x0,
        y4 + CONTROL_TOP_OFFSET,
        x0 + fw,
        y4 + CONTROL_TOP_OFFSET + FAMILY_BTN_HEIGHT,
    )
}

pub(super) fn compute_layout(layout: &MenuLayout) -> TextTabLayout {
    let (left, right, top) = layout.body_bounds();
    let y2 = top + SIZE_ROW_OFFSET;
    let y3 = top + WEIGHT_ROW_OFFSET;
    let y4 = top + FAMILY_ROW_OFFSET;
    let family_btns = std::array::from_fn(|i| {
        let fam = WriterFontFamily::ALL[i];
        (fam, family_rect(left, right, y4, i))
    });
    TextTabLayout {
        label_x: left,
        preview_label_y: top + LABEL_BASELINE_OFFSET,
        preview_box: RectF::new(
            left,
            top + PREVIEW_TOP_OFFSET,
            right,
            top + PREVIEW_TOP_OFFSET + PREVIEW_HEIGHT,
        ),
        size_label_y: y2 + LABEL_BASELINE_OFFSET,
        size: slider_row_rects(left, right, y2 + CONTROL_TOP_OFFSET, SLIDER_HEIGHT),
        weight_label_y: y3 + LABEL_BASELINE_OFFSET,
        weight: slider_row_rects(left, right, y3 + CONTROL_TOP_OFFSET, SLIDER_HEIGHT),
        family_label_y: y4 + LABEL_BASELINE_OFFSET,
        family_btns,
    }
}

impl TextTabLayout {
    #[deny(clippy::wildcard_enum_match_arm)]
    pub(super) fn hit_test(&self, state: &OverlayMenuState, x: f32, y: f32) -> MenuTouchAction {
        if let Some(hit) = self.size.hit_test(x, y) {
            return MenuTouchAction::SetFontSize(match hit {
                SliderHit::Reset => FONT_SIZE_DEFAULT_PX,
                SliderHit::Minus => state
                    .font_size_px
                    .saturating_sub(FONT_SIZE_STEP_PX)
                    .max(FONT_SIZE_MIN_PX),
                SliderHit::Plus => (state.font_size_px + FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX),
                SliderHit::Bar(ratio) => {
                    let steps = ((ratio * (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32)
                        / FONT_SIZE_STEP_PX as f32)
                        .round() as u16;
                    (FONT_SIZE_MIN_PX + steps * FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX)
                }
            });
        }

        if let Some(hit) = self.weight.hit_test(x, y) {
            return MenuTouchAction::SetFontWeight(match hit {
                SliderHit::Reset => FONT_WEIGHT_DEFAULT,
                SliderHit::Minus => (state.font_weight - 1).max(FONT_WEIGHT_MIN),
                SliderHit::Plus => (state.font_weight + 1).min(FONT_WEIGHT_MAX),
                SliderHit::Bar(ratio) => {
                    let idx = (ratio * (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32).round() as i8;
                    (FONT_WEIGHT_MIN + idx).clamp(FONT_WEIGHT_MIN, FONT_WEIGHT_MAX)
                }
            });
        }

        for &(fam, rect) in &self.family_btns {
            if rect.contains(x, y) {
                return MenuTouchAction::SetFontFamily(fam);
            }
        }

        MenuTouchAction::None
    }
}

pub(super) fn render_from_layout(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    tab: &TextTabLayout,
    state: &OverlayMenuState,
) {
    fonts.draw_text(
        canvas,
        loc::MENU_PREVIEW_TITLE,
        tab.label_x,
        tab.preview_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    canvas.fill_rect(tab.preview_box, 0xFF);
    canvas.stroke_rect(tab.preview_box, 2.0, 0x00);
    fonts.draw_text_centered(
        canvas,
        loc::MENU_PREVIEW_SAMPLE,
        tab.preview_box,
        TextStyle::new(
            state.font_family,
            (state.font_size_px as f32).min(54.0),
            state.font_weight,
            0x00,
        ),
    );

    let s_label = loc::format_menu_font_size(state.font_size_px);
    fonts.draw_text(
        canvas,
        &s_label,
        tab.label_x,
        tab.size_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.size.reset,
            loc::MENU_LABEL_STANDARD,
            state.font_size_px == FONT_SIZE_DEFAULT_PX,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.size.minus, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    let s_ratio = (state.font_size_px - FONT_SIZE_MIN_PX) as f32
        / (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32;
    draw_bar(canvas, tab.size.bar, s_ratio);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.size.plus, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    let w_label = loc::format_menu_font_weight(&loc::font_weight_label(state.font_weight));
    fonts.draw_text(
        canvas,
        &w_label,
        tab.label_x,
        tab.weight_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.weight.reset,
            loc::MENU_LABEL_STANDARD,
            state.font_weight == FONT_WEIGHT_DEFAULT,
            22.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.weight.minus, loc::MENU_SLIDER_MINUS, false, 26.0),
    );
    let w_ratio =
        (state.font_weight - FONT_WEIGHT_MIN) as f32 / (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32;
    draw_bar(canvas, tab.weight.bar, w_ratio);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.weight.plus, loc::MENU_SLIDER_PLUS, false, 26.0),
    );

    fonts.draw_text(
        canvas,
        loc::MENU_FONT_FAMILY_TITLE,
        tab.label_x,
        tab.family_label_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        None,
    );
    for &(fam, r) in &tab.family_btns {
        let selected = state.font_family == fam;
        if selected {
            canvas.fill_rect(r, 0x00);
        } else {
            canvas.fill_rect(r, 0xFF);
            canvas.stroke_rect(r, 2.0, 0x00);
        }
        fonts.draw_text_centered(
            canvas,
            loc::writer_font_family_label(fam),
            r,
            TextStyle::new(
                fam,
                26.0,
                if selected { 2 } else { 0 },
                if selected { 0xFF } else { 0x00 },
            ),
        );
    }
}
