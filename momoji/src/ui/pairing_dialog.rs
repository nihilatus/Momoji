use crate::kernel::{PairingPrompt, PairingPromptKind, RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDialogAction {
    None,
    Confirm,
    Cancel,
}

const CARD_PAD_X: f32 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairingDialogLayout {
    pub card: RectF,
    pub header_div_y: f32,
    pub code_box: RectF,
    pub confirm_btn: Option<RectF>,
    pub cancel_btn: RectF,
}

impl PairingDialogLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> PairingDialogAction {
        if let Some(confirm_btn) = self.confirm_btn {
            if confirm_btn.contains(x, y) {
                return PairingDialogAction::Confirm;
            }
        }
        if self.cancel_btn.contains(x, y) {
            return PairingDialogAction::Cancel;
        }
        PairingDialogAction::None
    }
}

pub fn compute_pairing_dialog_layout(
    logical_w: usize,
    logical_h: usize,
    prompt: &PairingPrompt,
) -> PairingDialogLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 64.0).clamp(240.0, 780.0);
    let card_h = (h - 96.0).clamp(320.0, 480.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let header_div_y = card.top + 68.0;

    let code_top = header_div_y + 56.0;
    let code_bottom = code_top + 128.0;
    let code_box = RectF::new(inner_left, code_top, inner_right, code_bottom);

    let btn_bottom = card.bottom - 24.0;
    let btn_top = btn_bottom - 66.0;
    let show_confirm =
        prompt.kind == PairingPromptKind::ConfirmPasskey && !prompt.confirmed_by_user;

    let (confirm_btn, cancel_btn) = if show_confirm {
        let half_w = (inner_right - inner_left - 16.0) * 0.5;
        (
            Some(RectF::new(
                inner_left,
                btn_top,
                inner_left + half_w,
                btn_bottom,
            )),
            RectF::new(inner_left + half_w + 16.0, btn_top, inner_right, btn_bottom),
        )
    } else {
        (
            None,
            RectF::new(inner_left, btn_top, inner_right, btn_bottom),
        )
    };

    PairingDialogLayout {
        card,
        header_div_y,
        code_box,
        confirm_btn,
        cancel_btn,
    }
}

pub fn render_pairing_dialog(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    prompt: &PairingPrompt,
    device_name: &str,
) {
    let layout = compute_pairing_dialog_layout(canvas.width, canvas.height, prompt);
    let c = layout.card;
    let inner_left = c.left + CARD_PAD_X;
    let inner_right = c.right - CARD_PAD_X;
    let text_clip = RectF::new(inner_left, c.top + 8.0, inner_right, c.bottom - 8.0);

    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    let title = loc::pairing_dialog_title(prompt.kind);
    fonts.draw_text(
        canvas,
        title,
        inner_left,
        c.top + 46.0,
        TextStyle::new(WriterFontFamily::Gothic, 26.0, 2, 0x00),
        Some(text_clip),
    );
    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.header_div_y,
        2.0,
        0x00,
    );

    let device_line = loc::format_pairing_device_line(&prompt.device_name, &prompt.device_mac);
    fonts.draw_text(
        canvas,
        &device_line,
        inner_left,
        layout.header_div_y + 38.0,
        TextStyle::new(WriterFontFamily::Gothic, 22.0, 1, 0x00),
        Some(text_clip),
    );

    canvas.fill_rect(layout.code_box, 0xFF);
    canvas.stroke_rect(layout.code_box, 3.0, 0x00);

    if let Some(code) = prompt.formatted_code() {
        let base_size = if code.chars().count() <= 7 {
            72.0
        } else {
            52.0
        };
        let measured = fonts.measure_text(&code, WriterFontFamily::Gothic, base_size, 2);
        let avail_w = (layout.code_box.width() - 32.0).max(40.0);
        let code_size = if measured > avail_w && measured > 0.0 {
            (base_size * (avail_w / measured)).max(24.0)
        } else {
            base_size
        };
        fonts.draw_text_centered(
            canvas,
            &code,
            layout.code_box,
            TextStyle::new(WriterFontFamily::Gothic, code_size, 2, 0x00),
        );
    } else {
        fonts.draw_text_centered(
            canvas,
            loc::PAIRING_AUTHORIZING_CODE_PLACEHOLDER,
            layout.code_box,
            TextStyle::new(WriterFontFamily::Gothic, 32.0, 1, 0x00),
        );
    }

    let (line1, line2) = loc::pairing_dialog_instructions(
        prompt.kind,
        prompt.confirmed_by_user,
        prompt.entered,
        device_name,
    );

    fonts.draw_text(
        canvas,
        &line1,
        inner_left,
        layout.code_box.bottom + 40.0,
        TextStyle::new(WriterFontFamily::Gothic, 21.0, 1, 0x00),
        Some(text_clip),
    );
    fonts.draw_text(
        canvas,
        line2,
        inner_left,
        layout.code_box.bottom + 74.0,
        TextStyle::new(WriterFontFamily::Gothic, 19.0, 0, 0x33),
        Some(text_clip),
    );

    if let Some(confirm_btn) = layout.confirm_btn {
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(confirm_btn, loc::PAIRING_CONFIRM_BTN, true, 23.0),
        );
    }
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.cancel_btn, loc::PAIRING_CANCEL_BTN, false, 22.0),
    );
}

pub fn hit_test_pairing_dialog(
    logical_w: usize,
    logical_h: usize,
    prompt: &PairingPrompt,
    x: f32,
    y: f32,
) -> PairingDialogAction {
    compute_pairing_dialog_layout(logical_w, logical_h, prompt).hit_test(x, y)
}

#[cfg(test)]
mod tests;
