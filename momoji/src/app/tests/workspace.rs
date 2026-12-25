use super::super::*;
use super::*;

#[test]
fn same_draft_secondary_cursor_translates_through_head_and_tail_edits() {
    use crate::kernel::KeyCode;

    let (mut app, root) = test_app("split_same_doc_two_edits");
    let initial = format!("{}MID{}", "a".repeat(50), "b".repeat(50));
    app.doc_buffer_mut().set_text(&initial, None, true);
    app.update_config(|config| config.ime.japanese_mode = false);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
        RefreshMode::ForceFull
    );
    // Secondary cursor sits mid-file with an anchor at the "MID" start.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().move_cursor(50, false);
    app.doc_buffer_mut().move_cursor(53, true);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.workspace.active_pane, PaneId::Primary);

    // Two direct buffer edits (head + tail) with no per-edit pane
    // sync: one merged bounding-box translation would clamp the
    // mid-file secondary cursor back to the file start.
    app.doc_buffer_mut().move_cursor(0, false);
    assert!(app.doc_buffer_mut().insert("XX"));
    let tail = app.doc_buffer().byte_len();
    app.doc_buffer_mut().move_cursor(tail, false);
    assert!(app.doc_buffer_mut().insert("YY"));

    app.workspace.sync_pane_with_document(PaneId::Secondary);
    let secondary = app.pane(PaneId::Secondary);
    assert_eq!(secondary.cursor, 55, "only the head insert shifts it");
    assert_eq!(secondary.selection_anchor, Some(52));
    assert!(app.doc_buffer().text().starts_with("XX"));
    assert!(app.doc_buffer().text().ends_with("YY"));

    stop_test_app(app, root);
}

#[test]
fn same_draft_dual_panes_keep_independent_cursors_translated_through_edits() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("split_same_doc_cursors");
    // NFD kana cluster must survive translation at grapheme boundaries.
    let initial = "あか\u{3099}うえおかきくけこ";
    app.doc_buffer_mut().set_text(initial, None, true);
    app.update_config(|config| config.ime.japanese_mode = false);

    // Ctrl+E opens split in same-draft dual view.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
        RefreshMode::ForceFull
    );
    assert!(app.workspace.is_split());
    assert_eq!(app.workspace.active_pane, PaneId::Primary);
    assert_eq!(
        app.pane(PaneId::Secondary).document_id,
        app.pane(PaneId::Primary).document_id
    );
    assert_eq!(app.workspace.documents.len(), 1);

    // Secondary: cursor after the NFD cluster, selection over "う".
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.workspace.active_pane, PaneId::Secondary);
    let after_nfd = "あか\u{3099}".len();
    let after_u = "あか\u{3099}う".len();
    app.doc_buffer_mut().move_cursor(after_nfd, false);
    app.doc_buffer_mut().move_cursor(after_u, true);
    assert_eq!(
        app.doc_buffer().selection_range(),
        Some((after_nfd, after_u))
    );

    // Back to primary: primary cursor restored at document end.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.workspace.active_pane, PaneId::Primary);
    assert_eq!(app.doc_buffer().cursor(), initial.len());

    // Primary inserts "a" at the head via a real keystroke: the
    // secondary pane's saved cursor/selection shift right by one byte
    // eagerly (wrapper sync), staying on grapheme boundaries.
    app.doc_buffer_mut().move_cursor(0, false);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), format!("a{initial}"));
    let secondary = app.pane(PaneId::Secondary);
    assert_eq!(
        secondary.cursor,
        after_u + 1,
        "secondary cursor shifted by insert"
    );
    assert_eq!(secondary.selection_anchor, Some(after_nfd + 1));

    // Primary deletes "あ" forward: secondary positions shift back.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
        RefreshMode::QualityGc16
    );
    let expected_text = "aか\u{3099}うえおかきくけこ";
    assert_eq!(app.doc_buffer().text(), expected_text);
    let secondary = app.pane(PaneId::Secondary);
    let expected_cursor = "aか\u{3099}う".len();
    let expected_anchor = "aか\u{3099}".len();
    assert_eq!(secondary.cursor, expected_cursor);
    assert_eq!(secondary.selection_anchor, Some(expected_anchor));
    // No non-boundary drift: snap is identity at both positions.
    assert_eq!(
        app.doc_buffer()
            .snap_position_to_cluster_boundary(secondary.cursor),
        secondary.cursor
    );

    // Switching back restores the translated cursor AND selection.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), expected_cursor);
    assert_eq!(
        app.doc_buffer().selection_range(),
        Some((expected_anchor, expected_cursor))
    );

    // Editing in secondary at the head now translates primary's cursor:
    // primary was left at byte 1 (after "a"); insertion at 0 pushes it to 2.
    app.doc_buffer_mut().move_cursor(0, false);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
    assert_eq!(app.pane(PaneId::Primary).cursor, 2);
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), 2);
    assert!(app.doc_buffer().text().starts_with("b"));

    stop_test_app(app, root);
}

#[test]
fn secondary_opening_same_draft_id_shares_one_document_instance() {
    let (mut app, root) = test_app("split_brain_guard");
    let primary_id = app.current_draft_id().to_string();
    let primary_doc = app.active_document_id();
    app.drafts.save_draft("other.txt", "別の原稿").unwrap();

    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    // Re-opening the primary draft in the secondary pane must not load
    // a second buffer for the same draft_id.
    assert!(app.set_pane_document(PaneId::Secondary, &primary_id, false));
    assert_eq!(app.workspace.documents.len(), 1);
    assert_eq!(app.pane(PaneId::Secondary).document_id, primary_doc);

    // A distinct draft gets its own document...
    assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
    assert_eq!(app.workspace.documents.len(), 2);
    assert_ne!(app.pane(PaneId::Secondary).document_id, primary_doc);

    // ...and switching back shares (and closes) instead of duplicating.
    assert!(app.set_pane_document(PaneId::Secondary, &primary_id, false));
    assert_eq!(app.workspace.documents.len(), 1);
    assert_eq!(app.pane(PaneId::Secondary).document_id, primary_doc);

    // An edit made through the secondary pane is the primary's text.
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().insert("共有確認");
    app.mark_doc_dirty();
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::QualityGc16
    );
    assert!(app.doc_buffer().text().contains("共有確認"));
    assert_eq!(
        app.workspace
            .documents
            .iter()
            .filter(|d| d.draft_id == primary_id)
            .count(),
        1
    );

    stop_test_app(app, root);
}

#[test]
fn dual_dirty_documents_save_on_ctrl_s_and_background_worker_rotates() {
    use crate::kernel::KeyCode;

    let (mut app, root, primary_id, other_id) = open_dual_dirty_app("dual_ctrl_s");
    let primary_path = root.root().join("drafts").join(&primary_id);
    let other_path = root.root().join("drafts").join(&other_id);
    assert!(app.document_by_draft_id(&primary_id).unwrap().is_dirty());
    assert!(app.document_by_draft_id(&other_id).unwrap().is_dirty());

    // Ctrl+S flushes ALL dirty open documents.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::S)),
        RefreshMode::QualityGc16
    );
    assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P");
    assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS");
    assert!(!app.document_by_draft_id(&primary_id).unwrap().is_dirty());
    assert!(!app.document_by_draft_id(&other_id).unwrap().is_dirty());

    // Background autosave: single in-flight job, then rotation.
    app.enable_async_autosave();
    app.doc_buffer_mut().insert("2");
    app.mark_doc_dirty();
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().insert("2");
    app.mark_doc_dirty();
    let past = Instant::now() - AUTOSAVE_INTERVAL;
    for doc in &mut app.workspace.documents {
        doc.set_dirty_since_for_test(Some(past));
    }
    app.tick_timers(); // submits the first dirty document
    app.drain_in_flight_save();
    let primary_saved = fs::read_to_string(&primary_path).unwrap() == "P2";
    let other_saved = fs::read_to_string(&other_path).unwrap() == "other-baseS2";
    assert!(
        primary_saved ^ other_saved,
        "exactly one document per background job (primary={primary_saved}, other={other_saved})"
    );

    app.tick_timers(); // rotates to the remaining dirty document
    app.drain_in_flight_save();
    assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P2");
    assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS2");
    assert!(!app.any_document_dirty());

    stop_test_app(app, root);
}

#[test]
fn dual_dirty_confirm_exit_blocks_on_any_save_failure_then_second_confirm_exits() {
    use crate::hardware::KoboHardware;
    use crate::ui::MenuTouchAction;

    let (mut app, root, primary_id, other_id) = open_dual_dirty_app("dual_confirm_exit");
    let mut hw = KoboHardware::detect();
    let primary_path = root.root().join("drafts").join(&primary_id);
    let other_path = root.root().join("drafts").join(&other_id);
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{other_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();

    app.menu.open = true;
    let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
    assert_eq!(refresh, RefreshMode::ForceFull);
    assert!(!app.exit_requested());
    assert!(app.exit_save_failure_confirmed());
    // The healthy document was still saved; the blocked one stays dirty.
    assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P");
    assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-base");
    let other = app.document_by_draft_id(&other_id).unwrap();
    assert!(other.is_dirty());
    assert!(other.save_error_notice().is_some());

    fs::remove_dir(&blocker).unwrap();
    app.menu.open = true;
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw),
        RefreshMode::None
    );
    assert!(app.exit_requested());
    assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS");

    stop_test_app(app, root);
}

#[test]
fn single_mode_switch_drops_boot_draft_and_ctrl_e_reopens_current_draft() {
    use crate::hardware::KoboHardware;
    use crate::kernel::KeyCode;
    use crate::ui::MenuTouchAction;

    let (mut app, root) = test_app("single_mode_evict_boot");
    let boot_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "別原稿").unwrap();
    let mut hw = KoboHardware::detect();

    app.menu.open = true;
    assert_eq!(
        app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        ),
        RefreshMode::ForceFull
    );
    // Review P0-2: the hidden secondary pane must not pin the boot
    // draft in single mode.
    assert_eq!(
        app.workspace.documents.len(),
        1,
        "boot draft must be evicted"
    );
    assert_eq!(app.current_draft_id(), "other.txt");
    assert!(app.document_by_draft_id(&boot_id).is_none());

    // Ctrl+E opens same-draft dual view on the *current* draft.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
        RefreshMode::ForceFull
    );
    assert!(app.workspace.is_split());
    assert_eq!(app.workspace.documents.len(), 1);
    assert_eq!(
        app.pane(PaneId::Secondary).document_id,
        app.pane(PaneId::Primary).document_id
    );
    assert_eq!(
        app.document(app.pane(PaneId::Secondary).document_id)
            .unwrap()
            .draft_id,
        "other.txt"
    );

    stop_test_app(app, root);
}

#[test]
fn saved_state_dirty_doc_does_not_block_background_rotation() {
    let (mut app, root) = test_app("bg_saved_state_clear");
    app.drafts.save_draft("other.txt", "other-base").unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));

    // Primary undone back to its saved content: dirty but saved-state.
    app.doc_buffer_mut().insert("tmp");
    app.mark_doc_dirty();
    assert!(app.doc_buffer_mut().undo());
    app.mark_doc_dirty();
    let primary_doc = app.active_document_id();
    assert!(app.document(primary_doc).unwrap().is_saved_state());
    assert!(app.document(primary_doc).unwrap().is_dirty());

    // Secondary genuinely modified.
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().insert("S");
    app.mark_doc_dirty();

    app.enable_async_autosave();
    let past = Instant::now() - AUTOSAVE_INTERVAL;
    for doc in &mut app.workspace.documents {
        doc.set_dirty_since_for_test(Some(past));
    }
    app.tick_timers();
    assert!(
        app.save_worker_is_busy(),
        "genuinely edited document must go to the background worker"
    );
    app.drain_in_flight_save();
    assert_eq!(
        fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
        "other-baseS"
    );
    assert!(!app.document(primary_doc).unwrap().is_dirty());

    stop_test_app(app, root);
}

#[test]
fn toggling_split_off_blocks_when_distinct_secondary_save_fails() {
    let (mut app, root, _primary_id, other_id) = open_dual_dirty_app("dual_toggle_block");
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{other_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();

    // Active pane is Primary; secondary is distinct+dirty and its save
    // fails, so Ctrl+E must not close the split (no data loss).
    assert_eq!(app.toggle_split_screen(), RefreshMode::QualityGc16);
    assert!(app.workspace.is_split());

    fs::remove_dir(&blocker).unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(!app.workspace.is_split());
    assert_eq!(app.workspace.active_pane, PaneId::Primary);
    assert_eq!(app.workspace.documents.len(), 1);
    assert!(app
        .document_by_draft_id(&other_id)
        .is_none_or(|d| !d.is_dirty()));

    stop_test_app(app, root);
}

#[test]
fn read_only_pane_blocks_edits_but_allows_navigation_and_copy() {
    use crate::ime::ImePhase;
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("read_only_pane");
    app.drafts
        .save_draft("other.txt", "読専本文です\n第二行です")
        .unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
    let secondary_doc = app.pane(PaneId::Secondary).document_id;
    app.set_document_read_only(secondary_doc, true);
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    assert!(app.active_document().is_read_only());
    let original = app.doc_buffer().to_string_full();
    app.clipboard = "貼付".to_string();

    // IME romaji start is discarded, no composition lingers.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(app.doc_buffer().to_string_full(), original);
    assert_eq!(app.ime.phase(), ImePhase::Idle);
    assert!(app
        .status_notice()
        .is_some_and(|n| n.contains("読み取り専用")));

    // Enter (IME commit), Backspace and Tab are all blocked.
    for key in [KeyCode::Enter, KeyCode::Backspace, KeyCode::Tab] {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
        assert_eq!(app.doc_buffer().to_string_full(), original, "{key:?}");
        assert!(app
            .status_notice()
            .is_some_and(|n| n.contains("読み取り専用")));
    }

    // Direct english-mode commit is blocked too.
    app.update_config(|config| config.ime.japanese_mode = false);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
    assert_eq!(app.doc_buffer().to_string_full(), original);

    // Cut / paste / undo / redo are blocked; clipboard untouched.
    for key in [KeyCode::X, KeyCode::V, KeyCode::Z, KeyCode::Y] {
        app.handle_key_stroke(ctrl_stroke(key));
        assert_eq!(app.doc_buffer().to_string_full(), original, "{key:?}");
        assert_eq!(app.clipboard, "貼付");
        assert!(app
            .status_notice()
            .is_some_and(|n| n.contains("読み取り専用")));
    }

    // Cursor movement, paging keys and copy remain available.
    let end = original.len();
    assert_eq!(app.doc_buffer().cursor(), end);
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Home));
    assert_eq!(app.doc_buffer().cursor(), "読専本文です\n".len());
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::C)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.clipboard, "第二行です");
    assert_eq!(app.doc_buffer().to_string_full(), original);
    assert!(!app.active_document().is_dirty());

    // The writable primary pane still edits normally.
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::QualityGc16
    );
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
    assert!(app.doc_buffer().text().contains('b'));
    assert!(app.doc_dirty());

    stop_test_app(app, root);
}

#[test]
fn split_touch_tap_switches_focus_without_paging_and_pages_active_pane() {
    use crate::hardware::KoboHardware;
    use crate::kernel::{KeyCode, WritingDirection};

    let (mut app, root) = test_app("split_touch_routing");
    let long_primary = "primary ".repeat(400);
    let long_other = "secondary ".repeat(400);
    app.doc_buffer_mut()
        .set_text(long_primary.clone(), None, true);
    app.drafts.save_draft("other.txt", &long_other).unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));

    // Render once so both pane viewports have real page metrics.
    let fb = crate::display::NullDisplay;
    app.render_and_flush(&fb, RefreshMode::ForceFull);

    let (lw, lh) = app
        .config()
        .orientation
        .logical_size(app.native_size().0, app.native_size().1);
    let geometry = crate::ui::compute_split_geometry(lw, lh, WritingDirection::VerticalRl);
    let mut hw = KoboHardware::detect();

    // Tap the inactive (secondary, left in vertical-RL) pane centre:
    // focus switches, neither pane pages.
    let secondary_before = (
        app.pane(PaneId::Secondary)
            .viewport
            .last_displayed_start_unit,
        app.pane(PaneId::Secondary).viewport.manual_start_unit,
    );
    let primary_before = (
        app.pane(PaneId::Primary).viewport.last_displayed_start_unit,
        app.pane(PaneId::Primary).viewport.manual_start_unit,
    );
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        geometry.secondary.center_x(),
        geometry.secondary.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.workspace.active_pane, PaneId::Secondary);
    assert_eq!(
        (
            app.pane(PaneId::Secondary)
                .viewport
                .last_displayed_start_unit,
            app.pane(PaneId::Secondary).viewport.manual_start_unit,
        ),
        secondary_before,
        "focus tap must not page the secondary"
    );
    assert_eq!(
        (
            app.pane(PaneId::Primary).viewport.last_displayed_start_unit,
            app.pane(PaneId::Primary).viewport.manual_start_unit,
        ),
        primary_before,
        "focus tap must not page the primary"
    );

    // Tap the active secondary's page-next zone (left 28% in vertical):
    // only the secondary pages.
    let zone_x = geometry.secondary.left + geometry.secondary.width() * 0.1;
    let zone_y = geometry.secondary.center_y();
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        zone_x,
        zone_y,
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::QualityGc16
    );
    assert_ne!(
        app.pane(PaneId::Secondary).viewport.manual_start_unit,
        secondary_before.1,
        "active-pane zone tap pages the secondary"
    );
    assert_eq!(
        app.pane(PaneId::Primary).viewport.manual_start_unit,
        primary_before.1,
        "active-pane zone tap leaves the primary alone"
    );
    let _ = KeyCode::A;

    stop_test_app(app, root);
}
