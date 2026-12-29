use super::*;
use crate::app::keymap::{InputContext, KeyDecision};
use crate::app::tests::{logical_to_native_tap, stop_test_app, test_app};
use crate::hardware::KoboHardware;
use crate::kernel::{HardwareKeyStroke, KeyCode, PairingPrompt, PairingPromptKind};
use crate::ui::{compute_menu_layout, hit_test_pairing_dialog, MenuTab, MenuTouchAction};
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
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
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
    app.update_config(|cfg| cfg.ime.native_mode = false);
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
fn priority_and_render_orders_cover_every_active_modal_variant_uniquely() {
    use std::collections::HashSet;

    #[deny(clippy::wildcard_enum_match_arm)]
    fn variant_key(modal: ActiveModal) -> &'static str {
        match modal {
            ActiveModal::Pairing => "Pairing",
            ActiveModal::OverlayMenu => "OverlayMenu",
            ActiveModal::Recovery => "Recovery",
            ActiveModal::EditorOverlay => "EditorOverlay",
        }
    }

    let priority_keys: Vec<_> = ActiveModal::PRIORITY_ORDER
        .into_iter()
        .map(variant_key)
        .collect();
    let render_keys: Vec<_> = ActiveModal::RENDER_ORDER
        .into_iter()
        .map(variant_key)
        .collect();

    assert_eq!(priority_keys.len(), ActiveModal::COUNT);
    assert_eq!(render_keys.len(), ActiveModal::COUNT);

    let priority_set: HashSet<_> = priority_keys.iter().copied().collect();
    let render_set: HashSet<_> = render_keys.iter().copied().collect();
    assert_eq!(priority_set.len(), priority_keys.len());
    assert_eq!(render_set.len(), render_keys.len());
    assert_eq!(priority_set, render_set);

    let mut expected_render = ActiveModal::PRIORITY_ORDER.to_vec();
    expected_render.reverse();
    assert_eq!(
        ActiveModal::RENDER_ORDER.as_slice(),
        expected_render.as_slice()
    );

    for modal in ActiveModal::PRIORITY_ORDER {
        assert_eq!(modal.to_input_context(), modal.to_input_context());
    }
    assert_eq!(
        ActiveModal::PRIORITY_ORDER,
        [
            ActiveModal::Pairing,
            ActiveModal::OverlayMenu,
            ActiveModal::Recovery,
            ActiveModal::EditorOverlay,
        ]
    );
}

#[test]
fn overlay_menu_touch_distinguishes_outside_consumed_and_closed() {
    let (mut app, root) = test_app("surfaces_overlay_menu_touch");
    let mut hw = KoboHardware::detect();
    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);
    let layout = compute_menu_layout(lw, lh);

    // Non-actionable area inside card keeps menu open with Outside outcome.
    app.set_menu_open(true);
    let (ix, iy) = (layout.card.left + 30.0, layout.card.top + 30.0);
    assert!(layout.card.contains(ix, iy));
    assert_eq!(
        ActiveModal::OverlayMenu.handle_touch(&mut app, &mut hw, lw, lh, ix, iy),
        ModalTouchResult::Outside {
            outcome: TouchOutcome::Menu(MenuTouchAction::None),
            refresh: RefreshMode::None,
        }
    );
    assert!(app.menu_open());

    // Actionable tab button inside card keeps menu open with Consumed outcome.
    let (_, text_tab_rect) = layout
        .tab_btns
        .iter()
        .find(|(tab, _)| *tab == MenuTab::Text)
        .expect("Text tab rect must exist");
    assert_eq!(
        ActiveModal::OverlayMenu.handle_touch(
            &mut app,
            &mut hw,
            lw,
            lh,
            text_tab_rect.center_x(),
            text_tab_rect.center_y(),
        ),
        ModalTouchResult::Consumed {
            outcome: TouchOutcome::Menu(MenuTouchAction::SelectTab(MenuTab::Text)),
            refresh: RefreshMode::QualityGc16,
        }
    );
    assert!(app.menu_open());

    // Tapping outside the card closes OverlayMenu (per `hit_test_overlay_menu`).
    let (ox, oy) = (4.0, 4.0);
    assert!(!layout.card.contains(ox, oy));
    assert_eq!(
        ActiveModal::OverlayMenu.handle_touch(&mut app, &mut hw, lw, lh, ox, oy),
        ModalTouchResult::Closed {
            outcome: TouchOutcome::Menu(MenuTouchAction::CloseMenu),
            refresh: RefreshMode::ForceFull,
        }
    );
    assert!(!app.menu_open());

    // End-to-end tap outside the card closes menu and requests ForceFull.
    app.set_menu_open(true);
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        ox,
        oy,
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());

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
            decision: KeyDecision::Ignore,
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
            decision: KeyDecision::Ignore,
        }
    );
    assert!(!app.has_pending_recovery());

    stop_test_app(app, root);
}

#[test]
fn overlay_menu_does_not_forward_past_lower_recovery_modal() {
    let (mut app, root) = test_app("surfaces_overlay_menu_recovery_guard");
    app.update_config(|cfg| cfg.ime.native_mode = false);
    app.doc_buffer_mut().set_text("既存", None, true);
    app.pending_recoveries
        .push(make_recovery_candidate("draft_r.txt"));
    app.set_menu_open(true);

    // Keymap agrees with runtime surface handling.
    let caps = app.editor_key_caps(HardwareKeyStroke::simple(KeyCode::A));
    assert!(caps.modal_under_menu);
    assert_eq!(
        crate::app::keymap::resolve_key(
            app.input_context(),
            caps,
            HardwareKeyStroke::simple(KeyCode::A),
        ),
        KeyDecision::DismissMenuOnly
    );
    assert_eq!(
        ActiveModal::OverlayMenu.handle_key(&mut app, HardwareKeyStroke::simple(KeyCode::A)),
        ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::DismissMenuOnly,
        }
    );
    assert!(!app.menu_open());
    assert_eq!(app.active_modal(), Some(ActiveModal::Recovery));

    // End-to-end plain printable key closes OverlayMenu without mutating
    // the document or disturbing RecoveryModal.
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert_eq!(app.active_modal(), Some(ActiveModal::Recovery));
    assert!(app.has_pending_recovery());
    assert_eq!(app.doc_buffer().text(), "既存");

    // End-to-end 'y' closes OverlayMenu without accidentally confirming RecoveryModal.
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Y)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert_eq!(app.active_modal(), Some(ActiveModal::Recovery));
    assert!(app.has_pending_recovery());
    assert_eq!(app.doc_buffer().text(), "既存");

    stop_test_app(app, root);
}

#[test]
fn modal_surfaces_resolve_local_actions_and_global_refresh() {
    use crate::app::keymap::AppCommand;

    assert_eq!(
        pairing::resolve_key(HardwareKeyStroke::simple(KeyCode::Escape)),
        pairing::PairingKeyAction::Cancel
    );
    assert_eq!(
        pairing::resolve_key(HardwareKeyStroke::simple(KeyCode::Y)),
        pairing::PairingKeyAction::Ignore
    );
    assert_eq!(
        pairing::resolve_key(HardwareKeyStroke::simple(KeyCode::F5)),
        pairing::PairingKeyAction::Command(AppCommand::ForceFullRefresh)
    );

    assert_eq!(
        recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::Y)),
        recovery::RecoveryKeyAction::Accept
    );
    assert_eq!(
        recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::N)),
        recovery::RecoveryKeyAction::Discard
    );
    assert_eq!(
        recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::Escape)),
        recovery::RecoveryKeyAction::Defer
    );
    assert_eq!(
        recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::A)),
        recovery::RecoveryKeyAction::Ignore
    );
    assert_eq!(
        recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::F5)),
        recovery::RecoveryKeyAction::Command(AppCommand::ForceFullRefresh)
    );

    assert_eq!(
        editor_overlay::resolve_key(HardwareKeyStroke::simple(KeyCode::F5)),
        KeyDecision::Command(AppCommand::ForceFullRefresh)
    );
}
