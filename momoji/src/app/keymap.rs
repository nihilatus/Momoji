//! Centralized keyboard routing: a single focus state plus a pure
//! `stroke -> KeyDecision` table shared by the editor, outline, menus
//! and modals. `resolve_key` never touches `WriterApp`; execution of
//! the resulting [`AppCommand`] / [`DirectEditOp`] stays in
//! `keyboard/`, `surfaces/`, `outline.rs`, and `diff_mode.rs`.
//!
//! The IME boundary is preserved: Japanese mode toggles
//! (`Ctrl+Space`, `Ctrl+;`, `Alt+Grave`, JIS keys), conversion-period
//! transliteration (`Ctrl+U/I/K/P`, `F6..F10`, `Muhenkan`), and plain
//! `Henkan`/`Muhenkan` dual-use conversion / idle mode-switch keys are only
//! *classified* here ([`is_ime_control_key`]); `ime::JapaneseImeController`
//! still executes them via `handle_key`.

use super::WriterApp;
use crate::ime::ImePhase;
use crate::kernel::{HardwareKeyStroke, KeyCode, WritingDirection, FONT_SIZE_STEP_PX};

/// Single source of truth for keyboard/touch focus priority.
///
/// Priority (highest first): pairing modal > overlay menu > recovery
/// modal > editor overlay > outline list > editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputContext {
    PairingModal,
    OverlayMenu,
    RecoveryModal,
    EditorOverlay,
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
    /// Whether another modal sits beneath `OverlayMenu` (when true,
    /// closing the menu must not forward keys into editor/outline or
    /// accidentally confirm the lower modal).
    pub modal_under_menu: bool,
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
    AdjustBrightness(i8),
    AdjustWarmth(i8),
    AdjustFontSize(i16),
    AdjustFontWeight(i8),
    CycleFontFamily,
    CycleOrientation,
    ToggleDirection,
    SaveDraft,
    NewDraft,
    ToggleDraftFocusMode,
    ToggleSplitScreen,
    ToggleSplitDiff,
    ToggleOutline,
    /// `Ctrl+T` in the editor: open the dictionary/synonym lookup overlay.
    OpenLexicon,
    /// `Ctrl+J` in the editor: open the isolated furigana (Ruby) editor overlay.
    OpenFuriganaEdit,
    /// `Ctrl+Shift+J` / `Shift+KatakanaHiragana` in the editor: toggle persistent auto-ruby mode.
    ToggleAutoRubyMode,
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
    /// Let `ime.handle_key` run (falling back to direct edits only when idle).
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
/// (mirrors `ime/controller::is_mode_toggle_stroke` plus the
/// `Kana`/`Eisu` arms of `handle_key`).
pub(super) fn is_ime_mode_toggle_key(stroke: HardwareKeyStroke) -> bool {
    stroke.key == KeyCode::ZenkakuHankaku
        || stroke.key == KeyCode::Kana
        || stroke.key == KeyCode::Eisu
        || (stroke.ctrl && !stroke.alt && matches!(stroke.key, KeyCode::Space | KeyCode::Semicolon))
        || (stroke.alt && !stroke.ctrl && stroke.key == KeyCode::Grave)
}

/// Global frontlight shortcuts (`F1`/`F2` brightness ±2%, `Shift+F1`/`F2` warmth ±5%).
/// Active in every context, including keeping `OverlayMenu` open for live slider feedback.
pub(in crate::app) fn resolve_frontlight_key(stroke: HardwareKeyStroke) -> Option<AppCommand> {
    if stroke.ctrl || stroke.alt {
        return None;
    }
    match (stroke.shift, stroke.key) {
        (false, KeyCode::F1) => Some(AppCommand::AdjustBrightness(-2)),
        (false, KeyCode::F2) => Some(AppCommand::AdjustBrightness(2)),
        (true, KeyCode::F1) => Some(AppCommand::AdjustWarmth(-5)),
        (true, KeyCode::F2) => Some(AppCommand::AdjustWarmth(5)),
        _ => None,
    }
}

/// Global full-refresh shortcut (`Ctrl+R` or plain `F5`).
pub(in crate::app) fn is_global_refresh_key(stroke: HardwareKeyStroke) -> bool {
    !stroke.alt
        && !stroke.shift
        && ((stroke.ctrl && stroke.key == KeyCode::R)
            || (!stroke.ctrl && stroke.key == KeyCode::F5))
}

fn resolve_workspace_fn_key(stroke: HardwareKeyStroke) -> Option<AppCommand> {
    if stroke.ctrl || stroke.alt {
        return None;
    }
    match (stroke.shift, stroke.key) {
        (false, KeyCode::F4) => Some(AppCommand::ToggleSplitScreen),
        (true, KeyCode::F4) => Some(AppCommand::ToggleSplitDiff),
        (false, KeyCode::F5) => Some(AppCommand::ForceFullRefresh),
        (true, KeyCode::F5) => Some(AppCommand::CycleFontFamily),
        (false, KeyCode::F11) => Some(AppCommand::AdjustFontSize(-(FONT_SIZE_STEP_PX as i16))),
        (false, KeyCode::F12) => Some(AppCommand::AdjustFontSize(FONT_SIZE_STEP_PX as i16)),
        (true, KeyCode::F11) => Some(AppCommand::AdjustFontWeight(-1)),
        (true, KeyCode::F12) => Some(AppCommand::AdjustFontWeight(1)),
        (false, KeyCode::LeftMeta) => Some(AppCommand::ToggleOutline),
        _ => None,
    }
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

/// Classification helper for IME-owned strokes (unconditional mode toggles,
/// conversion-period transliteration, and plain `Henkan`/`Muhenkan` dual-use
/// conversion / idle mode-switch keys). Execution stays in the IME.
pub(super) fn is_ime_control_key(stroke: HardwareKeyStroke) -> bool {
    is_ime_mode_toggle_key(stroke)
        || is_ime_translit_key(stroke)
        || (!stroke.ctrl && !stroke.alt && stroke.key == KeyCode::Henkan)
}

/// System/control/IME function keys that are always worth a `[key]`
/// diagnostic line in the editor (Batch 2).
pub(super) fn is_system_or_control_key(stroke: HardwareKeyStroke) -> bool {
    matches!(
        stroke.key,
        KeyCode::Escape
            | KeyCode::F1
            | KeyCode::F2
            | KeyCode::F3
            | KeyCode::F4
            | KeyCode::F5
            | KeyCode::F6
            | KeyCode::F7
            | KeyCode::F8
            | KeyCode::F9
            | KeyCode::F10
            | KeyCode::F11
            | KeyCode::F12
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
            | KeyCode::LeftMeta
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
    if let Some(cmd) = resolve_workspace_fn_key(stroke) {
        return KeyDecision::Command(cmd);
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
        // Ctrl+Shift+Z (Redo) and Ctrl+Shift+J (ToggleAutoRubyMode) keep Shift.
        if stroke.shift && !matches!(stroke.key, KeyCode::Z | KeyCode::J) {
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
            KeyCode::T => return KeyDecision::Command(AppCommand::OpenLexicon),
            KeyCode::J => {
                return KeyDecision::Command(if stroke.shift {
                    AppCommand::ToggleAutoRubyMode
                } else {
                    AppCommand::OpenFuriganaEdit
                });
            }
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

    // Plain/Shift workspace and tool function keys work even while composing.
    if let Some(cmd) = resolve_workspace_fn_key(stroke) {
        return KeyDecision::Command(cmd);
    }
    match (stroke.shift, stroke.key) {
        (false, KeyCode::F3) => return KeyDecision::Command(AppCommand::OpenLexicon),
        (false, KeyCode::KatakanaHiragana) => {
            return KeyDecision::Command(AppCommand::OpenFuriganaEdit);
        }
        (true, KeyCode::KatakanaHiragana) => {
            return KeyDecision::Command(AppCommand::ToggleAutoRubyMode);
        }
        (true, KeyCode::F3 | KeyCode::LeftMeta) => {
            return KeyDecision::Ignore;
        }
        _ => {}
    }

    // Plain strokes: while composing the IME owns them (declined strokes
    // are swallowed instead of editing behind composition); while idle,
    // navigation/edit keys go direct and text input routes through the IME.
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

/// Pure `state + stroke -> decision` table. `OverlayMenu` Escape,
/// Ctrl/Alt chords, and any stroke when a lower modal is open dismiss
/// only; other strokes re-resolve against the context underneath the
/// menu (outline-focused or editor).
#[deny(clippy::wildcard_enum_match_arm)]
pub(super) fn resolve_key(
    ctx: InputContext,
    caps: EditorKeyCaps,
    stroke: HardwareKeyStroke,
) -> KeyDecision {
    if let Some(cmd) = resolve_frontlight_key(stroke) {
        return KeyDecision::Command(cmd);
    }
    match ctx {
        InputContext::PairingModal => super::surfaces::pairing::resolve_key(stroke),
        InputContext::RecoveryModal => super::surfaces::recovery::resolve_key(stroke),
        InputContext::EditorOverlay => super::surfaces::editor_overlay::resolve_key(stroke),
        InputContext::OverlayMenu => {
            if super::surfaces::overlay_menu::is_dismiss_only_key(stroke) || caps.modal_under_menu {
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
        if let Some(modal) = self.active_modal() {
            modal.to_input_context()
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
            modal_under_menu: self.has_modal_below(super::surfaces::ActiveModal::OverlayMenu),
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
mod tests;
