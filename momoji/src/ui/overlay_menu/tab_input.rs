use super::layout::{pair_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{
    PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode, WriterFontFamily,
};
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
            "内蔵IME 入力モード",
            "あ 日本語",
            "A 直接英数",
            state.ime.japanese_mode,
        ),
        (
            "物理キーボード配列",
            PhysicalKeyboardLayout::Us.jp_label(),
            PhysicalKeyboardLayout::Jis.jp_label(),
            state.ime.keyboard_layout == PhysicalKeyboardLayout::Us,
        ),
        (
            "未変換時の空白キー",
            SpaceWidthMode::GenkoFullWidth.jp_label(),
            SpaceWidthMode::MarkdownHalfWidth.jp_label(),
            state.ime.space_width_mode == SpaceWidthMode::GenkoFullWidth,
        ),
        (
            "縦書き変換中の矢印キー",
            VerticalImeArrowMode::StandardIme.jp_label(),
            VerticalImeArrowMode::VisualDirection.jp_label(),
            state.ime.vertical_arrow_mode == VerticalImeArrowMode::StandardIme,
        ),
        (
            "執筆モード (Ctrl+D)",
            "通常編集",
            "集中打稿",
            !state.draft_focus_mode,
        ),
        (
            "自動ルビ (Ctrl+Shift+J)",
            "OFF",
            "ON",
            !state.auto_ruby_mode,
        ),
    ];

    for (i, &(title, left_lbl, right_lbl, left_sel)) in rows.iter().enumerate() {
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

pub(super) fn hit_test(layout: &MenuLayout, x: f32, y: f32) -> MenuTouchAction {
    let (left, right, top) = layout.body_bounds();

    for i in 0..6 {
        let ry = top + (i as f32) * ROW_STRIDE;
        let (lbtn, rbtn) = pair_row_rects(left, right, ry + 32.0, 54.0);
        if lbtn.contains(x, y) {
            return match i {
                0 => MenuTouchAction::SetJapaneseMode(true),
                1 => MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Us),
                2 => MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::GenkoFullWidth),
                3 => MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::StandardIme),
                4 => MenuTouchAction::SetDraftFocusMode(false),
                _ => MenuTouchAction::SetAutoRubyMode(false),
            };
        }
        if rbtn.contains(x, y) {
            return match i {
                0 => MenuTouchAction::SetJapaneseMode(false),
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
