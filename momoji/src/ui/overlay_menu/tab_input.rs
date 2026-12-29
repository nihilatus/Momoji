use super::layout::{pair_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{
    PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode, WriterFontFamily,
};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

const ROW_STRIDE: f32 = 102.0;

pub(super) fn render(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &MenuLayout,
    state: &OverlayMenuState,
) {
    let (left, right, top) = layout.body_bounds();
    let rows = [
        (
            loc::MENU_IME_MODE_TITLE,
            loc::MENU_IME_MODE_NATIVE,
            loc::MENU_IME_MODE_DIRECT,
            state.ime.native_mode,
        ),
        (
            loc::MENU_KB_LAYOUT_TITLE,
            loc::physical_keyboard_layout_label(PhysicalKeyboardLayout::Us),
            loc::physical_keyboard_layout_label(PhysicalKeyboardLayout::Jis),
            state.ime.keyboard_layout == PhysicalKeyboardLayout::Us,
        ),
        (
            loc::MENU_SPACE_WIDTH_TITLE,
            loc::space_width_mode_label(SpaceWidthMode::GenkoFullWidth),
            loc::space_width_mode_label(SpaceWidthMode::MarkdownHalfWidth),
            state.ime.space_width_mode == SpaceWidthMode::GenkoFullWidth,
        ),
        (
            loc::MENU_VERTICAL_ARROW_TITLE,
            loc::vertical_ime_arrow_mode_label(VerticalImeArrowMode::StandardIme),
            loc::vertical_ime_arrow_mode_label(VerticalImeArrowMode::VisualDirection),
            state.ime.vertical_arrow_mode == VerticalImeArrowMode::StandardIme,
        ),
        (
            loc::MENU_DRAFT_MODE_TITLE,
            loc::MENU_DRAFT_MODE_NORMAL,
            loc::MENU_DRAFT_MODE_FOCUS,
            !state.draft_focus_mode,
        ),
        (
            loc::MENU_AUTO_RUBY_TITLE,
            loc::MENU_TOGGLE_OFF,
            loc::MENU_TOGGLE_ON,
            !state.auto_ruby_mode,
        ),
    ];

    let row_count = if state.ruby_features_enabled { 6 } else { 5 };
    for (i, &(title, left_lbl, right_lbl, left_sel)) in rows.iter().take(row_count).enumerate() {
        let ry = top + (i as f32) * ROW_STRIDE;
        fonts.draw_text(
            canvas,
            title,
            left,
            ry + 22.0,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 1, 0x00),
            None,
        );
        let (lbtn, rbtn) = pair_row_rects(left, right, ry + 32.0, 54.0);
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(lbtn, left_lbl, left_sel, 22.0),
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(rbtn, right_lbl, !left_sel, 22.0),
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
    let row_count = if state.ruby_features_enabled { 6 } else { 5 };

    for i in 0..row_count {
        let ry = top + (i as f32) * ROW_STRIDE;
        let (lbtn, rbtn) = pair_row_rects(left, right, ry + 32.0, 54.0);
        if lbtn.contains(x, y) {
            return match i {
                0 => MenuTouchAction::SetNativeImeMode(true),
                1 => MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Us),
                2 => MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::GenkoFullWidth),
                3 => MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::StandardIme),
                4 => MenuTouchAction::SetDraftFocusMode(false),
                _ => MenuTouchAction::SetAutoRubyMode(false),
            };
        }
        if rbtn.contains(x, y) {
            return match i {
                0 => MenuTouchAction::SetNativeImeMode(false),
                1 => MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
                2 => MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
                3 => MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
                4 => MenuTouchAction::SetDraftFocusMode(true),
                _ => MenuTouchAction::SetAutoRubyMode(true),
            };
        }
    }

    MenuTouchAction::None
}
