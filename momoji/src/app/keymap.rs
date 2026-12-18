//! Centralized keyboard routing: a single focus state plus a pure
//! `stroke -> KeyDecision` table shared by the editor, outline, menus
//! and modals. `resolve_key` never touches `WriterApp`; execution of
//! the resulting [`AppCommand`] / [`DirectEditOp`] stays in
//! `keyboard.rs` / `outline.rs` / `diff_mode.rs`.
//!
//! The IME boundary is preserved: Japanese mode toggles
//! (`Ctrl+Space`, `Ctrl+;`, `Alt+Grave`, JIS keys) and conversion-period
//! transliteration (`Ctrl+U/I/K/P`, `F6..F10`, `Muhenkan`) are only
//! *classified* here ([`is_ime_control_key`]); `ime::JapaneseImeController`
//! still executes them via `handle_key`.

use super::WriterApp;
use crate::ime::{HardwareKeyStroke, ImePhase, KeyCode, WritingDirection};

/// Single source of truth for keyboard/touch focus priority.
///
/// Priority (highest first): pairing modal > overlay menu > recovery
/// modal > outline list > editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputContext {
    PairingModal,
    OverlayMenu,
    RecoveryModal,
    OutlineList,
    Editor,
}

/// Pure-data snapshot of everything that changes shortcut behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EditorKeyCaps {
    pub direction: WritingDirection,
    pub ime_idle: bool,
    pub split: bool,
    pub split_diff: bool,
    pub outline_open: bool,
    /// Whether keyboard focus is in the outline list. Needed so an
    /// `OverlayMenu` passthrough can re-resolve against the outline.
    pub outline_focused: bool,
    pub draft_focus_mode: bool,
    pub read_only: bool,
}

/// Why a stroke was blocked before reaching the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockReason {
    ReadOnly,
    DraftFocusMode,
}

/// One step of outline-list selection movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutlineSelectionMove {
    Up,
    Down,
    PageUp,
    PageDown,
}

/// A non-text-input application command. Execution lives on
/// `WriterApp` (`keyboard.rs` dispatch, outline/diff helpers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AppCommand {
    ForceFullRefresh,
    CycleOrientation,
    ToggleDirection,
    SaveDraft,
    NewDraft,
    ToggleDraftFocusMode,
    ToggleSplitScreen,
    ToggleSplitDiff,
    ToggleOutline,
    /// `Ctrl+W` in the editor with the outline open but unfocused.
    FocusOutline,
    /// `Ctrl+W` in split screen: switch the active pane.
    SwitchFocus,
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
    MoveParagraph(isize),
    MoveOutlineSection(isize),
    JumpDiffHunk {
        forward: bool,
    },
    OutlineMoveSelection(OutlineSelectionMove),
    OutlineJumpSelected,
    OutlineReturnToEditor,
    PairingCancel,
    RecoveryAccept,
    RecoveryDiscard,
    RecoveryDefer,
}

/// A direct (non-IME) document edit/navigation operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectEditOp {
    ClearSelection,
    Backspace,
    ForwardDelete,
    InsertTab,
    Arrow(KeyCode),
    Home,
    End,
    PageUp,
    PageDown,
}

/// Outcome of [`resolve_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyDecision {
    Command(AppCommand),
    /// Escape / any Ctrl/Alt chord while the overlay menu is open:
    /// close the menu only, swallow the stroke.
    DismissMenuOnly,
    /// Let `ime.handle_key` (then the direct-edit fallback) run.
    RouteToIme,
    DirectEdit(DirectEditOp),
    Blocked(BlockReason),
    Ignore,
}

/// Maps an arrow key to a paragraph/section move direction
/// (-1 = previous, +1 = next) for the current writing direction.
pub(super) fn alt_move_direction(direction: WritingDirection, key: KeyCode) -> Option<isize> {
    match (direction, key) {
        (_, KeyCode::Up) => Some(-1),
        (_, KeyCode::Down) => Some(1),
        (WritingDirection::VerticalRl, KeyCode::Right) => Some(-1),
        (WritingDirection::VerticalRl, KeyCode::Left) => Some(1),
        _ => None,
    }
}

/// Whether the IME would treat this stroke as a Japanese-mode toggle
/// (mirrors `ime/controller.rs::is_mode_toggle_stroke` plus the
/// `Kana`/`Eisu`/`KatakanaHiragana` arms of `handle_key`).
pub(super) fn is_ime_mode_toggle_key(stroke: HardwareKeyStroke) -> bool {
    stroke.key == KeyCode::ZenkakuHankaku
        || stroke.key == KeyCode::Kana
        || stroke.key == KeyCode::KatakanaHiragana
        || stroke.key == KeyCode::Eisu
        || (stroke.ctrl && !stroke.alt && matches!(stroke.key, KeyCode::Space | KeyCode::Semicolon))
        || (stroke.alt && !stroke.ctrl && stroke.key == KeyCode::Grave)
}

/// Whether the IME owns this stroke for transliteration while composing
/// (`F6..F10` / `Muhenkan`, or `Ctrl+U/I/K/P`).
pub(super) fn is_ime_translit_key(stroke: HardwareKeyStroke) -> bool {
    if stroke.alt {
        return false;
    }
    if !stroke.ctrl {
        return matches!(
            stroke.key,
            KeyCode::F6
                | KeyCode::F7
                | KeyCode::F8
                | KeyCode::F9
                | KeyCode::F10
                | KeyCode::Muhenkan
        );
    }
    matches!(
        stroke.key,
        KeyCode::U | KeyCode::I | KeyCode::K | KeyCode::P
    )
}

/// Classification helper for IME-owned strokes (mode toggles and
/// conversion-period transliteration). Execution stays in the IME.
pub(super) fn is_ime_control_key(stroke: HardwareKeyStroke) -> bool {
    is_ime_mode_toggle_key(stroke) || is_ime_translit_key(stroke)
}

/// System/control/IME function keys that are always worth a `[key]`
/// diagnostic line in the editor (Batch 2).
pub(super) fn is_system_or_control_key(stroke: HardwareKeyStroke) -> bool {
    matches!(
        stroke.key,
        KeyCode::Escape
            | KeyCode::F6
            | KeyCode::F7
            | KeyCode::F8
            | KeyCode::F9
            | KeyCode::F10
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::ZenkakuHankaku
            | KeyCode::Eisu
            | KeyCode::Kana
            | KeyCode::Henkan
            | KeyCode::Muhenkan
            | KeyCode::KatakanaHiragana
    )
}

/// Human-readable stroke label for `[key]` logs. Key names only —
/// never resolved printable text, so manuscript content cannot leak.
pub(super) fn format_key_stroke(stroke: HardwareKeyStroke) -> String {
    let mut label = String::new();
    if stroke.ctrl {
        label.push_str("Ctrl+");
    }
    if stroke.alt {
        label.push_str("Alt+");
    }
    if stroke.shift {
        label.push_str("Shift+");
    }
    label.push_str(&format!("{:?}", stroke.key));
    label
}

/// Maps a stroke to its direct-edit operation, if any. Modifier policy
/// (draft-focus / read-only blocking) is decided by [`resolve_key`];
/// this helper only classifies for the post-IME fallback path.
pub(super) fn direct_edit_op_for_stroke(stroke: HardwareKeyStroke) -> Option<DirectEditOp> {
    Some(match stroke.key {
        KeyCode::Escape => DirectEditOp::ClearSelection,
        KeyCode::Backspace => DirectEditOp::Backspace,
        KeyCode::ForwardDelete => DirectEditOp::ForwardDelete,
        KeyCode::Tab => DirectEditOp::InsertTab,
        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
            DirectEditOp::Arrow(stroke.key)
        }
        KeyCode::Home => DirectEditOp::Home,
        KeyCode::End => DirectEditOp::End,
        KeyCode::PageUp => DirectEditOp::PageUp,
        KeyCode::PageDown => DirectEditOp::PageDown,
        _ => return None,
    })
}

/// Whether a `[key]` diagnostic line should be emitted for this stroke
/// (Batch 2): non-editor contexts, any Ctrl/Alt chord, system keys,
/// IME mode changes, and blocked edits. Plain editor text input is
/// deliberately excluded (privacy + 1000-line log budget).
pub(super) fn should_log_key(
    ctx: InputContext,
    stroke: HardwareKeyStroke,
    decision: KeyDecision,
    ime_jp_changed: bool,
) -> bool {
    ctx != InputContext::Editor
        || stroke.ctrl
        || stroke.alt
        || is_system_or_control_key(stroke)
        || is_ime_control_key(stroke)
        || ime_jp_changed
        || matches!(decision, KeyDecision::Blocked(_))
}

fn blocked_edit(
    caps: EditorKeyCaps,
    key: KeyCode,
    read_only_edit_keys: &[KeyCode],
) -> Option<KeyDecision> {
    // Unified blocking priority (former keyboard.rs convention):
    // draft-focus silently first, then read-only with a notice.
    if !caps.ime_idle {
        return Some(KeyDecision::Ignore);
    }
    if caps.draft_focus_mode {
        return Some(KeyDecision::Blocked(BlockReason::DraftFocusMode));
    }
    if caps.read_only && read_only_edit_keys.contains(&key) {
        return Some(KeyDecision::Blocked(BlockReason::ReadOnly));
    }
    None
}

fn resolve_pairing(stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
        return KeyDecision::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::Escape {
        return KeyDecision::Command(AppCommand::PairingCancel);
    }
    KeyDecision::Ignore
}

fn resolve_recovery(stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
        return KeyDecision::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt && !stroke.shift {
        return match stroke.key {
            KeyCode::Y => KeyDecision::Command(AppCommand::RecoveryAccept),
            KeyCode::N => KeyDecision::Command(AppCommand::RecoveryDiscard),
            KeyCode::Escape => KeyDecision::Command(AppCommand::RecoveryDefer),
            _ => KeyDecision::Ignore,
        };
    }
    KeyDecision::Ignore
}

fn resolve_outline(caps: EditorKeyCaps, stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && stroke.alt {
        return KeyDecision::Ignore;
    }
    if stroke.alt {
        if stroke.shift {
            return KeyDecision::Ignore;
        }
        return match alt_move_direction(caps.direction, stroke.key) {
            Some(dir) => {
                if caps.draft_focus_mode {
                    KeyDecision::Blocked(BlockReason::DraftFocusMode)
                } else if caps.read_only {
                    KeyDecision::Blocked(BlockReason::ReadOnly)
                } else {
                    KeyDecision::Command(AppCommand::MoveOutlineSection(dir))
                }
            }
            None => KeyDecision::Ignore,
        };
    }
    if stroke.ctrl {
        if stroke.shift {
            return KeyDecision::Ignore;
        }
        return match stroke.key {
            KeyCode::R => KeyDecision::Command(AppCommand::ForceFullRefresh),
            KeyCode::O => KeyDecision::Command(AppCommand::CycleOrientation),
            KeyCode::L => KeyDecision::Command(AppCommand::ToggleDirection),
            KeyCode::S => KeyDecision::Command(AppCommand::SaveDraft),
            KeyCode::G => KeyDecision::Command(AppCommand::ToggleOutline),
            KeyCode::W => KeyDecision::Command(AppCommand::OutlineReturnToEditor),
            KeyCode::E => KeyDecision::Command(AppCommand::ToggleSplitScreen),
            KeyCode::B => KeyDecision::Command(AppCommand::ToggleSplitDiff),
            _ => KeyDecision::Ignore,
        };
    }
    match stroke.key {
        KeyCode::Up => {
            KeyDecision::Command(AppCommand::OutlineMoveSelection(OutlineSelectionMove::Up))
        }
        KeyCode::Down => {
            KeyDecision::Command(AppCommand::OutlineMoveSelection(OutlineSelectionMove::Down))
        }
        KeyCode::PageUp => KeyDecision::Command(AppCommand::OutlineMoveSelection(
            OutlineSelectionMove::PageUp,
        )),
        KeyCode::PageDown => KeyDecision::Command(AppCommand::OutlineMoveSelection(
            OutlineSelectionMove::PageDown,
        )),
        KeyCode::Enter => KeyDecision::Command(AppCommand::OutlineJumpSelected),
        KeyCode::Escape => KeyDecision::Command(AppCommand::OutlineReturnToEditor),
        _ => KeyDecision::Ignore,
    }
}

fn resolve_editor(caps: EditorKeyCaps, stroke: HardwareKeyStroke) -> KeyDecision {
    // IME mode toggles are checked first in `ime.handle_key` for every
    // phase, regardless of other modifiers.
    if is_ime_mode_toggle_key(stroke) {
        return KeyDecision::RouteToIme;
    }
    // Phase 4C: Alt+PageUp/Down diff navigation (before IME, as before).
    if stroke.alt
        && !stroke.ctrl
        && !stroke.shift
        && caps.split_diff
        && matches!(stroke.key, KeyCode::PageUp | KeyCode::PageDown)
    {
        return KeyDecision::Command(AppCommand::JumpDiffHunk {
            forward: stroke.key == KeyCode::PageDown,
        });
    }

    if stroke.ctrl && !stroke.alt {
        // Conversion transliteration stays with the IME.
        if is_ime_translit_key(stroke) {
            return if caps.ime_idle {
                KeyDecision::Ignore
            } else {
                KeyDecision::RouteToIme
            };
        }
        if matches!(
            stroke.key,
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
        ) {
            // Ctrl+Arrow word movement (Shift extends the selection).
            return if caps.draft_focus_mode {
                KeyDecision::Blocked(BlockReason::DraftFocusMode)
            } else {
                KeyDecision::DirectEdit(DirectEditOp::Arrow(stroke.key))
            };
        }
        // Ctrl+Shift+Z (Redo) is the only Ctrl shortcut that keeps Shift.
        if stroke.shift && stroke.key != KeyCode::Z {
            return KeyDecision::Ignore;
        }
        match stroke.key {
            KeyCode::R => return KeyDecision::Command(AppCommand::ForceFullRefresh),
            KeyCode::O => return KeyDecision::Command(AppCommand::CycleOrientation),
            KeyCode::L => return KeyDecision::Command(AppCommand::ToggleDirection),
            KeyCode::S => return KeyDecision::Command(AppCommand::SaveDraft),
            KeyCode::N => return KeyDecision::Command(AppCommand::NewDraft),
            KeyCode::D => return KeyDecision::Command(AppCommand::ToggleDraftFocusMode),
            KeyCode::E => return KeyDecision::Command(AppCommand::ToggleSplitScreen),
            KeyCode::B => return KeyDecision::Command(AppCommand::ToggleSplitDiff),
            KeyCode::G => return KeyDecision::Command(AppCommand::ToggleOutline),
            KeyCode::W => {
                return if caps.outline_open {
                    KeyDecision::Command(AppCommand::FocusOutline)
                } else if caps.split {
                    KeyDecision::Command(AppCommand::SwitchFocus)
                } else {
                    KeyDecision::Ignore
                };
            }
            KeyCode::A | KeyCode::C | KeyCode::X | KeyCode::V | KeyCode::Z | KeyCode::Y => {
                if let Some(decision) = blocked_edit(
                    caps,
                    stroke.key,
                    &[KeyCode::X, KeyCode::V, KeyCode::Z, KeyCode::Y],
                ) {
                    return decision;
                }
                return KeyDecision::Command(match stroke.key {
                    KeyCode::A => AppCommand::SelectAll,
                    KeyCode::C => AppCommand::Copy,
                    KeyCode::X => AppCommand::Cut,
                    KeyCode::V => AppCommand::Paste,
                    KeyCode::Z => {
                        if stroke.shift {
                            AppCommand::Redo
                        } else {
                            AppCommand::Undo
                        }
                    }
                    _ => AppCommand::Redo,
                });
            }
            _ => return KeyDecision::Ignore,
        }
    }

    if stroke.ctrl && stroke.alt {
        return KeyDecision::Ignore;
    }

    if stroke.alt {
        if matches!(stroke.key, KeyCode::PageUp | KeyCode::PageDown) {
            // Not split-diff: the former direct-edit path paged normally.
            return if stroke.shift {
                KeyDecision::Ignore
            } else {
                KeyDecision::DirectEdit(if stroke.key == KeyCode::PageUp {
                    DirectEditOp::PageUp
                } else {
                    DirectEditOp::PageDown
                })
            };
        }
        return match alt_move_direction(caps.direction, stroke.key) {
            Some(dir) => {
                if stroke.shift {
                    KeyDecision::Ignore
                } else if caps.draft_focus_mode {
                    KeyDecision::Blocked(BlockReason::DraftFocusMode)
                } else if !caps.ime_idle {
                    KeyDecision::Ignore
                } else if caps.read_only {
                    KeyDecision::Blocked(BlockReason::ReadOnly)
                } else {
                    KeyDecision::Command(AppCommand::MoveParagraph(dir))
                }
            }
            None => KeyDecision::Ignore,
        };
    }

    // Plain strokes: while composing the IME owns them (falling back to
    // direct edits only when it declines); while idle, navigation/edit
    // keys go direct and text input routes through the IME.
    if !caps.ime_idle {
        return KeyDecision::RouteToIme;
    }
    if caps.draft_focus_mode
        && matches!(
            stroke.key,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::ForwardDelete
        )
    {
        return KeyDecision::Blocked(BlockReason::DraftFocusMode);
    }
    if caps.read_only
        && matches!(
            stroke.key,
            KeyCode::Backspace | KeyCode::ForwardDelete | KeyCode::Tab
        )
    {
        return KeyDecision::Blocked(BlockReason::ReadOnly);
    }
    match direct_edit_op_for_stroke(stroke) {
        Some(op) => KeyDecision::DirectEdit(op),
        None => KeyDecision::RouteToIme,
    }
}

/// Pure `state + stroke -> decision` table. `OverlayMenu` Escape and
/// Ctrl/Alt chords dismiss only; other strokes re-resolve against the
/// context underneath the menu (outline-focused or editor).
pub(super) fn resolve_key(
    ctx: InputContext,
    caps: EditorKeyCaps,
    stroke: HardwareKeyStroke,
) -> KeyDecision {
    match ctx {
        InputContext::PairingModal => resolve_pairing(stroke),
        InputContext::RecoveryModal => resolve_recovery(stroke),
        InputContext::OverlayMenu => {
            if stroke.key == KeyCode::Escape || stroke.ctrl || stroke.alt {
                KeyDecision::DismissMenuOnly
            } else if caps.outline_focused {
                resolve_outline(caps, stroke)
            } else {
                resolve_editor(caps, stroke)
            }
        }
        InputContext::OutlineList => resolve_outline(caps, stroke),
        InputContext::Editor => resolve_editor(caps, stroke),
    }
}

impl WriterApp {
    /// Single derivation of the focus state shared by keyboard and
    /// touch routing (see [`InputContext`] priority order).
    pub(crate) fn input_context(&self) -> InputContext {
        if self.bt.active_pairing_prompt().is_some() {
            InputContext::PairingModal
        } else if self.menu.open {
            InputContext::OverlayMenu
        } else if self.has_pending_recovery() {
            InputContext::RecoveryModal
        } else if self.outline_open() && self.outline_focused() {
            InputContext::OutlineList
        } else {
            InputContext::Editor
        }
    }

    pub(super) fn editor_key_caps(&self) -> EditorKeyCaps {
        let primary_doc_id = self.pane(super::PaneId::Primary).document_id;
        let primary_read_only = self
            .document(primary_doc_id)
            .is_some_and(|doc| doc.is_read_only());
        EditorKeyCaps {
            direction: self.config().direction,
            ime_idle: self.ime.phase() == ImePhase::Idle,
            split: self.workspace.is_split(),
            split_diff: self.is_split_diff_active(),
            outline_open: self.outline_open(),
            outline_focused: self.outline_focused(),
            draft_focus_mode: self.config().draft_focus_mode,
            // Outline section moves act on the primary document; the
            // editor acts on the active pane's document.
            read_only: if self.outline_focused() {
                primary_read_only
            } else {
                self.active_document().is_read_only()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> EditorKeyCaps {
        EditorKeyCaps {
            direction: WritingDirection::Horizontal,
            ime_idle: true,
            split: false,
            split_diff: false,
            outline_open: false,
            outline_focused: false,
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
        for key in [KeyCode::A, KeyCode::X, KeyCode::Y, KeyCode::S, KeyCode::O] {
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
        assert!(should_log_key(
            InputContext::Editor,
            HardwareKeyStroke::simple(KeyCode::Backspace),
            KeyDecision::Blocked(BlockReason::ReadOnly),
            false
        ));
    }
}
