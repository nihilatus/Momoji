use super::MenuTab;
use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};

pub struct MenuLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub header_div_y: f32,
    pub tab_btns: Vec<(MenuTab, RectF)>,
    pub tab_div_y: f32,
    pub body_top: f32,
    pub body_bottom: f32,
    pub bottom_div_y: f32,
    pub refresh_btn: RectF,
    pub exit_btn: RectF,
}

impl MenuLayout {
    pub(super) fn body_bounds(&self) -> (f32, f32, f32) {
        (self.card.left + 24.0, self.card.right - 24.0, self.body_top)
    }

    pub(super) fn pagination_rects(&self) -> (RectF, RectF) {
        let (left, right, _) = self.body_bounds();
        pair_row_rects(left, right, self.body_bottom - 52.0, 48.0)
    }
}

pub fn compute_menu_layout(logical_w: usize, logical_h: usize) -> MenuLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 48.0).min(880.0);
    let card_h = (h - 48.0).min(940.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let close_btn = RectF::new(
        card.right - 84.0,
        card.top + 12.0,
        card.right - 16.0,
        card.top + 64.0,
    );
    let header_div_y = card.top + 74.0;

    let tab_top = header_div_y + 12.0;
    let tab_h = 56.0;
    let tab_gap = 10.0;
    let inner_left = card.left + 20.0;
    let inner_right = card.right - 20.0;
    let tab_count = MenuTab::ALL.len() as f32;
    let tab_w = ((inner_right - inner_left) - tab_gap * (tab_count - 1.0)) / tab_count;
    let tab_btns: Vec<(MenuTab, RectF)> = MenuTab::ALL
        .iter()
        .enumerate()
        .map(|(i, &tab)| {
            let x0 = inner_left + (i as f32) * (tab_w + tab_gap);
            (tab, RectF::new(x0, tab_top, x0 + tab_w, tab_top + tab_h))
        })
        .collect();

    let tab_div_y = tab_top + tab_h + 12.0;
    let bottom_div_y = card.bottom - 88.0;
    let btn_top = bottom_div_y + 14.0;
    let btn_bot = card.bottom - 16.0;
    let half_w = (inner_right - inner_left - 16.0) * 0.5;
    let refresh_btn = RectF::new(inner_left, btn_top, inner_left + half_w, btn_bot);
    let exit_btn = RectF::new(inner_left + half_w + 16.0, btn_top, inner_right, btn_bot);

    MenuLayout {
        card,
        close_btn,
        header_div_y,
        tab_btns,
        tab_div_y,
        body_top: tab_div_y + 16.0,
        body_bottom: bottom_div_y - 12.0,
        bottom_div_y,
        refresh_btn,
        exit_btn,
    }
}

pub(super) fn draw_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    selected: bool,
    font_size: f32,
) {
    if selected {
        canvas.fill_rect(rect, 0x00);
    } else {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
    }
    fonts.draw_text_centered(
        canvas,
        label,
        rect,
        TextStyle::new(
            WriterFontFamily::Gothic,
            font_size,
            if selected { 2 } else { 0 },
            if selected { 0xFF } else { 0x00 },
        ),
    );
}

pub(super) fn draw_bar(canvas: &mut GrayCanvas, rect: RectF, ratio: f32) {
    canvas.fill_rect(rect, 0xFF);
    canvas.stroke_rect(rect, 2.0, 0x00);
    let fill_w = (rect.width() - 8.0) * ratio.clamp(0.0, 1.0);
    if fill_w > 1.0 {
        canvas.fill_rect(
            RectF::new(
                rect.left + 4.0,
                rect.top + 4.0,
                rect.left + 4.0 + fill_w,
                rect.bottom - 4.0,
            ),
            0x00,
        );
    }
}

pub(super) fn slider_row_rects(
    left: f32,
    right: f32,
    y: f32,
    h: f32,
) -> (RectF, RectF, RectF, RectF) {
    let reset = RectF::new(left, y, left + 96.0, y + h);
    let minus = RectF::new(reset.right + 10.0, y, reset.right + 80.0, y + h);
    let plus = RectF::new(right - 70.0, y, right, y + h);
    let bar = RectF::new(minus.right + 10.0, y + 6.0, plus.left - 10.0, y + h - 6.0);
    (reset, minus, bar, plus)
}

pub(super) fn pair_row_rects(left: f32, right: f32, y: f32, h: f32) -> (RectF, RectF) {
    let w = (right - left - 14.0) * 0.5;
    (
        RectF::new(left, y, left + w, y + h),
        RectF::new(left + w + 14.0, y, right, y + h),
    )
}
