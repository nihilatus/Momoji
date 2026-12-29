use super::super::*;
use super::*;
use crate::app::persistence::FlushOptions;

#[test]
fn ctrl_g_outline_lifecycle_and_focus_rules() {
    use crate::ime::ImePhase;
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("outline_lifecycle");
    let doc = "# 一\n本文一\n# 二\n本文二\n# 三\n本文三";
    app.doc_buffer_mut().set_text(doc, None, true);
    app.update_config(|config| config.ime.native_mode = false);

    // Closed -> open + focused, selecting the cursor's chapter (# 三).
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    assert!(app.outline_open());
    assert!(app.outline_focused());
    assert_eq!(app.outline_entries().len(), 3);
    assert_eq!(app.outline_selected_index(), 2);

    // Navigation moves only the selection; typing is swallowed.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Up)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.outline_selected_index(), 1);
    for key in [KeyCode::A, KeyCode::X, KeyCode::Tab, KeyCode::Backspace] {
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(key)),
            RefreshMode::None,
            "outline-focused {key:?} must not leak into the editor"
        );
        assert_eq!(app.doc_buffer().to_string_full(), doc);
        assert_eq!(app.ime.phase(), ImePhase::Idle);
    }

    // Enter jumps the editor cursor to the heading's start_byte
    // and returns focus to the editor (outline stays open).
    let heading_two_at = doc.find("# 二").unwrap();
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert!(app.outline_open());
    assert!(!app.outline_focused());
    assert_eq!(app.doc_buffer().cursor(), heading_two_at);
    assert!(app.viewport().manual_start_unit().is_none());

    // Editor typing works again while the outline stays open
    // (move to the heading line end first so the '#' survives).
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::End)),
        RefreshMode::FastDu
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
        RefreshMode::QualityGc16
    );
    assert!(app.doc_buffer().to_string_full().contains("# 二a"));

    // Ctrl+G from the editor refocuses the outline and re-syncs
    // the selection to the cursor's heading.
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
    assert!(app.outline_focused());
    assert_eq!(app.outline_selected_index(), 1);

    // Escape returns focus to the editor without closing.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::QualityGc16
    );
    assert!(app.outline_open());
    assert!(!app.outline_focused());

    // Ctrl+W toggles Outline <-> Primary editor focus.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert!(app.outline_focused());
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert!(!app.outline_focused());
    assert!(app.outline_open());

    // Ctrl+G from the editor focuses; again from the outline closes.
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
    assert!(app.outline_focused());
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    assert!(!app.outline_open());
    assert!(!app.outline_focused());

    stop_test_app(app, root);
}

#[test]
fn outline_enter_jump_uses_start_byte_across_lone_cr() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("outline_cr_bridge");
    // Lone '\r' inside a paragraph: ParagraphTree keeps one
    // paragraph (split at '\n' only) while layout caches split
    // further; the jump must bridge via start_byte, not para_idx.
    let doc = "# 一\r本文一は\r本文です\n# 二\n本文二\n# 三\n本文三";
    app.doc_buffer_mut().set_text(doc, None, true);
    // Park the cursor inside the first (CR-laden) paragraph.
    let inside = doc.find("本文一は").unwrap();
    app.doc_buffer_mut().move_cursor(inside, false);

    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    assert_eq!(app.outline_selected_index(), 0);
    assert_eq!(app.outline_entries().len(), 3);
    assert_eq!(
        app.outline_entries()[1].start_byte,
        doc.find("# 二").unwrap()
    );
    assert_eq!(
        app.outline_entries()[1].para_idx,
        crate::writer::TreeParaIdx(1)
    );

    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), doc.find("# 二").unwrap());
    assert_eq!(app.doc_buffer().to_string_full(), doc);
    assert!(!app.outline_focused());

    stop_test_app(app, root);
}

#[test]
fn outline_alt_arrows_move_sections_and_respect_guards() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    let (mut app, root) = test_app("outline_alt_move");
    let original = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                    # 第二章\n本文二\n# 第三章\n本文三";
    app.doc_buffer_mut().set_text(original, None, true);
    app.update_config(|config| config.ime.native_mode = false);

    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    // Cursor starts in # 第三章; its section moves up twice by
    // Alt+Up with the selection following it (never degenerating
    // into the editor's single-paragraph move).
    assert_eq!(app.outline_selected_index(), 4);
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Up)),
        RefreshMode::QualityGc16
    );
    assert!(app.doc_buffer().to_string_full().starts_with("# 第一章"));
    assert_eq!(app.outline_selected_index(), 3);
    assert!(app.doc_dirty());
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Up)),
        RefreshMode::QualityGc16
    );
    let after_two_ups = "# 第三章\n本文三\n# 第一章\n本文一\n## 1-1\n本文1-1\n\
                         ## 1-2\n本文1-2\n# 第二章\n本文二";
    assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);
    assert_eq!(app.outline_selected_index(), 0);
    // Already first: no-op.
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Up)),
        RefreshMode::None
    );
    assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);
    // Alt+Down swaps back below the first chapter's whole subtree.
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    // # 第三章 now sits below # 第一章's whole subtree (its
    // sub-headings occupy outline indices 1 and 2).
    assert_eq!(app.outline_selected_index(), 3);

    // Draft-focus mode blocks chapter moves.
    app.update_config(|config| config.draft_focus_mode = true);
    let before = app.doc_buffer().to_string_full();
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Down)),
        RefreshMode::None
    );
    assert_eq!(app.doc_buffer().to_string_full(), before);
    app.update_config(|config| config.draft_focus_mode = false);

    // Read-only blocks with the shared notice.
    app.set_active_document_read_only(true);
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), before);
    assert_eq!(app.status_notice(), Some(READ_ONLY_NOTICE));
    app.set_active_document_read_only(false);

    // One Ctrl+Z in the editor undoes exactly one chapter move.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);

    stop_test_app(app, root);
}

#[test]
fn outline_alt_down_to_trailing_newline_last_chapter_follows_selection() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    // Regression (Phase 4B review P0): the document ends with
    // '\n', so the last chapter's section includes the terminal
    // empty paragraph; Alt+Down onto it must keep the outline
    // selection on the moved heading.
    let (mut app, root) = test_app("outline_alt_down_last");
    let original = "# 第一章\n本文一\n# 第二章\n本文二\n";
    app.doc_buffer_mut().set_text(original, None, true);

    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    // Cursor ends in # 第二章; go up to # 第一章, then move it down.
    assert_eq!(app.outline_selected_index(), 1);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Up)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.outline_selected_index(), 0);
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::Down)),
        RefreshMode::QualityGc16
    );
    assert_eq!(
        app.doc_buffer().to_string_full(),
        "# 第二章\n本文二\n# 第一章\n本文一\n"
    );
    assert_eq!(app.outline_entries()[1].title, "第一章");
    assert_eq!(
        app.outline_selected_index(),
        1,
        "selection must follow the moved # 第一章 heading"
    );
    assert!(app.outline_focused());

    stop_test_app(app, root);
}

#[test]
fn outline_focused_ctrl_o_and_ctrl_l_still_switch_screen() {
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;

    let (mut app, root) = test_app("outline_ctrl_ol");
    app.doc_buffer_mut()
        .set_text("# 一\n本文一\n# 二\n本文二", None, true);
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    assert!(app.outline_focused());

    // Ctrl+O rotated while the outline is focused: screen
    // orientation changes and the outline stays open + focused.
    let before_orientation: ScreenOrientation = app.config().orientation;
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(crate::kernel::KeyCode::O)),
        RefreshMode::ForceFull
    );
    assert_ne!(app.config().orientation, before_orientation);
    assert!(app.outline_open());
    assert!(app.outline_focused());

    // Ctrl+L toggles writing direction the same way.
    let before_direction = app.config().direction;
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(crate::kernel::KeyCode::L)),
        RefreshMode::ForceFull
    );
    assert_ne!(app.config().direction, before_direction);
    assert_eq!(
        app.config().direction,
        match before_direction {
            WritingDirection::VerticalRl => WritingDirection::Horizontal,
            WritingDirection::Horizontal => WritingDirection::VerticalRl,
        }
    );
    assert!(app.outline_open());
    assert!(app.outline_focused());
    // The manuscript is untouched by either shortcut.
    assert_eq!(
        app.doc_buffer().to_string_full(),
        "# 一\n本文一\n# 二\n本文二"
    );

    stop_test_app(app, root);
}

#[test]
fn outline_and_split_are_mutually_exclusive_with_save_guard() {
    use crate::kernel::KeyCode;

    let (mut app, root, _primary_id, other_id) = open_dual_dirty_app("outline_mutex");
    let blocker = root
        .root()
        .join("drafts")
        .join(format!("{other_id}.tmp.save"));
    fs::create_dir(&blocker).unwrap();
    // Distinct dirty secondary cannot save: opening the outline
    // must not close the split or drop that document.
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
    assert!(app.workspace.is_split());
    assert!(!app.outline_open());
    assert!(app
        .document_by_draft_id(&other_id)
        .is_some_and(|d| d.is_dirty()));

    fs::remove_dir(&blocker).unwrap();
    assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
    assert!(app.outline_open());
    assert!(!app.workspace.is_split());
    assert_eq!(app.active_pane_id(), PaneId::Primary);
    assert_eq!(app.workspace.documents().len(), 1);

    // Ctrl+E auto-closes the outline with same-draft dual view.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
        RefreshMode::ForceFull
    );
    assert!(app.workspace.is_split());
    assert!(!app.outline_open());
    assert!(!app.outline_focused());
    assert_eq!(app.active_pane_id(), PaneId::Primary);
    assert_eq!(
        app.pane(PaneId::Secondary).document_id(),
        app.pane(PaneId::Primary).document_id()
    );

    stop_test_app(app, root);
}

#[test]
fn ctrl_b_opens_readonly_bak_diff_and_handles_missing_bak() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};

    // --- Missing .bak first: notice, no mode change, no error. ---
    let (mut app, root) = test_app("ctrl_b_missing_bak");
    let missing_primary = app.current_draft_id().to_string();
    app.doc_buffer_mut()
        .set_text("基準行\n本文です\n末尾行", Some(0), true);
    assert!(!root
        .root()
        .join("drafts")
        .join(format!("{missing_primary}.bak"))
        .exists());
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::QualityGc16
    );
    assert!(!app.workspace.is_split());
    assert!(!app.is_split_diff_active());
    assert_eq!(app.workspace.documents().len(), 1);
    assert_eq!(app.status_notice(), Some("バックアップ(.bak)がありません"));
    assert_eq!(
        app.doc_buffer().to_string_full(),
        "基準行\n本文です\n末尾行"
    );

    // The same holds while the outline is focused (mode preserved).
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    assert!(app.outline_open());
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::QualityGc16
    );
    assert!(app.outline_open());
    assert!(!app.workspace.is_split());

    // Review P1 (menu path): ToggleSplitDiff from the open menu
    // closes the menu with ForceFull even when the backup is
    // missing, so the notice reaches the status bar.
    {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;
        let mut hw = KoboHardware::detect();
        app.set_menu_open(true);
        app.set_active_tab(MenuTab::Draft);
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
            RefreshMode::ForceFull
        );
        assert!(!app.menu_open());
        assert_eq!(app.status_notice(), Some("バックアップ(.bak)がありません"));
        assert!(app.outline_open(), "missing .bak keeps the current mode");
        assert!(!app.workspace.is_split());
    }

    // Once the .bak appears, Ctrl+B from the outline closes it and
    // opens the read-only comparison.
    fs::write(
        root.root()
            .join("drafts")
            .join(format!("{missing_primary}.bak")),
        "基準行\n旧本文です\n末尾行",
    )
    .unwrap();
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(!app.outline_open());
    assert!(app.is_split_diff_active());
    stop_test_app(app, root);

    // --- Existing .bak: read-only Secondary, never written back. ---
    let (mut app, root) = test_app("ctrl_b_bak_diff");
    let primary_id = app.current_draft_id().to_string();
    let primary_path = root.root().join("drafts").join(&primary_id);
    let bak_path = root.root().join("drafts").join(format!("{primary_id}.bak"));
    let bak_text = "基準行\n旧本文です\n末尾行";
    let primary_text = "基準行\n新本文です\n追加行\n末尾行";
    fs::write(&bak_path, bak_text).unwrap();
    app.doc_buffer_mut().set_text(primary_text, Some(0), true);
    app.set_document_dirty(app.active_document_id(), true);
    app.update_config(|config| config.ime.native_mode = false);
    let primary_doc_id = app.active_document_id();

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(app.workspace.is_split());
    assert!(app.is_split_diff_active());
    assert_eq!(app.active_pane_id(), PaneId::Primary);
    let secondary_doc_id = app.pane(PaneId::Secondary).document_id();
    assert_ne!(secondary_doc_id, primary_doc_id);
    let secondary = app.document(secondary_doc_id).unwrap();
    assert_eq!(secondary.draft_id, format!("{primary_id}.bak"));
    assert!(secondary.is_read_only());
    assert_eq!(secondary.buffer.to_string_full(), bak_text);
    assert_eq!(app.workspace.documents().len(), 2);
    // The shared-instance guard: exactly one document per draft_id.
    assert_eq!(
        app.workspace
            .documents()
            .iter()
            .filter(|d| d.draft_id == primary_id)
            .count(),
        1
    );

    let hunks = app.split_diff_hunks().to_vec();
    assert_eq!(
        hunks.iter().map(|h| h.kind).collect::<Vec<_>>(),
        vec![
            crate::writer::DiffKind::Equal,
            crate::writer::DiffKind::Modified,
            crate::writer::DiffKind::Equal,
        ]
    );

    // Editing in the read-only Secondary is blocked with the shared
    // notice and leaves its text untouched.
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    let before = app.doc_buffer().to_string_full();
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
    assert_eq!(app.doc_buffer().to_string_full(), before);
    assert_eq!(app.status_notice(), Some(READ_ONLY_NOTICE));

    // A flush saves the writable Primary but never writes the .bak
    // document back to either file.
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::QualityGc16
    );
    assert!(app.flush_all_dirty(FlushOptions::forced(false)));
    assert_eq!(fs::read_to_string(&primary_path).unwrap(), primary_text);
    assert_eq!(fs::read_to_string(&bak_path).unwrap(), bak_text);

    // Ctrl+B in a distinct-document split just toggles diff mode.
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(app.workspace.is_split());
    assert!(!app.is_split_diff_active());
    assert_eq!(
        app.pane(PaneId::Secondary).document_id(),
        secondary_doc_id,
        "toggling diff off keeps the comparison document open"
    );
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(app.is_split_diff_active());

    // Closing split releases the .bak document entirely.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(!app.workspace.is_split());
    assert!(!app.is_split_diff_active());
    assert_eq!(app.workspace.documents().len(), 1);
    assert!(app
        .document_by_draft_id(&format!("{primary_id}.bak"))
        .is_none());
    assert_eq!(fs::read_to_string(&bak_path).unwrap(), bak_text);

    stop_test_app(app, root);
}

#[test]
fn split_diff_hunk_navigation_sync_scroll_and_lone_cr_bridge() {
    use crate::kernel::{HardwareKeyStroke, KeyCode};
    use crate::writer::{diff_kind_at, DiffKind};

    let (mut app, root) = test_app("split_diff_navigation");
    let primary_id = app.current_draft_id().to_string();
    // Left (.bak / Secondary): paragraph 3 carries a lone '\r', so
    // ParagraphTree sees 5 paragraphs while the layout cache sees 6.
    let bak_text = "共通の行\n変更前の文です\n間隔の行\n孤立CR前の文\r続きは変更前\n末尾行";
    // Right (Primary): paragraphs 1 and 3 modified (3 via the '\r'
    // sub-paragraphs), everything else equal.
    let primary_text = "共通の行\n変更後の文です\n間隔の行\n孤立CR前の文\r続きは変更後\n末尾行";
    fs::write(
        root.root().join("drafts").join(format!("{primary_id}.bak")),
        bak_text,
    )
    .unwrap();
    app.doc_buffer_mut().set_text(primary_text, Some(0), true);
    app.update_config(|config| config.ime.native_mode = false);

    let alt_page_down = alt_stroke(KeyCode::PageDown);
    let alt_page_up = alt_stroke(KeyCode::PageUp);

    // Outside split-diff, Alt+PageDown performs plain paging: the cursor does
    // not move and no diff jump state is created.
    app.handle_key_stroke(alt_page_down);
    assert_eq!(app.doc_buffer().cursor(), 0);
    assert!(app
        .workspace
        .split_diff_state()
        .is_none_or(|state| state.current_hunk.is_none()));
    app.viewport_mut().reset_to_cursor();

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(app.is_split_diff_active());
    let secondary_doc_id = app.pane(PaneId::Secondary).document_id();

    let right_para1 = primary_text.find("変更後の文です").unwrap();
    let left_para1 = bak_text.find("変更前の文です").unwrap();
    let right_para3 = primary_text.find("孤立CR前の文").unwrap();
    let left_para3 = bak_text.find("孤立CR前の文").unwrap();

    // First jump: cursor paragraph 0 -> first Modified hunk on both
    // panes, with the progress notice.
    assert_eq!(
        app.handle_key_stroke(alt_page_down),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), right_para1);
    assert_eq!(
        app.document(secondary_doc_id).unwrap().buffer.cursor(),
        left_para1
    );
    assert_eq!(app.status_notice(), Some("差分 1/2"));

    // Second jump: the lone-'\r' Modified paragraph. The byte-offset
    // bridge lands on tree paragraph 3 (not layout paragraph 4/5).
    assert_eq!(
        app.handle_key_stroke(alt_page_down),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), right_para3);
    assert_eq!(
        app.document(secondary_doc_id).unwrap().buffer.cursor(),
        left_para3
    );
    assert_eq!(app.status_notice(), Some("差分 2/2"));

    // Third jump: already at the last diff — stay, same progress.
    assert_eq!(
        app.handle_key_stroke(alt_page_down),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), right_para3);
    assert_eq!(app.status_notice(), Some("差分 2/2"));

    // Walk back through the list.
    assert_eq!(app.handle_key_stroke(alt_page_up), RefreshMode::QualityGc16);
    assert_eq!(app.doc_buffer().cursor(), right_para1);
    assert_eq!(app.status_notice(), Some("差分 1/2"));
    assert_eq!(app.handle_key_stroke(alt_page_up), RefreshMode::QualityGc16);
    assert_eq!(app.doc_buffer().cursor(), right_para1);
    assert_eq!(app.status_notice(), Some("差分 1/2"));

    // Synchronized scrolling follows the active cursor paragraph:
    // parking the Primary cursor at the last paragraph aligns the
    // Secondary viewport to the corresponding (equal) paragraph.
    let last_para = primary_text.find("末尾行").unwrap();
    app.doc_buffer_mut().move_cursor(last_para, false);
    app.sync_split_diff_other_viewport();
    {
        let secondary_pane = app.pane(PaneId::Secondary);
        let (layout_para, _) = secondary_pane
            .layout_cache()
            .byte_to_para(bak_text.find("末尾行").unwrap());
        let expected_unit = secondary_pane
            .layout_cache()
            .paragraph_info(layout_para)
            .unwrap()
            .para_start_unit;
        assert_eq!(
            secondary_pane.viewport().manual_start_unit(),
            Some(expected_unit)
        );
    }

    // Touch/keyboard paging sync: after a real render gives both
    // viewports their page metrics, PageDown on the Primary must
    // drag the Secondary viewport to the mapped paragraph.
    let fb = crate::display::NullDisplay;
    app.doc_buffer_mut().move_cursor(0, false);
    app.viewport_mut().reset_to_cursor();
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::PageDown)),
        RefreshMode::QualityGc16
    );
    assert!(app.viewport().manual_start_unit().is_some());
    assert!(app
        .pane(PaneId::Secondary)
        .viewport()
        .manual_start_unit()
        .is_some());
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    {
        // The Secondary's displayed first paragraph is the diff-map
        // of the Primary's displayed first paragraph (byte-bridged).
        let primary_displayed = app.viewport().displayed_start_unit();
        let layout_para = app.layout_cache().unit_to_para(primary_displayed).para_idx;
        let info = app.layout_cache().paragraph_info(layout_para).unwrap();
        let primary_tree_para = app
            .doc_buffer()
            .paragraph_tree()
            .para_idx_at_byte(info.para_start_byte);
        let hunks = app.split_diff_hunks().to_vec();
        let mapped = crate::writer::map_para_across_diff(&hunks, false, primary_tree_para);
        let other_tree = app
            .document(secondary_doc_id)
            .unwrap()
            .buffer
            .paragraph_tree()
            .clone();
        let mapped_byte = if mapped.get() >= other_tree.para_count() {
            other_tree.byte_len()
        } else {
            other_tree.paragraph_meta(mapped).0
        };
        let secondary_pane = app.pane(PaneId::Secondary);
        let (other_layout_para, _) = secondary_pane.layout_cache().byte_to_para(mapped_byte);
        let expected_unit = secondary_pane
            .layout_cache()
            .paragraph_info(other_layout_para)
            .unwrap()
            .para_start_unit;
        assert_eq!(
            secondary_pane.viewport().displayed_start_unit(),
            expected_unit.min(
                secondary_pane
                    .layout_cache()
                    .total_units()
                    .saturating_sub(secondary_pane.viewport().units_per_page().max(1))
            )
        );
    }

    // Editing the Primary invalidates the Secondary's draw stamp via
    // the diff cache key (no stale diff marks survive via the
    // inactive-pane preservation shortcut).
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let stamp_before = app
        .pane(PaneId::Secondary)
        .last_drawn_stamp()
        .expect("secondary pane stamped after split render");
    let rendered_before = app.rendered_native_gray().to_vec();
    let insert_at = primary_text.find("変更後の文です").unwrap() + "変更後の文です".len();
    app.doc_buffer_mut().move_cursor(insert_at, false);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::X)),
        RefreshMode::QualityGc16
    );
    assert!(app
        .doc_buffer()
        .to_string_full()
        .contains("変更後の文ですx"));
    let stamp_mid = app
        .pane(PaneId::Secondary)
        .last_drawn_stamp()
        .expect("stamp still recorded before re-render");
    assert_eq!(stamp_mid.diff_key, stamp_before.diff_key);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let stamp_after = app
        .pane(PaneId::Secondary)
        .last_drawn_stamp()
        .expect("secondary pane re-stamped after edit render");
    assert_ne!(stamp_after.diff_key, stamp_before.diff_key);
    assert_ne!(
        stamp_after.diff_key.unwrap().5,
        stamp_before.diff_key.unwrap().5,
        "right (Primary) edit version must be in the secondary stamp"
    );
    assert!(stamp_after.diff_enabled);
    assert_ne!(app.rendered_native_gray(), rendered_before);
    // The paragraph is still reported Modified after the edit.
    let hunks = app.split_diff_hunks().to_vec();
    assert_eq!(
        diff_kind_at(&hunks, false, crate::writer::TreeParaIdx(1)),
        Some(DiffKind::Modified)
    );

    stop_test_app(app, root);
}

#[test]
fn split_diff_jump_and_pane_switch_preserve_other_viewport() {
    use crate::kernel::KeyCode;
    use crate::writer::DiffKind;

    // Phase 4C review P0 regression: jumping to a pure Deleted hunk
    // from the Primary must leave the Secondary parked on the
    // deleted paragraphs; a post-jump viewport sync would map the
    // Primary's right-side anchor (the following Equal paragraph)
    // across the diff and scroll the deleted block away. The same
    // holds symmetrically for a pure Inserted hunk from the
    // Secondary, and Ctrl+W focus switches must not drag either
    // pane's viewport.
    let (mut app, root) = test_app("split_diff_jump_viewport");
    let primary_id = app.current_draft_id().to_string();
    // Left (.bak): a three-paragraph pure Deleted block at 1..4.
    let bak_text = "共通行\n削除行一\n削除行二\n削除行三\n間隔行\n末尾行";
    // Right (current): after 間隔行 a two-paragraph pure Inserted
    // block (so the diff has Deleted, Equal, Inserted, Equal hunks).
    let primary_text = "共通行\n間隔行\n新規行一\n新規行二\n末尾行";
    fs::write(
        root.root().join("drafts").join(format!("{primary_id}.bak")),
        bak_text,
    )
    .unwrap();
    app.doc_buffer_mut().set_text(primary_text, Some(0), true);
    app.update_config(|config| config.ime.native_mode = false);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
        RefreshMode::ForceFull
    );
    assert!(app.is_split_diff_active());
    let secondary_doc_id = app.pane(PaneId::Secondary).document_id();

    let hunks = app.split_diff_hunks().to_vec();
    let deleted_idx = hunks
        .iter()
        .position(|h| h.kind == DiffKind::Deleted)
        .expect("pure Deleted hunk");
    let inserted_idx = hunks
        .iter()
        .position(|h| h.kind == DiffKind::Inserted)
        .expect("pure Inserted hunk");
    let deleted = hunks[deleted_idx].clone();
    let inserted = hunks[inserted_idx].clone();
    assert_eq!(
        deleted.left_paras,
        crate::writer::TreeParaIdx(1)..crate::writer::TreeParaIdx(4)
    );
    assert_eq!(
        deleted.right_paras,
        crate::writer::TreeParaIdx(1)..crate::writer::TreeParaIdx(1)
    );
    assert_eq!(
        inserted.left_paras,
        crate::writer::TreeParaIdx(5)..crate::writer::TreeParaIdx(5)
    );
    assert_eq!(
        inserted.right_paras,
        crate::writer::TreeParaIdx(2)..crate::writer::TreeParaIdx(4)
    );

    let left_deleted_start = bak_text.find("削除行一").unwrap();
    let right_anchor = primary_text.find("間隔行").unwrap();
    let left_inserted_anchor = bak_text.find("末尾行").unwrap();
    let right_inserted_start = primary_text.find("新規行一").unwrap();

    // Primary -> Alt+PageDown lands on the Deleted hunk: Secondary
    // cursor at left_paras.start and its viewport untouched (no
    // manual override from the Primary-side anchor mapping).
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::PageDown)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), right_anchor);
    assert_eq!(
        app.document(secondary_doc_id).unwrap().buffer.cursor(),
        left_deleted_start
    );
    assert_eq!(app.pane(PaneId::Secondary).cursor(), left_deleted_start);
    assert_eq!(
        app.pane(PaneId::Secondary).viewport().manual_start_unit(),
        None,
        "jump to Deleted must not be overridden by a viewport sync"
    );
    assert_eq!(
        app.pane(PaneId::Primary).viewport().manual_start_unit(),
        None
    );
    let primary_cursor_after_jump = app.pane(PaneId::Primary).cursor();
    let secondary_cursor_after_jump = app.pane(PaneId::Secondary).cursor();

    // Ctrl+W focus switch must not change either pane's viewport or
    // cursor (the arrived-at Deleted block stays on screen).
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_pane_id(), PaneId::Secondary);
    assert_eq!(
        app.pane(PaneId::Primary).cursor(),
        primary_cursor_after_jump
    );
    assert_eq!(
        app.pane(PaneId::Secondary).cursor(),
        secondary_cursor_after_jump
    );
    assert_eq!(
        app.pane(PaneId::Primary).viewport().manual_start_unit(),
        None
    );
    assert_eq!(
        app.pane(PaneId::Secondary).viewport().manual_start_unit(),
        None
    );

    // Symmetric case: from the Secondary, Alt+PageDown lands on the
    // pure Inserted hunk; the Primary (which owns the new
    // paragraphs) must keep its viewport at the hunk start.
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::PageDown)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), left_inserted_anchor);
    assert_eq!(
        app.document(app.pane(PaneId::Primary).document_id())
            .unwrap()
            .buffer
            .cursor(),
        right_inserted_start
    );
    assert_eq!(app.pane(PaneId::Primary).cursor(), right_inserted_start);
    assert_eq!(
        app.pane(PaneId::Primary).viewport().manual_start_unit(),
        None,
        "jump to Inserted must not be overridden by a viewport sync"
    );
    assert_eq!(
        app.pane(PaneId::Secondary).viewport().manual_start_unit(),
        None
    );

    // And back: Alt+PageUp re-parks both panes on the Deleted hunk.
    assert_eq!(
        app.handle_key_stroke(alt_stroke(KeyCode::PageUp)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().cursor(), left_deleted_start);
    assert_eq!(app.pane(PaneId::Primary).cursor(), right_anchor);
    assert_eq!(
        app.pane(PaneId::Primary).viewport().manual_start_unit(),
        None
    );
    assert_eq!(
        app.pane(PaneId::Secondary).viewport().manual_start_unit(),
        None
    );

    stop_test_app(app, root);
}
