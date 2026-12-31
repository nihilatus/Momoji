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
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: confirmed,
    }
}

#[test]
fn confirm_dialog_renders_and_hit_tests_in_portrait_and_landscape() {
    for (w, h) in [(1072, 1448), (1448, 1072)] {
        let prompt = sample_prompt(PairingPromptKind::ConfirmPasskey, false);
        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        render_pairing_dialog(&mut canvas, &mut fonts, &prompt, "Kobo");

        let layout = compute_pairing_dialog_layout(w, h, &prompt);
        let confirm = layout.confirm_btn.expect("confirm button");
        assert_eq!(
            layout.hit_test(confirm.center_x(), confirm.center_y()),
            PairingDialogAction::Confirm
        );
        assert_eq!(
            hit_test_pairing_dialog(w, h, &prompt, confirm.center_x(), confirm.center_y()),
            PairingDialogAction::Confirm
        );
        assert_eq!(
            layout.hit_test(layout.cancel_btn.center_x(), layout.cancel_btn.center_y()),
            PairingDialogAction::Cancel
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
        assert_eq!(layout.hit_test(5.0, 5.0), PairingDialogAction::None);
        assert_eq!(
            hit_test_pairing_dialog(w, h, &prompt, 5.0, 5.0),
            PairingDialogAction::None
        );

        // Once confirmed by user, only full-width Cancel remains active.
        let confirmed_prompt = sample_prompt(PairingPromptKind::ConfirmPasskey, true);
        render_pairing_dialog(&mut canvas, &mut fonts, &confirmed_prompt, "Kobo");
        let confirmed_layout = compute_pairing_dialog_layout(w, h, &confirmed_prompt);
        assert!(confirmed_layout.confirm_btn.is_none());
        assert_eq!(
            confirmed_layout.hit_test(
                confirmed_layout.cancel_btn.center_x(),
                confirmed_layout.cancel_btn.center_y()
            ),
            PairingDialogAction::Cancel
        );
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
        render_pairing_dialog(&mut canvas, &mut fonts, &prompt, "Kobo");

        let layout = compute_pairing_dialog_layout(w, h, &prompt);
        assert!(layout.confirm_btn.is_none());
        assert_eq!(
            layout.hit_test(layout.cancel_btn.center_x(), layout.cancel_btn.center_y()),
            PairingDialogAction::Cancel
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
        assert_eq!(
            layout.hit_test(layout.code_box.center_x(), layout.code_box.center_y()),
            PairingDialogAction::None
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
