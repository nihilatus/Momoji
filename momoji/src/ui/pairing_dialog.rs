use crate::bluetooth::{PairingPrompt, PairingPromptKind};
use crate::config::WriterFontFamily;
use crate::render::{GrayCanvas, RectF, SwashFontEngine};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDialogAction {
    None,
    Confirm,
    Cancel,
}

pub struct PairingDialogLayout {
    pub card: RectF,
    pub header_div_y: f32,
    pub code_box: RectF,
    pub confirm_btn: Option<RectF>,
    pub cancel_btn: RectF,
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

    let inner_left = card.left + 28.0;
    let inner_right = card.right - 28.0;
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

fn draw_modal_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    primary: bool,
    font_size: f32,
) {
    if primary {
        canvas.fill_rect(rect, 0x00);
    } else {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
    }
    fonts.draw_text_centered(
        canvas,
        label,
        rect,
        WriterFontFamily::Gothic,
        font_size,
        if primary { 2 } else { 0 },
        if primary { 0xFF } else { 0x00 },
    );
}

pub fn render_pairing_dialog(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    prompt: &PairingPrompt,
) {
    let layout = compute_pairing_dialog_layout(canvas.width, canvas.height, prompt);
    let c = layout.card;
    let inner_left = c.left + 28.0;
    let inner_right = c.right - 28.0;
    let text_clip = RectF::new(inner_left, c.top + 8.0, inner_right, c.bottom - 8.0);

    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    let title = match prompt.kind {
        PairingPromptKind::ConfirmPasskey => "Bluetooth ペアリング確認",
        PairingPromptKind::EnterOnKeyboard => "Bluetooth キーボード PIN入力",
        PairingPromptKind::Authorizing => "Bluetooth ペアリング承認",
    };
    fonts.draw_text(
        canvas,
        title,
        inner_left,
        c.top + 46.0,
        WriterFontFamily::Gothic,
        26.0,
        2,
        0x00,
        Some(text_clip),
    );
    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.header_div_y,
        2.0,
        0x00,
    );

    let device_line = if !prompt.device_name.trim().is_empty()
        && !prompt.device_name.eq_ignore_ascii_case(&prompt.device_mac)
    {
        format!(
            "対象デバイス: {} ({})",
            prompt.device_name, prompt.device_mac
        )
    } else {
        format!("対象デバイス: {}", prompt.device_mac)
    };
    fonts.draw_text(
        canvas,
        &device_line,
        inner_left,
        layout.header_div_y + 38.0,
        WriterFontFamily::Gothic,
        22.0,
        1,
        0x00,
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
            WriterFontFamily::Gothic,
            code_size,
            2,
            0x00,
        );
    } else {
        fonts.draw_text_centered(
            canvas,
            "承認処理中...",
            layout.code_box,
            WriterFontFamily::Gothic,
            32.0,
            1,
            0x00,
        );
    }

    let (line1, line2): (String, &str) = match prompt.kind {
        PairingPromptKind::ConfirmPasskey if prompt.confirmed_by_user => (
            "Kobo 側で確認しました。".to_string(),
            "相手側でも「ペア設定」をタップして完了をお待ちください。",
        ),
        PairingPromptKind::ConfirmPasskey => (
            "相手側の画面に表示された番号と一致していますか？".to_string(),
            "一致していれば「ペア設定（確認）」をタップしてください。",
        ),
        PairingPromptKind::EnterOnKeyboard => {
            let l1 = match prompt.entered {
                Some(n) => format!("キーボードで上の番号を入力して Enter（{}桁入力済）", n),
                None => "キーボードで上の番号を入力して Enter を押してください。".to_string(),
            };
            (l1, "入力後、接続完了まで数秒かかる場合があります。")
        }
        PairingPromptKind::Authorizing => (
            "Bluetooth 機器からのペアリング承認を処理しています。".to_string(),
            "完了するまでこのままお待ちください。",
        ),
    };

    fonts.draw_text(
        canvas,
        &line1,
        inner_left,
        layout.code_box.bottom + 40.0,
        WriterFontFamily::Gothic,
        21.0,
        1,
        0x00,
        Some(text_clip),
    );
    fonts.draw_text(
        canvas,
        line2,
        inner_left,
        layout.code_box.bottom + 74.0,
        WriterFontFamily::Gothic,
        19.0,
        0,
        0x33,
        Some(text_clip),
    );

    if let Some(confirm_btn) = layout.confirm_btn {
        draw_modal_button(canvas, fonts, confirm_btn, "ペア設定（確認）", true, 23.0);
    }
    draw_modal_button(canvas, fonts, layout.cancel_btn, "キャンセル", false, 22.0);
}

pub fn hit_test_pairing_dialog(
    logical_w: usize,
    logical_h: usize,
    prompt: &PairingPrompt,
    x: f32,
    y: f32,
) -> PairingDialogAction {
    let layout = compute_pairing_dialog_layout(logical_w, logical_h, prompt);
    if let Some(confirm_btn) = layout.confirm_btn {
        if confirm_btn.contains(x, y) {
            return PairingDialogAction::Confirm;
        }
    }
    if layout.cancel_btn.contains(x, y) {
        return PairingDialogAction::Cancel;
    }
    PairingDialogAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_prompt(kind: PairingPromptKind, confirmed: bool) -> PairingPrompt {
        let fixture = momoji_test_support::pairing_prompt("writerdeck_confirm_042815");
        PairingPrompt {
            id: 7,
            kind,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: confirmed,
        }
    }

    #[test]
    fn confirm_dialog_renders_and_hit_tests_in_portrait_and_landscape() {
        for (w, h) in [(1072, 1448), (1448, 1072)] {
            let prompt = sample_prompt(PairingPromptKind::ConfirmPasskey, false);
            let mut canvas = GrayCanvas::new(w, h);
            let mut fonts = SwashFontEngine::empty();
            render_pairing_dialog(&mut canvas, &mut fonts, &prompt);

            let layout = compute_pairing_dialog_layout(w, h, &prompt);
            let confirm = layout.confirm_btn.expect("confirm button");
            assert_eq!(
                hit_test_pairing_dialog(w, h, &prompt, confirm.center_x(), confirm.center_y()),
                PairingDialogAction::Confirm
            );
            assert_eq!(
                hit_test_pairing_dialog(
                    w,
                    h,
                    &prompt,
                    layout.cancel_btn.center_x(),
                    layout.cancel_btn.center_y()
                ),
                PairingDialogAction::Cancel
            );
            // Tapping outside the modal never dismisses it.
            assert_eq!(
                hit_test_pairing_dialog(w, h, &prompt, 5.0, 5.0),
                PairingDialogAction::None
            );

            // Once confirmed by user, only full-width Cancel remains active.
            let confirmed_prompt = sample_prompt(PairingPromptKind::ConfirmPasskey, true);
            render_pairing_dialog(&mut canvas, &mut fonts, &confirmed_prompt);
            let confirmed_layout = compute_pairing_dialog_layout(w, h, &confirmed_prompt);
            assert!(confirmed_layout.confirm_btn.is_none());
            assert_eq!(
                hit_test_pairing_dialog(
                    w,
                    h,
                    &confirmed_prompt,
                    confirmed_layout.cancel_btn.center_x(),
                    confirmed_layout.cancel_btn.center_y()
                ),
                PairingDialogAction::Cancel
            );
        }
    }

    #[test]
    fn enter_on_keyboard_dialog_renders_and_only_exposes_cancel() {
        for (w, h) in [(1072, 1448), (1448, 1072)] {
            let mut prompt = sample_prompt(PairingPromptKind::EnterOnKeyboard, false);
            prompt.entered = Some(2);
            let mut canvas = GrayCanvas::new(w, h);
            let mut fonts = SwashFontEngine::empty();
            render_pairing_dialog(&mut canvas, &mut fonts, &prompt);

            let layout = compute_pairing_dialog_layout(w, h, &prompt);
            assert!(layout.confirm_btn.is_none());
            assert_eq!(
                hit_test_pairing_dialog(
                    w,
                    h,
                    &prompt,
                    layout.cancel_btn.center_x(),
                    layout.cancel_btn.center_y()
                ),
                PairingDialogAction::Cancel
            );
            assert_eq!(
                hit_test_pairing_dialog(
                    w,
                    h,
                    &prompt,
                    layout.code_box.center_x(),
                    layout.code_box.center_y()
                ),
                PairingDialogAction::None
            );
        }
    }
}
