use super::*;
use crate::app::tests::{ctrl_stroke, stop_test_app, test_app};
use crate::kernel::KeyCode;

#[test]
fn backspace_and_forward_delete_capture_single_cluster_phantom_gap() {
    let (mut app, root) = test_app("phantom_delete_clusters");
    let initial = "あか\u{3099}🇯🇵い";
    app.doc_buffer_mut().set_text(initial, None, true);
    let after_nfd = "あか\u{3099}".len();
    app.doc_buffer_mut().move_cursor(after_nfd, false);

    // Mid-document Backspace deletes NFD cluster "か\u{3099}" and keeps tail anchored
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "あ🇯🇵い");
    let gap = app.phantom_gap().expect("phantom gap after backspace");
    assert_eq!(gap.anchor_byte, "あ".len());
    assert_eq!(gap.hidden_text, "か\u{3099}");
    assert!(!gap.cursor_at_gap_end);

    // Consecutive ForwardDelete deletes flag cluster "🇯🇵" and merges into the same gap
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "あい");
    let gap = app.phantom_gap().expect("phantom gap after forward delete");
    assert_eq!(gap.anchor_byte, "あ".len());
    assert_eq!(gap.hidden_text, "か\u{3099}🇯🇵");
    assert!(gap.cursor_at_gap_end);

    // Deleting the final cluster leaves no tail, so phantom gap clears
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "あ");
    assert!(app.phantom_gap().is_none());

    // Backspace at document end also clears phantom gap
    app.doc_buffer_mut().set_text("あいう", None, true);
    app.doc_buffer_mut().move_cursor("あ".len(), false);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete));
    assert!(app.phantom_gap().is_some());
    let end = app.doc_buffer().to_string_full().len();
    app.doc_buffer_mut().move_cursor(end, false);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
    assert!(app.phantom_gap().is_none());

    // Deleting a newline clears phantom gap
    app.doc_buffer_mut().set_text("あ\nい", None, true);
    app.doc_buffer_mut().move_cursor("あ\n".len(), false);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
    assert_eq!(app.doc_buffer().to_string_full(), "あい");
    assert!(app.phantom_gap().is_none());

    // Deleting an active selection clears phantom gap
    app.doc_buffer_mut().set_text("あいう", None, true);
    app.doc_buffer_mut().move_cursor("あ".len(), false);
    app.doc_buffer_mut().move_cursor("あい".len(), true);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
    assert_eq!(app.doc_buffer().to_string_full(), "あう");
    assert!(app.phantom_gap().is_none());

    stop_test_app(app, root);
}

#[test]
fn menu_passthrough_direct_edits_return_force_full() {
    let (mut app, root) = test_app("menu_passthrough_force_full");
    app.doc_buffer_mut().set_text("あい", None, true);
    app.doc_buffer_mut().move_cursor(0, false);

    // Down arrow with the menu open: the menu closes in memory,
    // so the repaint must be ForceFull (no menu ghosting).
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());

    // Backspace at the document head (a no-op direct edit) with
    // the menu open likewise forces a full repaint.
    app.doc_buffer_mut().move_cursor(0, false);
    app.set_menu_open(true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::ForceFull
    );
    assert!(!app.menu_open());
    assert_eq!(app.doc_buffer().to_string_full(), "あい");

    stop_test_app(app, root);
}

#[test]
fn ime_not_handled_keys_do_not_edit_document_during_composition() {
    use crate::ime::ImePhase;

    let (mut app, root) = test_app("ime_not_handled_no_leak");
    app.update_config(|cfg| cfg.ime.native_mode = true);
    let mid_cursor = "あ".len();
    app.doc_buffer_mut().set_text("あいう", None, true);
    app.doc_buffer_mut().move_cursor(mid_cursor, false);

    // Enter PreEdit composition with 'a'.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.ime.phase(), ImePhase::PreEdit);

    for key in [
        KeyCode::Tab,
        KeyCode::ForwardDelete,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ] {
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(key)),
            RefreshMode::None,
            "PreEdit must swallow {key:?}"
        );
        assert_eq!(app.ime.phase(), ImePhase::PreEdit, "key={key:?}");
        assert_eq!(app.doc_buffer().to_string_full(), "あいう", "key={key:?}");
        assert_eq!(app.doc_buffer().cursor(), mid_cursor, "key={key:?}");
    }

    // Enter CandidateBar via Down arrow (or Space then Down).
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);

    for key in [
        KeyCode::ForwardDelete,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ] {
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(key)),
            RefreshMode::None,
            "CandidateBar must swallow {key:?}"
        );
        assert_eq!(app.ime.phase(), ImePhase::CandidateBar, "key={key:?}");
        assert_eq!(app.doc_buffer().to_string_full(), "あいう", "key={key:?}");
        assert_eq!(app.doc_buffer().cursor(), mid_cursor, "key={key:?}");
    }
    // Tab is handled by IME in CandidateBar (cycles candidates), never inserts \u{3000}.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.ime.phase(), ImePhase::CandidateBar);
    assert_eq!(app.doc_buffer().to_string_full(), "あいう");
    assert_eq!(app.doc_buffer().cursor(), mid_cursor);

    // Return to Idle via Escape (convert -> preedit -> idle).
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
    assert_eq!(app.ime.phase(), ImePhase::Idle);

    // Once Idle, direct-edit keys still work normally.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "あ\u{3000}いう");
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "あ\u{3000}う");
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Home)),
        RefreshMode::FastDu
    );
    assert_eq!(app.doc_buffer().cursor(), 0);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::End)),
        RefreshMode::FastDu
    );
    assert_eq!(app.doc_buffer().cursor(), "あ\u{3000}う".len());

    stop_test_app(app, root);
}

#[test]
fn deleting_ruby_span_or_base_char_bypasses_phantom_gap() {
    let (mut app, root) = test_app("phantom_ruby_bypass");

    // Backspace removing last base char inside a Ruby span leaves phantom_gap == None.
    let raw = "前｜漢字《かんじ》後";
    app.doc_buffer_mut()
        .set_text(raw, Some("前｜漢字《かんじ》".len()), true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "前｜漢《かんじ》後");
    assert!(app.phantom_gap().is_none());

    // Backspace removing the whole remaining single-char Ruby span also bypasses phantom gap.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "前後");
    assert!(app.phantom_gap().is_none());

    // ForwardDelete into a Ruby span also bypasses phantom gap.
    app.doc_buffer_mut().set_text(raw, Some("前".len()), true);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), "前｜字《かんじ》後");
    assert!(app.phantom_gap().is_none());

    stop_test_app(app, root);
}

#[test]
fn editor_key_caps_delegates_ime_classification_to_engine() {
    use crate::app::keymap::{resolve_key, InputContext, KeyDecision};

    let (app, root) = test_app("editor_key_caps_ime_engine");
    let ctrl_space = ctrl_stroke(KeyCode::Space);
    let toggle_caps = app.editor_key_caps(ctrl_space);
    assert!(toggle_caps.ime_mode_toggle_key);
    assert!(toggle_caps.ime_control_key);
    assert_eq!(
        resolve_key(InputContext::Editor, toggle_caps, ctrl_space),
        KeyDecision::RouteToIme
    );

    let ctrl_u = ctrl_stroke(KeyCode::U);
    let idle_caps = app.editor_key_caps(ctrl_u);
    assert!(!idle_caps.ime_mode_toggle_key);
    assert!(idle_caps.ime_control_key);
    assert_eq!(
        resolve_key(InputContext::Editor, idle_caps, ctrl_u),
        KeyDecision::Ignore
    );

    let plain_a = HardwareKeyStroke::simple(KeyCode::A);
    let plain_caps = app.editor_key_caps(plain_a);
    assert!(!plain_caps.ime_mode_toggle_key);
    assert!(!plain_caps.ime_control_key);

    stop_test_app(app, root);
}
