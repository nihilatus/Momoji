use super::layout::{pair_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{
    PhysicalKeyboardLayout, RectF, SpaceWidthMode, VerticalImeArrowMode, WriterFontFamily,
};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

const ROW_STRIDE: f32 = 102.0;
const LABEL_BASELINE_OFFSET: f32 = 22.0;
const BTN_TOP_OFFSET: f32 = 32.0;
const BTN_HEIGHT: f32 = 54.0;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct InputRowLayout {
    pub title: &'static str,
    pub title_y: f32,
    pub left_btn: RectF,
    pub left_label: &'static str,
    pub left_selected: bool,
    pub left_action: MenuTouchAction,
    pub right_btn: RectF,
    pub right_label: &'static str,
    pub right_action: MenuTouchAction,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct InputTabLayout {
    pub label_x: f32,
    pub rows: Vec<InputRowLayout>,
}

pub(super) fn compute_layout(layout: &MenuLayout, state: &OverlayMenuState) -> InputTabLayout {
    let (left, right, top) = layout.body_bounds();
    let defs = [
        (
            loc::MENU_IME_MODE_TITLE,
            loc::MENU_IME_MODE_NATIVE,
            loc::MENU_IME_MODE_DIRECT,
            state.ime.native_mode,
            MenuTouchAction::SetNativeImeMode(true),
            MenuTouchAction::SetNativeImeMode(false),
        ),
        (
            loc::MENU_KB_LAYOUT_TITLE,
            loc::physical_keyboard_layout_label(PhysicalKeyboardLayout::Us),
            loc::physical_keyboard_layout_label(PhysicalKeyboardLayout::Jis),
            state.ime.keyboard_layout == PhysicalKeyboardLayout::Us,
            MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Us),
            MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
        ),
        (
            loc::MENU_SPACE_WIDTH_TITLE,
            loc::space_width_mode_label(SpaceWidthMode::GenkoFullWidth),
            loc::space_width_mode_label(SpaceWidthMode::MarkdownHalfWidth),
            state.ime.space_width_mode == SpaceWidthMode::GenkoFullWidth,
            MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::GenkoFullWidth),
            MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
        ),
        (
            loc::MENU_VERTICAL_ARROW_TITLE,
            loc::vertical_ime_arrow_mode_label(VerticalImeArrowMode::StandardIme),
            loc::vertical_ime_arrow_mode_label(VerticalImeArrowMode::VisualDirection),
            state.ime.vertical_arrow_mode == VerticalImeArrowMode::StandardIme,
            MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::StandardIme),
            MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
        ),
        (
            loc::MENU_DRAFT_MODE_TITLE,
            loc::MENU_DRAFT_MODE_NORMAL,
            loc::MENU_DRAFT_MODE_FOCUS,
            !state.draft_focus_mode,
            MenuTouchAction::SetDraftFocusMode(false),
            MenuTouchAction::SetDraftFocusMode(true),
        ),
        (
            loc::MENU_AUTO_RUBY_TITLE,
            loc::MENU_TOGGLE_OFF,
            loc::MENU_TOGGLE_ON,
            !state.auto_ruby_mode,
            MenuTouchAction::SetAutoRubyMode(false),
            MenuTouchAction::SetAutoRubyMode(true),
        ),
    ];

    let row_count = if state.ruby_features_enabled { 6 } else { 5 };
    let rows = defs
        .into_iter()
        .take(row_count)
        .enumerate()
        .map(
            |(i, (title, left_label, right_label, left_selected, left_action, right_action))| {
                let ry = top + (i as f32) * ROW_STRIDE;
                let (left_btn, right_btn) =
                    pair_row_rects(left, right, ry + BTN_TOP_OFFSET, BTN_HEIGHT);
                InputRowLayout {
                    title,
                    title_y: ry + LABEL_BASELINE_OFFSET,
                    left_btn,
                    left_label,
                    left_selected,
                    left_action,
                    right_btn,
                    right_label,
                    right_action,
                }
            },
        )
        .collect();

    InputTabLayout {
        label_x: left,
        rows,
    }
}

impl InputTabLayout {
    pub(super) fn hit_test(&self, x: f32, y: f32) -> MenuTouchAction {
        for row in &self.rows {
            if row.left_btn.contains(x, y) {
                return row.left_action.clone();
            }
            if row.right_btn.contains(x, y) {
                return row.right_action.clone();
            }
        }
        MenuTouchAction::None
    }
}

pub(super) fn render_from_layout(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    tab: &InputTabLayout,
) {
    for row in &tab.rows {
        fonts.draw_text(
            canvas,
            row.title,
            tab.label_x,
            row.title_y,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 1, 0x00),
            None,
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(row.left_btn, row.left_label, row.left_selected, 22.0),
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(row.right_btn, row.right_label, !row.left_selected, 22.0),
        );
    }
}
