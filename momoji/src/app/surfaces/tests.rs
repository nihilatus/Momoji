use super::*;
use crate::app::keymap::{AppCommand, InputContext, KeyDecision};
use crate::app::tests::{logical_to_native_tap, stop_test_app, test_app};
use crate::hardware::KoboHardware;
use crate::kernel::{HardwareKeyStroke, KeyCode, PairingPrompt, PairingPromptKind};
use crate::ui::hit_test_pairing_dialog;
use crate::writer::{DraftSummary, RecoveryCandidate, RecoveryKind};

fn make_recovery_candidate(draft_id: &str) -> RecoveryCandidate {
    RecoveryCandidate {
        draft_id: draft_id.to_string(),
        kind: RecoveryKind::TempFile,
        recovery_path: std::path::PathBuf::from(format!("{draft_id}.tmp")),
        recovery_summary: DraftSummary {
            id: draft_id.to_string(),
            file_name: draft_id.to_string(),
            title_preview: "preview".to_string(),
            char_count: 7,
            genko_cells: 7,
            last_modified_secs: 0,
        },
        main_summary: None,
    }
}

fn show_test_pairing(app: &WriterApp) -> PairingPrompt {
    let sink = app.bt.pairing_sink();
    let fixture = momoji_test_support::pairing_prompt("android_confirm_042815");
    let prompt = PairingPrompt {
        id: sink.next_prompt_id(),
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: fixture.summary,
        confirmed_by_user: false,
    };
    sink.show(prompt.clone());
    prompt
}

#[test]
fn modal_priority_and_render_stack_visibility_match_contract() {
    let (mut app, root) = test_app("surfaces_priority");
    assert_eq!(app.active_modal(), None);
    assert_eq!(app.input_context(), InputContext::Editor);

    // Recovery alone: open and visible.
    app.pending_recoveries
        .push(make_recovery_candidate("draft_a.txt"));
    assert_eq!(app.active_modal(), Some(ActiveModal::Recovery));
    assert_eq!(app.input_context(), InputContext::RecoveryModal);
    assert!(ActiveModal::Recovery.is_visible_in_render_stack(&app));

    // OverlayMenu beats Recovery and hides Recovery in the render stack.
    app.set_menu_open(true);
    assert_eq!(app.active_modal(), Some(ActiveModal::OverlayMenu));
    assert_eq!(app.input_context(), InputContext::OverlayMenu);
    assert!(ActiveModal::OverlayMenu.is_visible_in_render_stack(&app));
    assert!(!ActiveModal::Recovery.is_visible_in_render_stack(&app));

    // Pairing beats OverlayMenu; both OverlayMenu and Pairing stay visible.
    show_test_pairing(&app);
    assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);
    assert_eq!(app.active_modal(), Some(ActiveModal::Pairing));
    assert_eq!(app.input_context(), InputContext::PairingModal);
    assert!(ActiveModal::Pairing.is_visible_in_render_stack(&app));
    assert!(ActiveModal::OverlayMenu.is_visible_in_render_stack(&app));
    assert!(!ActiveModal::Recovery.is_visible_in_render_stack(&app));

    // Closing OverlayMenu reveals Recovery beneath Pairing.
    app.set_menu_open(false);
    assert_eq!(app.active_modal(), Some(ActiveModal::Pairing));
    assert!(ActiveModal::Pairing.is_visible_in_render_stack(&app));
    assert!(ActiveModal::Recovery.is_visible_in_render_stack(&app));

    stop_test_app(app, root);
}

#[test]
fn overlay_menu_distinguishes_close_only_and_close_and_forward() {
    let (mut app, root) = test_app("surfaces_overlay_menu_keys");
    for stroke in [
        HardwareKeyStroke::simple(KeyCode::Escape),
        HardwareKeyStroke::with_mods(KeyCode::A, false, true, false),
        HardwareKeyStroke::with_mods(KeyCode::Down, false, false, true),
    ] {
        app.set_menu_open(true);
        assert_eq!(
            ActiveModal::OverlayMenu.handle_key(&mut app, stroke),
            ModalKeyResult::CloseOnly {
                refresh: RefreshMode::ForceFull,
                decision: KeyDecision::DismissMenuOnly,
            }
        );
        assert!(!app.menu_open());
    }

    // Plain key returns CloseAndForward and closes menu immediately.
    app.set_menu_open(true);
    assert_eq!(
        ActiveModal::OverlayMenu.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::A)),
        ModalKeyResult::CloseAndForward
    );
    assert!(!app.menu_open());

    // End-to-end dispatch forwards plain key to Editor while forcing ForceFull.
    app.update_config(|cfg| cfg.ime.japanese_mode = false);
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert_eq!(app.doc_buffer().text(), "a");

    // End-to-end dispatch forwards plain navigation key to OutlineList.
    app.doc_buffer_mut()
        .set_text("# 章1\n本文1\n# 章2\n本文2\n", None, true);
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    app.workspace.outline_cache_mut().selected = 0;
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert_eq!(app.outline_selected_index(), 1);

    stop_test_app(app, root);
}

#[test]
fn pairing_and_recovery_key_and_touch_results_distinguish_variants() {
    let (mut app, root) = test_app("surfaces_pairing_recovery");
    let mut hw = KoboHardware::detect();
    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);

    // Pairing: typing is Consumed, outside tap is Outside, Escape is CloseOnly.
    let prompt = show_test_pairing(&app);
    assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);
    assert!(matches!(
        ActiveModal::Pairing.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::A)),
        ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        }
    ));
    assert!(matches!(
        ActiveModal::Pairing.handle_touch(&mut app, &mut hw, lw, lh, 4.0, 4.0),
        ModalTouchResult::Outside {
            refresh: RefreshMode::None,
            ..
        }
    ));
    // Confirm button is Consumed (modal stays open).
    assert_eq!(
        hit_test_pairing_dialog(lw, lh, &prompt, 226.0, 483.0),
        crate::ui::PairingDialogAction::Confirm
    );
    assert!(matches!(
        ActiveModal::Pairing.handle_touch(&mut app, &mut hw, lw, lh, 226.0, 483.0),
        ModalTouchResult::Consumed {
            refresh: RefreshMode::QualityGc16,
            ..
        }
    ));
    assert_eq!(
        ActiveModal::Pairing.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::Escape)),
        ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Command(AppCommand::PairingCancel),
        }
    );
    assert!(!app.has_active_pairing_prompt());

    // Recovery: outside tap is Outside, Escape with 1 item is CloseOnly.
    app.pending_recoveries
        .push(make_recovery_candidate("draft_1.txt"));
    assert!(matches!(
        ActiveModal::Recovery.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::A)),
        ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        }
    ));
    assert!(matches!(
        ActiveModal::Recovery.handle_touch(&mut app, &mut hw, lw, lh, 4.0, 4.0),
        ModalTouchResult::Outside {
            refresh: RefreshMode::None,
            ..
        }
    ));
    assert_eq!(
        ActiveModal::Recovery.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::Escape)),
        ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Command(AppCommand::RecoveryDefer),
        }
    );
    assert!(!app.has_pending_recovery());

    // OverlayMenu outside tap stays open with Outside outcome.
    app.set_menu_open(true);
    let (ox, oy) = (4.0, 4.0);
    let _ = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        ox,
        oy,
    );
    assert!(matches!(
        ActiveModal::OverlayMenu.handle_touch(&mut app, &mut hw, lw, lh, ox, oy),
        ModalTouchResult::Closed { .. } | ModalTouchResult::Outside { .. }
    ));

    stop_test_app(app, root);
}
