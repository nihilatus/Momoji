use super::*;
use crate::app::tests::{stop_test_app, test_app};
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
