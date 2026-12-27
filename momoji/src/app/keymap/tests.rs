use super::*;

fn caps() -> EditorKeyCaps {
    EditorKeyCaps {
        direction: WritingDirection::Horizontal,
        ime_idle: true,
        split: false,
        split_diff: false,
        outline_open: false,
        outline_focused: false,
        modal_under_menu: false,
        draft_focus_mode: false,
        read_only: false,
    }
}

fn ctrl(key: KeyCode) -> HardwareKeyStroke {
    HardwareKeyStroke::with_mods(key, false, true, false)
}

fn ctrl_shift(key: KeyCode) -> HardwareKeyStroke {
    HardwareKeyStroke::with_mods(key, true, true, false)
}

fn alt(key: KeyCode) -> HardwareKeyStroke {
    HardwareKeyStroke::with_mods(key, false, false, true)
}

#[test]
fn ctrl_r_is_one_rule_in_every_context() {
    for ctx in [
        InputContext::PairingModal,
        InputContext::RecoveryModal,
        InputContext::EditorOverlay,
        InputContext::OutlineList,
        InputContext::Editor,
    ] {
        assert_eq!(
            resolve_key(ctx, caps(), ctrl(KeyCode::R)),
            KeyDecision::Command(AppCommand::ForceFullRefresh),
            "ctx={ctx:?}"
        );
        // Shift leak fixed: Ctrl+Shift+R is not a refresh shortcut.
        assert_eq!(
            resolve_key(ctx, caps(), ctrl_shift(KeyCode::R)),
            KeyDecision::Ignore,
            "ctx={ctx:?} with Shift"
        );
    }
}

#[test]
fn overlay_menu_dismisses_only_for_escape_and_chords_then_passes_through() {
    let menu = InputContext::OverlayMenu;
    assert_eq!(
        resolve_key(menu, caps(), HardwareKeyStroke::simple(KeyCode::Escape)),
        KeyDecision::DismissMenuOnly
    );
    assert_eq!(
        resolve_key(menu, caps(), ctrl(KeyCode::A)),
        KeyDecision::DismissMenuOnly
    );
    assert_eq!(
        resolve_key(menu, caps(), alt(KeyCode::Down)),
        KeyDecision::DismissMenuOnly
    );
    // Plain text passes through to the editor underneath.
    assert_eq!(
        resolve_key(menu, caps(), HardwareKeyStroke::simple(KeyCode::A)),
        KeyDecision::RouteToIme
    );
    assert_eq!(
        resolve_key(menu, caps(), HardwareKeyStroke::simple(KeyCode::Backspace)),
        KeyDecision::DirectEdit(DirectEditOp::Backspace)
    );
    // Plain navigation passes through to the outline underneath.
    let mut oc = caps();
    oc.outline_open = true;
    oc.outline_focused = true;
    assert_eq!(
        resolve_key(menu, oc, HardwareKeyStroke::simple(KeyCode::Down)),
        KeyDecision::Command(AppCommand::OutlineMoveSelection(OutlineSelectionMove::Down))
    );
    assert_eq!(
        resolve_key(menu, oc, HardwareKeyStroke::simple(KeyCode::X)),
        KeyDecision::Ignore
    );
    // When another modal sits beneath OverlayMenu, all keys dismiss only.
    for outline_focused in [false, true] {
        let mut under = caps();
        under.outline_open = outline_focused;
        under.outline_focused = outline_focused;
        under.modal_under_menu = true;
        for key in [KeyCode::A, KeyCode::Y, KeyCode::Down, KeyCode::Backspace] {
            assert_eq!(
                resolve_key(menu, under, HardwareKeyStroke::simple(key)),
                KeyDecision::DismissMenuOnly,
                "outline_focused={outline_focused}, key={key:?}"
            );
        }
    }
}

#[test]
fn pairing_and_recovery_allowlist() {
    assert_eq!(
        resolve_key(
            InputContext::PairingModal,
            caps(),
            HardwareKeyStroke::simple(KeyCode::Escape)
        ),
        KeyDecision::Command(AppCommand::PairingCancel)
    );
    assert_eq!(
        resolve_key(
            InputContext::PairingModal,
            caps(),
            HardwareKeyStroke::simple(KeyCode::Y)
        ),
        KeyDecision::Ignore
    );
    for (key, expected) in [
        (KeyCode::Y, AppCommand::RecoveryAccept),
        (KeyCode::N, AppCommand::RecoveryDiscard),
        (KeyCode::Escape, AppCommand::RecoveryDefer),
    ] {
        assert_eq!(
            resolve_key(
                InputContext::RecoveryModal,
                caps(),
                HardwareKeyStroke::simple(key)
            ),
            KeyDecision::Command(expected)
        );
    }
    assert_eq!(
        resolve_key(
            InputContext::RecoveryModal,
            caps(),
            HardwareKeyStroke::simple(KeyCode::A)
        ),
        KeyDecision::Ignore
    );
}

#[test]
fn outline_allowlist_never_leaks_typing() {
    let ctx = InputContext::OutlineList;
    let common = [
        (KeyCode::R, AppCommand::ForceFullRefresh),
        (KeyCode::O, AppCommand::CycleOrientation),
        (KeyCode::L, AppCommand::ToggleDirection),
        (KeyCode::S, AppCommand::SaveDraft),
        (KeyCode::G, AppCommand::ToggleOutline),
        (KeyCode::W, AppCommand::OutlineReturnToEditor),
        (KeyCode::E, AppCommand::ToggleSplitScreen),
        (KeyCode::B, AppCommand::ToggleSplitDiff),
    ];
    for (key, expected) in common {
        assert_eq!(
            resolve_key(ctx, caps(), ctrl(key)),
            KeyDecision::Command(expected),
            "Ctrl+{key:?}"
        );
    }
    // Editor-only shortcuts are ignored in the outline.
    for key in [
        KeyCode::A,
        KeyCode::C,
        KeyCode::X,
        KeyCode::Z,
        KeyCode::N,
        KeyCode::D,
        KeyCode::T,
        KeyCode::J,
    ] {
        assert_eq!(
            resolve_key(ctx, caps(), ctrl(key)),
            KeyDecision::Ignore,
            "Ctrl+{key:?}"
        );
    }
    for (key, mv) in [
        (KeyCode::Up, OutlineSelectionMove::Up),
        (KeyCode::Down, OutlineSelectionMove::Down),
        (KeyCode::PageUp, OutlineSelectionMove::PageUp),
        (KeyCode::PageDown, OutlineSelectionMove::PageDown),
    ] {
        assert_eq!(
            resolve_key(ctx, caps(), HardwareKeyStroke::simple(key)),
            KeyDecision::Command(AppCommand::OutlineMoveSelection(mv))
        );
    }
    assert_eq!(
        resolve_key(ctx, caps(), HardwareKeyStroke::simple(KeyCode::Enter)),
        KeyDecision::Command(AppCommand::OutlineJumpSelected)
    );
    assert_eq!(
        resolve_key(ctx, caps(), HardwareKeyStroke::simple(KeyCode::Escape)),
        KeyDecision::Command(AppCommand::OutlineReturnToEditor)
    );
    assert_eq!(
        resolve_key(ctx, caps(), HardwareKeyStroke::simple(KeyCode::A)),
        KeyDecision::Ignore
    );
    assert_eq!(
        resolve_key(ctx, caps(), alt(KeyCode::Down)),
        KeyDecision::Command(AppCommand::MoveOutlineSection(1))
    );
}

#[test]
fn editor_global_shortcuts_and_shift_filter() {
    let ctx = InputContext::Editor;
    let cases = [
        (KeyCode::O, AppCommand::CycleOrientation),
        (KeyCode::L, AppCommand::ToggleDirection),
        (KeyCode::S, AppCommand::SaveDraft),
        (KeyCode::N, AppCommand::NewDraft),
        (KeyCode::D, AppCommand::ToggleDraftFocusMode),
        (KeyCode::E, AppCommand::ToggleSplitScreen),
        (KeyCode::B, AppCommand::ToggleSplitDiff),
        (KeyCode::G, AppCommand::ToggleOutline),
        (KeyCode::T, AppCommand::OpenLexicon),
        (KeyCode::J, AppCommand::OpenFuriganaEdit),
        (KeyCode::A, AppCommand::SelectAll),
        (KeyCode::C, AppCommand::Copy),
        (KeyCode::X, AppCommand::Cut),
        (KeyCode::V, AppCommand::Paste),
        (KeyCode::Z, AppCommand::Undo),
        (KeyCode::Y, AppCommand::Redo),
    ];
    for (key, expected) in cases {
        assert_eq!(
            resolve_key(ctx, caps(), ctrl(key)),
            KeyDecision::Command(expected),
            "Ctrl+{key:?}"
        );
    }
    assert_eq!(
        resolve_key(ctx, caps(), ctrl_shift(KeyCode::Z)),
        KeyDecision::Command(AppCommand::Redo),
        "Ctrl+Shift+Z keeps Shift"
    );
    assert_eq!(
        resolve_key(ctx, caps(), ctrl_shift(KeyCode::J)),
        KeyDecision::Command(AppCommand::ToggleAutoRubyMode),
        "Ctrl+Shift+J toggles auto-ruby mode"
    );
    for key in [
        KeyCode::A,
        KeyCode::X,
        KeyCode::Y,
        KeyCode::S,
        KeyCode::O,
        KeyCode::T,
    ] {
        assert_eq!(
            resolve_key(ctx, caps(), ctrl_shift(key)),
            KeyDecision::Ignore,
            "Ctrl+Shift+{key:?} must be filtered"
        );
    }
    // Ctrl+W: outline focus > split switch > ignore.
    assert_eq!(
        resolve_key(ctx, caps(), ctrl(KeyCode::W)),
        KeyDecision::Ignore
    );
    let mut split = caps();
    split.split = true;
    assert_eq!(
        resolve_key(ctx, split, ctrl(KeyCode::W)),
        KeyDecision::Command(AppCommand::SwitchFocus)
    );
    let mut outline = caps();
    outline.outline_open = true;
    outline.split = true;
    assert_eq!(
        resolve_key(ctx, outline, ctrl(KeyCode::W)),
        KeyDecision::Command(AppCommand::FocusOutline)
    );
}

#[test]
fn draft_focus_blocks_before_read_only_in_editor_and_outline() {
    let mut both = caps();
    both.draft_focus_mode = true;
    both.read_only = true;
    // Editor selection/edit shortcuts: draft-focus wins silently.
    for key in [KeyCode::A, KeyCode::C, KeyCode::X, KeyCode::V, KeyCode::Z] {
        assert_eq!(
            resolve_key(InputContext::Editor, both, ctrl(key)),
            KeyDecision::Blocked(BlockReason::DraftFocusMode),
            "Ctrl+{key:?}"
        );
    }
    // Paragraph and section moves share the same priority.
    assert_eq!(
        resolve_key(InputContext::Editor, both, alt(KeyCode::Down)),
        KeyDecision::Blocked(BlockReason::DraftFocusMode)
    );
    assert_eq!(
        resolve_key(InputContext::OutlineList, both, alt(KeyCode::Down)),
        KeyDecision::Blocked(BlockReason::DraftFocusMode)
    );
    // Plain cursor movement in draft-focus.
    assert_eq!(
        resolve_key(
            InputContext::Editor,
            both,
            HardwareKeyStroke::simple(KeyCode::Down)
        ),
        KeyDecision::Blocked(BlockReason::DraftFocusMode)
    );
    assert_eq!(
        resolve_key(
            InputContext::Editor,
            both,
            HardwareKeyStroke::simple(KeyCode::ForwardDelete)
        ),
        KeyDecision::Blocked(BlockReason::DraftFocusMode)
    );

    let mut readonly = caps();
    readonly.read_only = true;
    for key in [KeyCode::X, KeyCode::V, KeyCode::Z, KeyCode::Y] {
        assert_eq!(
            resolve_key(InputContext::Editor, readonly, ctrl(key)),
            KeyDecision::Blocked(BlockReason::ReadOnly),
            "Ctrl+{key:?}"
        );
    }
    // Select-all / copy stay available read-only.
    assert_eq!(
        resolve_key(InputContext::Editor, readonly, ctrl(KeyCode::A)),
        KeyDecision::Command(AppCommand::SelectAll)
    );
    assert_eq!(
        resolve_key(InputContext::Editor, readonly, ctrl(KeyCode::C)),
        KeyDecision::Command(AppCommand::Copy)
    );
    assert_eq!(
        resolve_key(
            InputContext::Editor,
            readonly,
            HardwareKeyStroke::simple(KeyCode::Backspace)
        ),
        KeyDecision::Blocked(BlockReason::ReadOnly)
    );
    assert_eq!(
        resolve_key(InputContext::Editor, readonly, alt(KeyCode::Down)),
        KeyDecision::Blocked(BlockReason::ReadOnly)
    );
    assert_eq!(
        resolve_key(InputContext::OutlineList, readonly, alt(KeyCode::Down)),
        KeyDecision::Blocked(BlockReason::ReadOnly)
    );
    // Ctrl+T stays available read-only, in draft focus mode, and during IME.
    assert_eq!(
        resolve_key(InputContext::Editor, both, ctrl(KeyCode::T)),
        KeyDecision::Command(AppCommand::OpenLexicon)
    );
    let mut composing = caps();
    composing.ime_idle = false;
    assert_eq!(
        resolve_key(InputContext::Editor, composing, ctrl(KeyCode::T)),
        KeyDecision::Command(AppCommand::OpenLexicon)
    );
    assert_eq!(
        resolve_key(InputContext::Editor, composing, ctrl(KeyCode::J)),
        KeyDecision::Command(AppCommand::OpenFuriganaEdit)
    );
    // Navigation still works read-only.
    assert_eq!(
        resolve_key(
            InputContext::Editor,
            readonly,
            HardwareKeyStroke::simple(KeyCode::Down)
        ),
        KeyDecision::DirectEdit(DirectEditOp::Arrow(KeyCode::Down))
    );
}

#[test]
fn alt_moves_split_diff_and_ime_routing() {
    let ctx = InputContext::Editor;
    assert_eq!(
        resolve_key(ctx, caps(), alt(KeyCode::Down)),
        KeyDecision::Command(AppCommand::MoveParagraph(1))
    );
    let mut vertical = caps();
    vertical.direction = WritingDirection::VerticalRl;
    assert_eq!(
        resolve_key(ctx, vertical, alt(KeyCode::Right)),
        KeyDecision::Command(AppCommand::MoveParagraph(-1))
    );
    assert_eq!(
        resolve_key(ctx, vertical, alt(KeyCode::Left)),
        KeyDecision::Command(AppCommand::MoveParagraph(1))
    );
    // Shift+Alt arrows are filtered, not paragraph moves.
    assert_eq!(
        resolve_key(
            ctx,
            caps(),
            HardwareKeyStroke::with_mods(KeyCode::Down, true, false, true)
        ),
        KeyDecision::Ignore
    );
    // Split-diff owns Alt+Page keys only when active.
    let mut diff = caps();
    diff.split = true;
    diff.split_diff = true;
    assert_eq!(
        resolve_key(ctx, diff, alt(KeyCode::PageDown)),
        KeyDecision::Command(AppCommand::JumpDiffHunk { forward: true })
    );
    assert_eq!(
        resolve_key(ctx, diff, alt(KeyCode::PageUp)),
        KeyDecision::Command(AppCommand::JumpDiffHunk { forward: false })
    );
    assert_eq!(
        resolve_key(ctx, caps(), alt(KeyCode::PageDown)),
        KeyDecision::DirectEdit(DirectEditOp::PageDown)
    );
    // IME-owned strokes route to the IME.
    assert_eq!(
        resolve_key(ctx, caps(), ctrl(KeyCode::Space)),
        KeyDecision::RouteToIme
    );
    assert_eq!(
        resolve_key(ctx, caps(), ctrl(KeyCode::Semicolon)),
        KeyDecision::RouteToIme
    );
    assert_eq!(
        resolve_key(ctx, caps(), alt(KeyCode::Grave)),
        KeyDecision::RouteToIme
    );
    let mut composing = caps();
    composing.ime_idle = false;
    assert_eq!(
        resolve_key(ctx, composing, ctrl(KeyCode::U)),
        KeyDecision::RouteToIme
    );
    assert_eq!(
        resolve_key(ctx, caps(), ctrl(KeyCode::U)),
        KeyDecision::Ignore
    );
    // While composing, plain text belongs to the IME.
    assert_eq!(
        resolve_key(ctx, composing, HardwareKeyStroke::simple(KeyCode::A)),
        KeyDecision::RouteToIme
    );
    // Ctrl+Arrow word movement (incl. Shift selection) is direct.
    assert_eq!(
        resolve_key(ctx, caps(), ctrl(KeyCode::Left)),
        KeyDecision::DirectEdit(DirectEditOp::Arrow(KeyCode::Left))
    );
    assert_eq!(
        resolve_key(ctx, caps(), ctrl_shift(KeyCode::Right)),
        KeyDecision::DirectEdit(DirectEditOp::Arrow(KeyCode::Right))
    );
}

#[test]
fn ime_classification_and_log_predicate() {
    assert!(is_ime_control_key(ctrl(KeyCode::Space)));
    assert!(is_ime_control_key(ctrl(KeyCode::Semicolon)));
    assert!(is_ime_control_key(alt(KeyCode::Grave)));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(
        KeyCode::ZenkakuHankaku
    )));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(KeyCode::Eisu)));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(KeyCode::Kana)));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(
        KeyCode::Muhenkan
    )));
    assert!(is_ime_control_key(HardwareKeyStroke::with_mods(
        KeyCode::Muhenkan,
        true,
        false,
        false
    )));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(
        KeyCode::Henkan
    )));
    assert!(is_ime_control_key(HardwareKeyStroke::with_mods(
        KeyCode::Henkan,
        true,
        false,
        false
    )));
    assert!(!is_ime_control_key(ctrl(KeyCode::Muhenkan)));
    assert!(!is_ime_control_key(alt(KeyCode::Muhenkan)));
    assert!(!is_ime_control_key(ctrl(KeyCode::Henkan)));
    assert!(!is_ime_control_key(alt(KeyCode::Henkan)));
    assert!(is_ime_control_key(HardwareKeyStroke::simple(KeyCode::F7)));
    assert!(is_ime_control_key(ctrl(KeyCode::K)));
    assert!(!is_ime_control_key(ctrl(KeyCode::A)));
    assert!(!is_ime_control_key(HardwareKeyStroke::simple(KeyCode::A)));

    assert_eq!(format_key_stroke(ctrl_shift(KeyCode::Z)), "Ctrl+Shift+Z");
    assert_eq!(
        format_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        "Escape"
    );

    // Plain editor text input is never logged.
    assert!(!should_log_key(
        InputContext::Editor,
        HardwareKeyStroke::simple(KeyCode::A),
        KeyDecision::RouteToIme,
        false
    ));
    assert!(!should_log_key(
        InputContext::Editor,
        HardwareKeyStroke::simple(KeyCode::Enter),
        KeyDecision::RouteToIme,
        false
    ));
    // Modals, chords, system keys, mode changes and blocks are.
    assert!(should_log_key(
        InputContext::OutlineList,
        HardwareKeyStroke::simple(KeyCode::A),
        KeyDecision::Ignore,
        false
    ));
    assert!(should_log_key(
        InputContext::Editor,
        ctrl(KeyCode::S),
        KeyDecision::Command(AppCommand::SaveDraft),
        false
    ));
    assert!(should_log_key(
        InputContext::Editor,
        HardwareKeyStroke::simple(KeyCode::F7),
        KeyDecision::RouteToIme,
        false
    ));
    assert!(should_log_key(
        InputContext::Editor,
        HardwareKeyStroke::simple(KeyCode::Kana),
        KeyDecision::RouteToIme,
        true
    ));
    for key in [KeyCode::Muhenkan, KeyCode::Henkan] {
        assert!(should_log_key(
            InputContext::Editor,
            HardwareKeyStroke::simple(key),
            KeyDecision::RouteToIme,
            false
        ));
    }
    assert!(should_log_key(
        InputContext::Editor,
        HardwareKeyStroke::simple(KeyCode::Backspace),
        KeyDecision::Blocked(BlockReason::ReadOnly),
        false
    ));
}

#[test]
fn muhenkan_and_henkan_route_to_ime_without_leaking_ctrl_alt_chords() {
    let mut readonly = caps();
    readonly.read_only = true;
    let mut draft_focus = caps();
    draft_focus.draft_focus_mode = true;

    for key in [KeyCode::Muhenkan, KeyCode::Henkan] {
        for state in [caps(), readonly, draft_focus] {
            assert_eq!(
                resolve_key(InputContext::Editor, state, HardwareKeyStroke::simple(key)),
                KeyDecision::RouteToIme
            );
            assert_eq!(
                resolve_key(
                    InputContext::Editor,
                    state,
                    HardwareKeyStroke::with_mods(key, true, false, false)
                ),
                KeyDecision::RouteToIme
            );
        }
        assert_eq!(
            resolve_key(InputContext::Editor, caps(), ctrl(key)),
            KeyDecision::Ignore
        );
        assert_eq!(
            resolve_key(InputContext::Editor, caps(), alt(key)),
            KeyDecision::Ignore
        );
    }
}

#[test]
fn function_and_dedicated_key_routing_across_contexts_and_guards() {
    let shift = |key: KeyCode| HardwareKeyStroke::with_mods(key, true, false, false);

    // Frontlight keys (F1/F2, Shift+F1/F2) apply uniformly across ALL 6 contexts incl. OverlayMenu.
    for ctx in [
        InputContext::PairingModal,
        InputContext::OverlayMenu,
        InputContext::RecoveryModal,
        InputContext::EditorOverlay,
        InputContext::OutlineList,
        InputContext::Editor,
    ] {
        for (stroke, expected) in [
            (
                HardwareKeyStroke::simple(KeyCode::F1),
                AppCommand::AdjustBrightness(-2),
            ),
            (
                HardwareKeyStroke::simple(KeyCode::F2),
                AppCommand::AdjustBrightness(2),
            ),
            (shift(KeyCode::F1), AppCommand::AdjustWarmth(-5)),
            (shift(KeyCode::F2), AppCommand::AdjustWarmth(5)),
        ] {
            assert_eq!(
                resolve_key(ctx, caps(), stroke),
                KeyDecision::Command(expected),
                "ctx={ctx:?} stroke={stroke:?}"
            );
        }
    }

    // F5 matches ForceFullRefresh in all 5 non-menu contexts.
    for ctx in [
        InputContext::PairingModal,
        InputContext::RecoveryModal,
        InputContext::EditorOverlay,
        InputContext::OutlineList,
        InputContext::Editor,
    ] {
        assert_eq!(
            resolve_key(ctx, caps(), HardwareKeyStroke::simple(KeyCode::F5)),
            KeyDecision::Command(AppCommand::ForceFullRefresh),
            "ctx={ctx:?} F5"
        );
    }
    assert_eq!(
        resolve_key(
            InputContext::PairingModal,
            caps(),
            HardwareKeyStroke::simple(KeyCode::F5)
        ),
        super::super::surfaces::pairing::resolve_key(HardwareKeyStroke::simple(KeyCode::F5))
    );
    assert_eq!(
        resolve_key(
            InputContext::RecoveryModal,
            caps(),
            HardwareKeyStroke::simple(KeyCode::F5)
        ),
        super::super::surfaces::recovery::resolve_key(HardwareKeyStroke::simple(KeyCode::F5))
    );
    assert_eq!(
        resolve_key(
            InputContext::EditorOverlay,
            caps(),
            HardwareKeyStroke::simple(KeyCode::F5)
        ),
        super::super::surfaces::editor_overlay::resolve_key(HardwareKeyStroke::simple(KeyCode::F5))
    );

    // Workspace/typography keys work in Editor (idle/composing/readonly/draft_focus) and OutlineList.
    let mut composing = caps();
    composing.ime_idle = false;
    let mut readonly = caps();
    readonly.read_only = true;
    let mut draft_focus = caps();
    draft_focus.draft_focus_mode = true;

    let workspace_cases = [
        (
            HardwareKeyStroke::simple(KeyCode::F4),
            AppCommand::ToggleSplitScreen,
        ),
        (shift(KeyCode::F4), AppCommand::ToggleSplitDiff),
        (
            HardwareKeyStroke::simple(KeyCode::F5),
            AppCommand::ForceFullRefresh,
        ),
        (shift(KeyCode::F5), AppCommand::CycleFontFamily),
        (
            HardwareKeyStroke::simple(KeyCode::F11),
            AppCommand::AdjustFontSize(-2),
        ),
        (
            HardwareKeyStroke::simple(KeyCode::F12),
            AppCommand::AdjustFontSize(2),
        ),
        (shift(KeyCode::F11), AppCommand::AdjustFontWeight(-1)),
        (shift(KeyCode::F12), AppCommand::AdjustFontWeight(1)),
        (
            HardwareKeyStroke::simple(KeyCode::LeftMeta),
            AppCommand::ToggleOutline,
        ),
    ];
    for ctx in [InputContext::Editor, InputContext::OutlineList] {
        for state in [caps(), composing, readonly, draft_focus] {
            for (stroke, expected) in workspace_cases {
                assert_eq!(
                    resolve_key(ctx, state, stroke),
                    KeyDecision::Command(expected),
                    "ctx={ctx:?} stroke={stroke:?}"
                );
            }
        }
    }

    // Editor-only tool keys work while composing, readonly, and draft_focus.
    for state in [caps(), composing, readonly, draft_focus] {
        assert_eq!(
            resolve_key(
                InputContext::Editor,
                state,
                HardwareKeyStroke::simple(KeyCode::F3)
            ),
            KeyDecision::Command(AppCommand::OpenLexicon)
        );
        assert_eq!(
            resolve_key(
                InputContext::Editor,
                state,
                HardwareKeyStroke::simple(KeyCode::KatakanaHiragana)
            ),
            KeyDecision::Command(AppCommand::OpenFuriganaEdit)
        );
    }

    assert_eq!(
        resolve_key(
            InputContext::Editor,
            composing,
            shift(KeyCode::KatakanaHiragana)
        ),
        KeyDecision::Command(AppCommand::ToggleAutoRubyMode),
        "Shift+KatakanaHiragana toggles auto-ruby mode"
    );
    // Unbound Shift variants and Ctrl/Alt chords are ignored.
    for key in [KeyCode::F3, KeyCode::LeftMeta] {
        assert_eq!(
            resolve_key(InputContext::Editor, composing, shift(key)),
            KeyDecision::Ignore,
            "Shift+{key:?}"
        );
    }
    for key in [
        KeyCode::F1,
        KeyCode::F2,
        KeyCode::F3,
        KeyCode::F4,
        KeyCode::F5,
        KeyCode::F11,
        KeyCode::F12,
        KeyCode::KatakanaHiragana,
        KeyCode::LeftMeta,
    ] {
        assert_eq!(
            resolve_key(InputContext::Editor, caps(), ctrl(key)),
            KeyDecision::Ignore,
            "Ctrl+{key:?}"
        );
        assert_eq!(
            resolve_key(InputContext::Editor, caps(), alt(key)),
            KeyDecision::Ignore,
            "Alt+{key:?}"
        );
        assert!(should_log_key(
            InputContext::Editor,
            HardwareKeyStroke::simple(key),
            KeyDecision::Ignore,
            false
        ));
    }

    assert!(!is_ime_control_key(HardwareKeyStroke::simple(
        KeyCode::KatakanaHiragana
    )));
}
