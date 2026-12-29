use super::super::*;
use super::*;

#[test]
fn secondary_flag_menu_action_opens_draft_in_secondary_pane() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("menu_secondary_open");
    let primary_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "別の原稿です").unwrap();
    let mut hw = KoboHardware::detect();

    // Flip the flag: menu stays open, split still off.
    app.set_menu_open(true);
    app.set_active_tab(MenuTab::Draft);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ToggleOpenDraftInSecondary, &mut hw),
        RefreshMode::QualityGc16
    );
    assert!(app.menu_open());
    assert!(app.open_draft_in_secondary());
    assert!(!app.workspace.is_split());
    assert!(app.build_menu_state().open_draft_in_secondary);

    // Opening via the action enables split with the target in the
    // Secondary pane; Primary is untouched.
    assert_eq!(
        app.apply_menu_action(
            MenuTouchAction::OpenDraftInSecondary("other.txt".to_string()),
            &mut hw,
        ),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    // Review P1: the one-shot flag resets after a successful open.
    assert!(!app.open_draft_in_secondary());
    assert!(!app.build_menu_state().open_draft_in_secondary);
    assert!(app.workspace.is_split());
    assert!(!app.is_split_diff_active());
    assert_eq!(
        app.document(app.pane(PaneId::Primary).document_id())
            .unwrap()
            .draft_id,
        primary_id
    );
    assert_eq!(
        app.document(app.pane(PaneId::Secondary).document_id())
            .unwrap()
            .draft_id,
        "other.txt"
    );
    assert_eq!(app.workspace.documents().len(), 2);

    // The workspace diff button toggles diff mode in this split.
    app.set_menu_open(true);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert!(app.is_split_diff_active());
    assert!(app.build_menu_state().split_diff_enabled);
    app.set_menu_open(true);
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.is_split_diff_active());

    // Closing split releases the secondary document.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(!app.workspace.is_split());
    assert_eq!(app.workspace.documents().len(), 1);

    stop_test_app(app, root);
}

#[test]
fn outline_touch_routing_close_paging_jump_and_editor_focus() {
    use crate::hardware::KoboHardware;
    use crate::ui::{compute_outline_geometry, OutlineGeometry};

    use crate::kernel::ScreenOrientation;
    let (mut app, root) = test_app_with_native(
        "outline_touch",
        AppConfig {
            orientation: ScreenOrientation::Portrait0,
            ..AppConfig::default()
        },
        1072,
        1448,
    );
    let mut doc = String::new();
    for i in 1..=12 {
        doc.push_str(&format!("# 第{i}章\n本文{i}です\n"));
    }
    app.doc_buffer_mut().set_text(doc.clone(), None, true);
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    assert!(app.outline_focused());
    let mut hw = KoboHardware::detect();
    let tap = |app: &mut WriterApp, hw: &mut KoboHardware, x: f32, y: f32| {
        let (nx, ny) = logical_to_native_tap(
            app.config().orientation,
            app.native_size().0,
            app.native_size().1,
            x,
            y,
        );
        app.handle_touch_tap(nx, ny, hw)
    };
    let geometry = |app: &WriterApp| -> OutlineGeometry {
        compute_outline_geometry(
            1072,
            1448,
            app.outline_entries().len(),
            app.outline_page_start(),
        )
    };

    // Pagination: 12 entries over 8 rows/page. The cursor sits in
    // the last chapter, so the outline opens on page 2; prev/next
    // buttons page in both directions.
    let g = geometry(&app);
    assert_eq!(app.outline_entries().len(), 12);
    assert!(g.pagination_rect.is_some());
    assert_eq!(app.outline_page_start(), g.per_page);
    let prev = g.prev_rect.unwrap();
    assert_eq!(
        tap(&mut app, &mut hw, prev.center_x(), prev.center_y()),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.outline_page_start(), 0);
    let g = geometry(&app);
    let next = g.next_rect.unwrap();
    assert_eq!(
        tap(&mut app, &mut hw, next.center_x(), next.center_y()),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.outline_page_start(), g.per_page);

    // Tapping the first row of page 2 jumps to that heading.
    let g = geometry(&app);
    let row = g.row_rect(0);
    let target_start = app.outline_entries()[g.page_start].start_byte;
    assert_eq!(
        tap(&mut app, &mut hw, row.center_x(), row.center_y()),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), target_start);
    assert!(!app.outline_focused());
    assert!(app.outline_open());

    // Editor-focused tap in the page-next zone (left 28% in
    // vertical-RL) pages the primary viewport.
    let g = geometry(&app);
    let zone_x = g.editor.left + g.editor.width() * 0.1;
    assert_eq!(
        tap(&mut app, &mut hw, zone_x, g.editor.center_y()),
        RefreshMode::QualityGc16
    );
    assert!(app.viewport().manual_start_unit().is_some());

    // Refocus the outline, then an editor tap only returns focus
    // (the manual page position must not change).
    assert_eq!(app.toggle_outline(), RefreshMode::QualityGc16);
    assert!(app.outline_focused());
    let manual_before = app.viewport().manual_start_unit();
    let g = geometry(&app);
    assert_eq!(
        tap(&mut app, &mut hw, g.editor.center_x(), g.editor.center_y()),
        RefreshMode::QualityGc16
    );
    assert!(!app.outline_focused());
    assert_eq!(app.viewport().manual_start_unit(), manual_before);

    // Panel background (title bar away from ×) focuses the outline.
    let g = geometry(&app);
    assert_eq!(
        tap(
            &mut app,
            &mut hw,
            g.title_rect.left + 30.0,
            g.title_rect.center_y()
        ),
        RefreshMode::QualityGc16
    );
    assert!(app.outline_focused());

    // × closes the outline with a full refresh.
    let g = geometry(&app);
    assert_eq!(
        tap(
            &mut app,
            &mut hw,
            g.close_rect.center_x(),
            g.close_rect.center_y()
        ),
        RefreshMode::ForceFull
    );
    assert!(!app.outline_open());
    assert!(!app.outline_focused());

    stop_test_app(app, root);
}

#[test]
fn status_screen_renders_multiline_blank_lines_and_empty_messages() {
    let (mut app, root) = test_app("status_screen");
    let expected_len = app.native_size().0 * app.native_size().1;

    for message in [
        "First line\nSecond line",
        "Returning to Kobo...\n\nRebooting cleanly...",
        "",
    ] {
        assert_eq!(app.render_status_screen(message).len(), expected_len);
    }

    stop_test_app(app, root);
}

#[test]
fn pairing_modal_renders_when_menu_closed_and_sends_rendered_ack_once() {
    use crate::bluetooth::PairingUiAction;
    use crate::display::NullDisplay;
    use crate::kernel::{HardwareKeyStroke, KeyCode};
    use crate::kernel::{PairingPrompt, PairingPromptKind};
    use std::sync::{Arc, Mutex};

    let (mut app, root) = test_app("pairing_modal_ack");
    let fb = NullDisplay;
    let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_cb = Arc::clone(&actions);
    let sink = app.bt.pairing_sink();
    sink.set_responder(Arc::new(move |action| {
        actions_cb.lock().unwrap().push(action);
    }));

    let prompt_id = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("hhkb_enter_839201");
    sink.show(PairingPrompt {
        id: prompt_id,
        kind: PairingPromptKind::EnterOnKeyboard,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });

    assert!(!app.menu_open());
    let refresh = app.tick_timers();
    assert_eq!(refresh, RefreshMode::QualityGc16);
    assert!(app.has_active_pairing_prompt());

    app.render_and_flush(&fb, refresh);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[PairingUiAction::Rendered { prompt_id }]
    );

    let escape_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
    assert_eq!(escape_mode, RefreshMode::ForceFull);
    assert!(!app.has_active_pairing_prompt());
    assert_eq!(app.doc_buffer().text(), "");
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[
            PairingUiAction::Rendered { prompt_id },
            PairingUiAction::Cancel { prompt_id },
        ]
    );

    stop_test_app(app, root);
}

#[test]
fn pairing_modal_intercepts_touch_and_keys_above_open_menu() {
    use crate::bluetooth::PairingUiAction;
    use crate::hardware::KoboHardware;
    use crate::kernel::{HardwareKeyStroke, KeyCode};
    use crate::kernel::{PairingPrompt, PairingPromptKind};
    use crate::ui::{hit_test_pairing_dialog, PairingDialogAction};
    use std::sync::{Arc, Mutex};

    let (mut app, root) = test_app("pairing_modal_overlay");
    let mut hw = KoboHardware::detect();
    app.set_menu_open(true);
    app.set_active_tab(MenuTab::Bluetooth);

    let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_cb = Arc::clone(&actions);
    let sink = app.bt.pairing_sink();
    sink.set_responder(Arc::new(move |action| {
        actions_cb.lock().unwrap().push(action);
    }));

    let prompt_id = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("android_confirm_042815");
    let prompt = PairingPrompt {
        id: prompt_id,
        kind: PairingPromptKind::ConfirmPasskey,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    };
    sink.show(prompt.clone());
    assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);

    // Non-Escape typing must not close the menu or insert into the manuscript.
    let key_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(key_mode, RefreshMode::None);
    assert!(app.menu_open());
    assert_eq!(app.doc_buffer().text(), "");

    // Tapping outside the modal must NOT close the underlying overlay menu.
    let (out_nx, out_ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        4.0,
        4.0,
    );
    assert_eq!(
        app.handle_touch_tap(out_nx, out_ny, &mut hw),
        RefreshMode::None
    );
    assert!(app.menu_open());
    assert!(app.has_active_pairing_prompt());

    // Tap the Confirm button using logical coordinates verified against hit_test_pairing_dialog.
    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);
    assert_eq!(
        hit_test_pairing_dialog(lw, lh, &prompt, 226.0, 483.0),
        PairingDialogAction::Confirm
    );
    let (conf_nx, conf_ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        226.0,
        483.0,
    );
    assert_eq!(
        app.handle_touch_tap(conf_nx, conf_ny, &mut hw),
        RefreshMode::QualityGc16
    );
    let updated = app.bt.active_pairing_prompt().unwrap().clone();
    assert!(updated.confirmed_by_user);
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[PairingUiAction::Confirm { prompt_id }]
    );

    // Now Cancel button spans the bottom row; tapping it cancels while keeping menu_open.
    assert_eq!(
        hit_test_pairing_dialog(lw, lh, &updated, 574.0, 483.0),
        PairingDialogAction::Cancel
    );
    let (cancel_nx, cancel_ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        574.0,
        483.0,
    );
    assert_eq!(
        app.handle_touch_tap(cancel_nx, cancel_ny, &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.menu_open());
    assert!(!app.has_active_pairing_prompt());
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[
            PairingUiAction::Confirm { prompt_id },
            PairingUiAction::Cancel { prompt_id },
        ]
    );

    stop_test_app(app, root);
}

#[test]
fn non_default_ime_prefs_take_effect_on_startup_without_manual_sync() {
    use crate::kernel::{
        HardwareKeyStroke, ImePrefs, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
    };

    let config = AppConfig {
        ime: ImePrefs {
            native_mode: false,
            keyboard_layout: PhysicalKeyboardLayout::Jis,
            space_width_mode: SpaceWidthMode::MarkdownHalfWidth,
            ..ImePrefs::default()
        },
        ..AppConfig::default()
    };

    let (mut app, root) = test_app_with_config("non_default_ime_startup", config);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::LeftBracket));
    assert_eq!(app.doc_buffer().text(), "@");

    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Kana));
    assert!(app.config().ime.native_mode);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
    assert_eq!(app.doc_buffer().text(), "@ ");

    stop_test_app(app, root);
}

#[test]
fn keyboard_mode_toggle_updates_config_ime_and_dirty_state() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("keyboard_toggle_dirty");
    assert!(app.config().ime.native_mode);
    assert!(!app.config_dirty());

    app.handle_key_stroke(HardwareKeyStroke::with_mods(
        KeyCode::Space,
        false,
        true,
        false,
    ));
    assert!(!app.config().ime.native_mode);
    assert_eq!(
        crate::locale::active::ime_mode_badge(app.config().ime.native_mode),
        "A"
    );
    assert!(app.config_dirty());
    assert!(app.has_dirty_since());

    app.handle_key_stroke(HardwareKeyStroke::with_mods(
        KeyCode::Space,
        false,
        true,
        false,
    ));
    assert!(app.config().ime.native_mode);
    assert_eq!(
        crate::locale::active::ime_mode_badge(app.config().ime.native_mode),
        "あ"
    );
    assert!(!app.config_dirty());
    assert!(!app.has_dirty_since());

    stop_test_app(app, root);
}

#[test]
fn idle_muhenkan_and_henkan_switch_mode_with_dirty_and_guard_invariants() {
    use crate::app::READ_ONLY_NOTICE;
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("idle_muhenkan_henkan_guards");
    assert!(app.config().ime.native_mode);
    assert!(!app.config_dirty());

    // [あ] + Muhenkan -> [A], marks config dirty, refreshes QualityGc16
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::QualityGc16
    );
    assert!(!app.config().ime.native_mode);
    assert!(app.config_dirty());

    // Repeated Muhenkan while [A] -> RefreshMode::None (no redundant E-Ink flash)
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::None
    );
    assert!(!app.config().ime.native_mode);

    // Subsequent ASCII key inserts directly
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(app.doc_buffer().text(), "a");

    // [A] + Henkan -> [あ], restores saved default config (clean again)
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan)),
        RefreshMode::QualityGc16
    );
    assert!(app.config().ime.native_mode);
    assert!(!app.config_dirty());

    // Repeated Henkan while idle [あ] -> RefreshMode::None
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan)),
        RefreshMode::None
    );

    // Active selection is preserved when switching modes
    app.doc_buffer_mut().set_text("hello", None, true);
    app.doc_buffer_mut().move_cursor(0, false);
    app.doc_buffer_mut().move_cursor(5, true);
    assert_eq!(app.doc_buffer().selection_range(), Some((0, 5)));
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::QualityGc16
    );
    assert!(!app.config().ime.native_mode);
    assert_eq!(app.doc_buffer().selection_range(), Some((0, 5)));
    assert_eq!(app.doc_buffer().text(), "hello");

    // Read-only document allows mode switching without READ_ONLY_NOTICE
    app.status_notice = None;
    app.set_active_document_read_only(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan)),
        RefreshMode::QualityGc16
    );
    assert!(app.config().ime.native_mode);
    assert_ne!(
        app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
        Some(READ_ONLY_NOTICE)
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::QualityGc16
    );
    assert!(!app.config().ime.native_mode);
    assert_ne!(
        app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
        Some(READ_ONLY_NOTICE)
    );
    app.set_active_document_read_only(false);

    // OverlayMenu open + Muhenkan closes menu, switches to [A], returns ForceFull
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Henkan));
    assert!(app.config().ime.native_mode);
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Muhenkan)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu.is_open());
    assert!(!app.config().ime.native_mode);

    stop_test_app(app, root);
}

#[test]
fn function_and_dedicated_keys_drive_frontlight_typography_and_workspace_actions() {
    use crate::app::EditorOverlay;
    use crate::hardware::{DeviceState, HardwareBackend};
    use crate::ime::ImePhase;
    use crate::kernel::{HardwareKeyStroke, KeyCode, WriterFontFamily};

    struct RecordingHw {
        state: DeviceState,
        calls: Vec<(Option<u8>, Option<u8>)>,
    }

    impl HardwareBackend for RecordingHw {
        fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
            self.calls.push((brightness, warmth));
            if let Some(b) = brightness {
                self.state.brightness = b;
            }
            if let Some(w) = warmth {
                self.state.warmth = w;
            }
        }

        fn read_state(&mut self) -> DeviceState {
            self.state
        }
    }

    let shift = |key: KeyCode| HardwareKeyStroke::with_mods(key, true, false, false);
    let (mut app, root) = test_app("fn_and_dedicated_keys");
    let mut hw = RecordingHw {
        state: DeviceState {
            brightness: 2,
            warmth: 95,
            battery_pct: 80,
            has_brightness: true,
            has_warmth: true,
            is_charging: false,
        },
        calls: Vec::new(),
    };
    app.set_device_state(hw.state);
    app.set_menu_open(false);

    // F1/F2 adjust brightness by +-2% and clamp at 0% with dedup at floor.
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F1), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().brightness, Some(0));
    assert_eq!(app.device_state().brightness, 0);
    assert_eq!(app.status_notice(), Some("明るさ: 消灯 (0%)"));
    assert!(app.config_dirty());
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F1), &mut hw),
        RefreshMode::None
    );

    // Shift+F2/F1 adjust warmth by +-5% while brightness==0 (appends off-light note).
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F2), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().warmth, Some(100));
    assert_eq!(app.status_notice(), Some("色温度: 100% (消灯中)"));
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F2), &mut hw),
        RefreshMode::None
    );
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F1), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().warmth, Some(95));
    assert_eq!(app.status_notice(), Some("色温度: 95% (消灯中)"));

    // OverlayMenu stays OPEN when adjusting frontlight, and slider state updates live.
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F2), &mut hw),
        RefreshMode::QualityGc16
    );
    assert!(app.menu_open());
    assert_eq!(app.build_menu_state().brightness, 2);
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F1), &mut hw),
        RefreshMode::QualityGc16
    );
    assert!(app.menu_open());
    assert_eq!(app.build_menu_state().warmth, 90);
    hw.state.brightness = 100;
    app.set_device_state(hw.state);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F2), &mut hw),
        RefreshMode::None
    );
    assert!(app.menu_open());

    // F5 closes OverlayMenu with ForceFullRefresh.
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F5), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());

    // F11/F12 font size +-2px clamped to 28..=72.
    app.update_config(|c| c.font_size_px = 70);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F12), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_size_px, 72);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F12), &mut hw),
        RefreshMode::None
    );
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F11), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_size_px, 70);

    // Shift+F11/F12 font weight +-1, Shift+F5 cycles Mincho -> Gothic -> Kyokasho -> Mincho.
    app.update_config(|c| {
        c.font_family = WriterFontFamily::Mincho;
        c.font_weight = 0;
    });
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F12), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_weight, 1);
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F5), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_family, WriterFontFamily::Gothic);
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F5), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_family, WriterFontFamily::Kyokasho);
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F11), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_weight, 0);
    assert!(app
        .status_notice()
        .is_some_and(|msg| msg.contains("教科書体は固定")));
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F5), &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.config().font_family, WriterFontFamily::Mincho);

    // KatakanaHiragana during PreEdit commits text and opens FuriganaEdit.
    app.doc_buffer_mut().set_text("", None, true);
    app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::K), &mut hw);
    app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::A), &mut hw);
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);
    assert_eq!(
        app.handle_key_stroke_with_hw(
            HardwareKeyStroke::simple(KeyCode::KatakanaHiragana),
            &mut hw
        ),
        RefreshMode::ForceFull
    );
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(app.doc_buffer().text(), "か");
    assert!(matches!(
        app.editor_overlay(),
        Some(EditorOverlay::FuriganaEdit(_))
    ));
    // F5 works inside EditorOverlay modal.
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F5), &mut hw),
        RefreshMode::ForceFull
    );
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::Escape), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());

    // F3 opens Lexicon overlay.
    app.doc_buffer_mut().set_text("漢字", None, true);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F3), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(matches!(
        app.editor_overlay(),
        Some(EditorOverlay::Lexicon(_))
    ));
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::Escape), &mut hw),
        RefreshMode::ForceFull
    );

    // LeftMeta toggles Outline open from Editor and closed from OutlineList.
    app.doc_buffer_mut().set_text("# 章1\n本文\n", None, true);
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::LeftMeta), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.outline_open());
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::LeftMeta), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.outline_open());

    // F4 toggles split screen; Shift+F4 toggles split diff (notice when no .bak).
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F4), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.is_split_enabled());
    assert_eq!(
        app.handle_key_stroke_with_hw(HardwareKeyStroke::simple(KeyCode::F4), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.is_split_enabled());
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F4), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(app.is_split_diff_active());
    assert_eq!(
        app.handle_key_stroke_with_hw(shift(KeyCode::F4), &mut hw),
        RefreshMode::ForceFull
    );
    assert!(!app.is_split_diff_active());

    assert!(hw.calls.len() >= 4);
    stop_test_app(app, root);
}

#[test]
fn menu_ime_actions_update_single_source_and_flush_preedit_on_english_switch() {
    use crate::hardware::KoboHardware;
    use crate::ime::ImePhase;
    use crate::kernel::{
        HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
    };
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("menu_ime_single_source");
    let mut hw = KoboHardware::detect();

    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::K));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);
    assert_eq!(app.doc_buffer().text(), "");
    assert!(!app.doc_dirty());

    let refresh = app.apply_menu_action(MenuTouchAction::SetNativeImeMode(false), &mut hw);
    assert_eq!(refresh, RefreshMode::QualityGc16);
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert_eq!(app.doc_buffer().text(), "か");
    assert!(app.doc_dirty());
    assert!(!app.config().ime.native_mode);
    assert!(!app.build_menu_state().ime.native_mode);

    app.apply_menu_action(
        MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
        &mut hw,
    );
    assert_eq!(
        app.config().ime.keyboard_layout,
        PhysicalKeyboardLayout::Jis
    );
    assert_eq!(
        app.build_menu_state().ime.keyboard_layout,
        PhysicalKeyboardLayout::Jis
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::LeftBracket));
    assert_eq!(app.doc_buffer().text(), "か@");

    app.apply_menu_action(MenuTouchAction::SetNativeImeMode(true), &mut hw);
    app.apply_menu_action(
        MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
        &mut hw,
    );
    assert_eq!(
        app.config().ime.space_width_mode,
        SpaceWidthMode::MarkdownHalfWidth
    );
    assert_eq!(
        app.build_menu_state().ime.space_width_mode,
        SpaceWidthMode::MarkdownHalfWidth
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
    assert_eq!(app.doc_buffer().text(), "か@ ");

    app.apply_menu_action(
        MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
        &mut hw,
    );
    assert_eq!(
        app.config().ime.vertical_arrow_mode,
        VerticalImeArrowMode::VisualDirection
    );
    assert_eq!(
        app.build_menu_state().ime.vertical_arrow_mode,
        VerticalImeArrowMode::VisualDirection
    );

    stop_test_app(app, root);
}

#[test]
fn keyboard_lifecycle_events_update_active_name_notices_and_deduplicate_refresh() {
    let (mut app, root) = test_app("keyboard_lifecycle_notices");

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("WriterDeck KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_keyboard_name(), Some("WriterDeck KB"));
    assert_eq!(
        app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
        Some("キーボード接続: WriterDeck KB")
    );

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("WriterDeck KB".into()),
            KeyboardLifecycle::InputObserved,
        ),
        RefreshMode::None
    );
    assert_eq!(app.active_keyboard_name(), Some("WriterDeck KB"));

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("WriterDeck KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::None
    );

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("Backup KB".into()),
            KeyboardLifecycle::Disconnected,
        ),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_keyboard_name(), Some("Backup KB"));
    assert_eq!(
        app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
        Some("キーボード接続: Backup KB")
    );

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_keyboard_name(), None);
    assert_eq!(
        app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
        Some("キーボード切断")
    );

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::None
    );

    stop_test_app(app, root);
}

#[test]
fn keyboard_lifecycle_change_refreshes_bluetooth_tab_when_open() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct CountingBluetoothBackend {
        refresh_calls: Arc<AtomicUsize>,
    }

    impl BluetoothBackend for CountingBluetoothBackend {
        fn refresh_status(&mut self) -> BtStatusSnapshot {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            BtStatusSnapshot::default()
        }

        fn set_powered(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }

        fn set_scanning(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }

        fn connect_device(
            &mut self,
            mac: &str,
        ) -> Result<ConnectOutcome, crate::kernel::BtErrorKind> {
            Ok(ConnectOutcome {
                mac: mac.to_string(),
                name: None,
                paired: false,
            })
        }

        fn disconnect_device(&mut self, _: &str) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }
    }

    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let root = TestSandbox::new("keyboard_lifecycle_bt_refresh");
    let user_store = UserDictionaryStore::open(&root.root().join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(EmptyKkcDictionary),
        user_store,
    ));
    let mut app = WriterApp::new(WriterAppDeps {
        config: AppConfig::default(),
        config_path: root.root().join("momoji.conf"),
        ime: Box::new(ime),
        lexicon: Arc::new(crate::lexicon::CompositeLexicon::static_only()),
        drafts: DraftRepository::open(root.root().join("drafts")),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(CountingBluetoothBackend {
                refresh_calls: Arc::clone(&refresh_calls),
            }),
            Arc::new(crate::kernel::NoopHidProbe),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w: 600,
        native_h: 800,
    });

    app.set_menu_open(false);
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::QualityGc16
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 1 {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::QualityGc16
    );
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

    app.set_menu_open(true);
    app.set_active_tab(MenuTab::Bluetooth);
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::QualityGc16
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 2 {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 2);

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(Some("KB".into()), KeyboardLifecycle::InputObserved,),
        RefreshMode::None
    );
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 2);

    assert_eq!(
        app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
        RefreshMode::QualityGc16
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 3 {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 3);

    app.bt.shutdown(Duration::from_secs(2));
    stop_test_app(app, root);
}

#[test]
fn reader_attached_prefers_live_name_and_completes_adoption_with_menu_closed() {
    use crate::kernel::BtDeviceRow;
    use crate::kernel::SysfsKeyboardNode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct LiveAdoptionBackend {
        refresh_calls: Arc<AtomicUsize>,
        devices: Arc<Mutex<Vec<BtDeviceRow>>>,
    }

    impl BluetoothBackend for LiveAdoptionBackend {
        fn refresh_status(&mut self) -> BtStatusSnapshot {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            BtStatusSnapshot {
                powered: true,
                devices: self.devices.lock().unwrap().clone(),
                ..BtStatusSnapshot::default()
            }
        }

        fn set_powered(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }

        fn set_scanning(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }

        fn connect_device(
            &mut self,
            mac: &str,
        ) -> Result<ConnectOutcome, crate::kernel::BtErrorKind> {
            Ok(ConnectOutcome {
                mac: mac.to_string(),
                name: None,
                paired: false,
            })
        }

        fn disconnect_device(&mut self, _: &str) -> Result<(), crate::kernel::BtErrorKind> {
            Ok(())
        }
    }

    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let devices = Arc::new(Mutex::new(vec![
        BtDeviceRow {
            mac: "AA:AA:AA:AA:AA:AA".into(),
            name: "Stale KB".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
        BtDeviceRow {
            mac: "11:22:33:44:55:66".into(),
            name: "Live KB".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        },
    ]));
    let nodes = Arc::new(Mutex::new(vec![
        SysfsKeyboardNode {
            name: "Stale KB".into(),
            uniq: Some("AA:AA:AA:AA:AA:AA".into()),
            phys: None,
            sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
        },
        SysfsKeyboardNode {
            name: "Live KB".into(),
            uniq: Some("11:22:33:44:55:66".into()),
            phys: None,
            sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input4/event4"),
        },
    ]));
    let nodes_provider = Arc::clone(&nodes);

    let root = TestSandbox::new("reader_attached_live_adoption");
    let user_store = UserDictionaryStore::open(&root.root().join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
        Box::new(EmptyKkcDictionary),
        user_store,
    ));
    let config = AppConfig {
        bt_last_mac: Some("AA:AA:AA:AA:AA:AA".into()),
        bt_last_name: Some("Stale KB".into()),
        ..AppConfig::default()
    };
    let mut app = WriterApp::new(WriterAppDeps {
        config,
        config_path: root.root().join("momoji.conf"),
        ime: Box::new(ime),
        lexicon: Arc::new(crate::lexicon::CompositeLexicon::static_only()),
        drafts: DraftRepository::open(root.root().join("drafts")),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn_with_keyboard_nodes(
            Box::new(LiveAdoptionBackend {
                refresh_calls: Arc::clone(&refresh_calls),
                devices: Arc::clone(&devices),
            }),
            move || nodes_provider.lock().unwrap().clone(),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w: 600,
        native_h: 800,
    });

    app.set_menu_open(false);
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("Live KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::QualityGc16
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline
        && app.config().bt_last_mac.as_deref() != Some("11:22:33:44:55:66")
    {
        let _ = app.tick_timers();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        app.config().bt_last_mac.as_deref(),
        Some("11:22:33:44:55:66")
    );
    assert_eq!(app.config().bt_last_name.as_deref(), Some("Live KB"));
    assert!(refresh_calls.load(Ordering::SeqCst) >= 1);

    // Same-name reader replacement must also trigger Refresh and adopt the updated MAC.
    *devices.lock().unwrap() = vec![BtDeviceRow {
        mac: "22:33:44:55:66:77".into(),
        name: "Live KB".into(),
        paired: true,
        connected: true,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    *nodes.lock().unwrap() = vec![SysfsKeyboardNode {
        name: "Live KB".into(),
        uniq: Some("22:33:44:55:66:77".into()),
        phys: None,
        sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input5/event5"),
    }];
    assert_eq!(
        app.handle_keyboard_lifecycle_changed(
            Some("Live KB".into()),
            KeyboardLifecycle::ReaderAttached,
        ),
        RefreshMode::None
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline
        && app.config().bt_last_mac.as_deref() != Some("22:33:44:55:66:77")
    {
        let _ = app.tick_timers();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        app.config().bt_last_mac.as_deref(),
        Some("22:33:44:55:66:77")
    );
    assert_eq!(app.config().bt_last_name.as_deref(), Some("Live KB"));

    app.bt.shutdown(Duration::from_secs(2));
    stop_test_app(app, root);
}
