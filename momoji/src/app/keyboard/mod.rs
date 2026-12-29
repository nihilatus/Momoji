//! Keyboard event entry point, focus-context routing via `app::surfaces`,
//! read-only guard, and hotplug lifecycle handling.

mod auto_ruby;
mod commands;
mod direct_edit;
mod ime_bridge;

pub(in crate::app) use ime_bridge::{
    sanitize_ruby_text, truncate_to_grapheme_limit, AutoRubyCommitPolicy, CommitImeOptions,
    MAX_RUBY_READING_GRAPHEMES,
};

use crate::app::keymap::{
    format_key_stroke, resolve_frontlight_key, resolve_key, should_log_key, AppCommand,
    BlockReason, InputContext, KeyDecision,
};
use crate::app::surfaces::ModalKeyResult;
use crate::app::{RefreshMode, TeardownReason, WriterApp, READ_ONLY_NOTICE};
use crate::bluetooth::BtCommand;
use crate::hardware::HardwareBackend;
use crate::input::KeyboardLifecycle;
use crate::kernel::HardwareKeyStroke;

impl WriterApp {
    pub fn handle_key_stroke(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        self.handle_key_stroke_opt_hw(stroke, None)
    }

    pub fn handle_key_stroke_with_hw<H: HardwareBackend>(
        &mut self,
        stroke: HardwareKeyStroke,
        hw: &mut H,
    ) -> RefreshMode {
        self.handle_key_stroke_opt_hw(stroke, Some(hw))
    }

    fn handle_key_stroke_opt_hw(
        &mut self,
        stroke: HardwareKeyStroke,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> RefreshMode {
        let ctx = self.input_context();
        let ime_jp_before = self.config().ime.native_mode;
        let ime_control_key = self.ime.is_ime_control_key(stroke, self.config().ime);
        let (mode, decision) = self.handle_key_stroke_inner(stroke, hw);
        // Keep pane cursor records authoritative after any routed edit:
        // the active pane mirrors its buffer, and a same-draft inactive
        // pane's cursor is translated through the intervening BufferEdits.
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.sync_inactive_pane_with_document();
        // Split-diff viewport synchronization is NOT unconditional
        // here. Alt+PageUp/Down diff jumps and Ctrl+W pane
        // switches position both panes deliberately; syncing afterwards
        // would map the active pane's anchor paragraph across the diff
        // (e.g. a pure Deleted hunk's right-side anchor lands on the
        // following Equal paragraph) and scroll the just-jumped
        // paragraphs out of the other pane. Sync instead fires only at
        // the sites that genuinely move, page, edit, or open split-diff
        // (see `split_diff_sync_snapshot` callers below).
        // Single-exit [key] diagnostic: only non-text strokes log
        // (see `should_log_key`), never resolved manuscript text.
        let ime_jp_after = self.config().ime.native_mode;
        let ime_jp_changed = ime_jp_before != ime_jp_after;
        if should_log_key(ctx, stroke, decision, ime_jp_changed, ime_control_key) {
            if ime_jp_changed {
                eprintln!(
                    "[key] ctx={ctx:?} stroke={} => {decision:?} ime_jp={ime_jp_before}->{ime_jp_after} refresh={mode:?}",
                    format_key_stroke(stroke)
                );
            } else {
                eprintln!(
                    "[key] ctx={ctx:?} stroke={} => {decision:?} refresh={mode:?}",
                    format_key_stroke(stroke)
                );
            }
        }
        mode
    }

    /// Snapshot of the active pane state that counts as "the user moved,
    /// paged, or edited" for split-diff synchronized scrolling: buffer
    /// cursor, edit version, and manual paging position. Sites that
    /// change any of these (and only those) re-sync the other pane.
    pub(super) fn split_diff_sync_snapshot(&self) -> (usize, u64, Option<usize>) {
        (
            self.doc_buffer().cursor(),
            self.doc_buffer().edit_version(),
            self.viewport().manual_start_unit,
        )
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn handle_key_stroke_inner(
        &mut self,
        stroke: HardwareKeyStroke,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> (RefreshMode, KeyDecision) {
        if let Some(cmd) = resolve_frontlight_key(stroke) {
            let mode = self.execute_command_with_hw(cmd, hw);
            return (mode, KeyDecision::Command(cmd));
        }
        let mut was_modal_dismissed = false;
        if let Some(modal) = self.active_modal() {
            match modal.handle_key(self, stroke) {
                ModalKeyResult::Consumed { refresh, decision }
                | ModalKeyResult::CloseOnly { refresh, decision } => return (refresh, decision),
                ModalKeyResult::CloseAndForward => {
                    if self.active_modal().is_some() {
                        return (RefreshMode::ForceFull, KeyDecision::DismissMenuOnly);
                    }
                    was_modal_dismissed = true;
                }
            }
        }
        let caps = self.editor_key_caps(stroke);
        let target_ctx = if self.outline_open() && self.outline_focused() {
            InputContext::OutlineList
        } else {
            InputContext::Editor
        };
        let decision = resolve_key(target_ctx, caps, stroke);
        let mode = self.dispatch_non_modal_decision(decision, stroke, was_modal_dismissed, hw);
        (mode, decision)
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn dispatch_non_modal_decision(
        &mut self,
        decision: KeyDecision,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> RefreshMode {
        match decision {
            KeyDecision::DismissMenuOnly => RefreshMode::ForceFull,
            KeyDecision::Ignore => {
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::None
                }
            }
            KeyDecision::Blocked(BlockReason::DraftFocusMode) => {
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::None
                }
            }
            KeyDecision::Blocked(BlockReason::ReadOnly) => self
                .reject_if_read_only(was_menu_open)
                .unwrap_or(RefreshMode::QualityGc16),
            KeyDecision::Command(cmd) => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let mode = self.execute_command_with_hw(cmd, hw);
                // Split-diff sync for genuine edits through Ctrl
                // shortcuts (select-all/copy/cut/paste/undo/redo).
                // Excluded: pane switches and split-diff toggles,
                // whose activation paths sync (or deliberately do
                // not) exactly once themselves.
                if command_triggers_split_diff_sync(cmd)
                    && sync_snapshot != self.split_diff_sync_snapshot()
                {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
            KeyDecision::DirectEdit(op) => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let mode = self.execute_direct_edit(op, stroke, was_menu_open);
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
            KeyDecision::RouteToIme => self.route_through_ime(stroke, was_menu_open),
        }
    }

    pub fn handle_keyboard_lifecycle_changed(
        &mut self,
        active_name: Option<String>,
        lifecycle: KeyboardLifecycle,
    ) -> RefreshMode {
        let mut requested_live_adoption = false;
        let mut closed_overlay = false;
        match lifecycle {
            KeyboardLifecycle::ReaderAttached | KeyboardLifecycle::InputObserved => {
                if let Some(name) = active_name.as_ref() {
                    eprintln!("[app] Keyboard {:?}: {}", lifecycle, name);
                    if matches!(lifecycle, KeyboardLifecycle::ReaderAttached) {
                        let preferred_name = Some(name.clone())
                            .filter(|live| !live.trim().is_empty())
                            .or_else(|| self.config().bt_last_name.clone());
                        let mac = self.config().bt_last_mac.clone();
                        self.bt.send(BtCommand::SetReconnectTarget {
                            mac,
                            name: preferred_name,
                            prefer_live_adoption: true,
                        });
                        requested_live_adoption = true;
                    }
                }
            }
            KeyboardLifecycle::Disconnected => {
                eprintln!("[app] Keyboard reader disconnected");
                closed_overlay =
                    self.teardown_transient_modes(TeardownReason::KeyboardDisconnected);
            }
        }
        if self.active_keyboard_name() == active_name.as_deref() {
            if requested_live_adoption {
                self.bt
                    .send(BtCommand::NotifyEvdevState { connected: true });
                self.bt.send(BtCommand::Refresh);
            }
            return if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }
        eprintln!("[app] Active keyboard changed -> {:?}", active_name);
        let connected = active_name.is_some();
        self.set_active_keyboard_name(active_name.clone());
        match active_name {
            Some(name) => self.set_notice(format!("キーボード接続: {}", name)),
            None => self.set_notice("キーボード切断"),
        }
        // Inform BT worker so host-side backoff reconnect can kick in after unexpected disconnect
        // (and cancel pending retries as soon as the keyboard comes back on its own).
        self.bt.send(BtCommand::NotifyEvdevState { connected });
        // Refresh D-Bus state whenever live adoption was requested (even if the Bluetooth tab is
        // closed) or while the Bluetooth tab is open to keep its device list in sync.
        if requested_live_adoption || self.menu.is_bluetooth_tab_open() {
            self.bt.send(BtCommand::Refresh);
        }
        if closed_overlay {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        }
    }

    /// Read-only guard shared by keyboard edit routes: when the active
    /// document is read-only, shows the read-only notice and returns the
    /// refresh mode for the rejection (`ForceFull` when a menu was just
    /// closed, otherwise `QualityGc16`). Returns `None` when writable.
    pub(in crate::app) fn reject_if_read_only(
        &mut self,
        was_menu_open: bool,
    ) -> Option<RefreshMode> {
        if !self.active_document().is_read_only() {
            return None;
        }
        self.set_notice(READ_ONLY_NOTICE);
        Some(if was_menu_open {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        })
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
fn command_triggers_split_diff_sync(cmd: AppCommand) -> bool {
    match cmd {
        AppCommand::SelectAll
        | AppCommand::Copy
        | AppCommand::Cut
        | AppCommand::Paste
        | AppCommand::Undo
        | AppCommand::Redo => true,
        AppCommand::ForceFullRefresh
        | AppCommand::AdjustBrightness(_)
        | AppCommand::AdjustWarmth(_)
        | AppCommand::AdjustFontSize(_)
        | AppCommand::AdjustFontWeight(_)
        | AppCommand::CycleFontFamily
        | AppCommand::CycleOrientation
        | AppCommand::ToggleDirection
        | AppCommand::SaveDraft
        | AppCommand::NewDraft
        | AppCommand::ToggleDraftFocusMode
        | AppCommand::ToggleSplitScreen
        | AppCommand::ToggleSplitDiff
        | AppCommand::ToggleOutline
        | AppCommand::OpenLexicon
        | AppCommand::OpenFuriganaEdit
        | AppCommand::ToggleAutoRubyMode
        | AppCommand::FocusOutline
        | AppCommand::SwitchFocus
        | AppCommand::MoveParagraph(_)
        | AppCommand::MoveOutlineSection(_)
        | AppCommand::JumpDiffHunk { .. }
        | AppCommand::OutlineMoveSelection(_)
        | AppCommand::OutlineJumpSelected
        | AppCommand::OutlineReturnToEditor
        | AppCommand::PairingCancel
        | AppCommand::RecoveryAccept
        | AppCommand::RecoveryDiscard
        | AppCommand::RecoveryDefer => false,
    }
}

#[cfg(test)]
mod tests;
