//! Execution dispatch for resolved [`AppCommand`] actions.

use crate::app::keymap::AppCommand;
use crate::app::{RefreshMode, WriterApp};
use crate::kernel::WritingDirection;

impl WriterApp {
    /// Executes an [`AppCommand`] resolved by `keymap.rs`. All
    /// stroke-to-command parsing lives in the keymap; this is the
    /// single execution dispatch for editor/outline/modal commands.
    pub(super) fn execute_command(&mut self, cmd: AppCommand) -> RefreshMode {
        match cmd {
            AppCommand::ForceFullRefresh => {
                self.clear_phantom_gap();
                RefreshMode::ForceFull
            }
            AppCommand::CycleOrientation => {
                self.clear_phantom_gap();
                let orientation = self.config().orientation.next();
                self.update_config(|config| config.orientation = orientation);
                self.set_notice(format!(
                    "画面の向き: {}",
                    self.config().orientation.jp_label()
                ));
                RefreshMode::ForceFull
            }
            AppCommand::ToggleDirection => {
                self.clear_phantom_gap();
                let direction = match self.config().direction {
                    WritingDirection::VerticalRl => WritingDirection::Horizontal,
                    WritingDirection::Horizontal => WritingDirection::VerticalRl,
                };
                self.update_config(|config| config.direction = direction);
                RefreshMode::ForceFull
            }
            AppCommand::SaveDraft => {
                self.clear_phantom_gap();
                let flush = self.flush_and_save_draft_result(true);
                if flush.manuscript_saved() {
                    self.log_auxiliary_flush_failure("Ctrl+S", &flush);
                }
                RefreshMode::QualityGc16
            }
            AppCommand::NewDraft => {
                if self.create_and_switch_new_draft() {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            AppCommand::ToggleDraftFocusMode => {
                let focus_mode = !self.config().draft_focus_mode;
                self.update_config(|config| config.draft_focus_mode = focus_mode);
                self.set_notice(if self.config().draft_focus_mode {
                    "集中打稿モード ON"
                } else {
                    "通常編集モード"
                });
                RefreshMode::QualityGc16
            }
            AppCommand::ToggleSplitScreen => self.toggle_split_screen(),
            AppCommand::ToggleSplitDiff => self.toggle_split_diff(),
            AppCommand::ToggleOutline => self.toggle_outline(),
            AppCommand::FocusOutline => self.focus_outline(),
            AppCommand::SwitchFocus => {
                if self.workspace.is_split() {
                    let next = self.workspace.active_pane_id().other();
                    self.switch_active_pane(next)
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::SelectAll => {
                if self.doc_buffer_mut().select_all() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::Copy => {
                if let Some(res) = self.doc_buffer().copy_selection_or_paragraph() {
                    self.clipboard = res.text;
                    self.set_notice(if res.is_whole_paragraph {
                        "段落をコピーしました"
                    } else {
                        "コピーしました"
                    });
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::Cut => {
                self.clear_phantom_gap();
                if let Some(res) = self.doc_buffer_mut().cut_selection_or_paragraph() {
                    self.clipboard = res.text;
                    self.mark_doc_dirty();
                    self.set_notice(if res.is_whole_paragraph {
                        "段落を切り取りました"
                    } else {
                        "切り取りました"
                    });
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::Paste => {
                self.clear_phantom_gap();
                if !self.clipboard.is_empty() {
                    let text = self.clipboard.clone();
                    self.doc_buffer_mut().insert(&text);
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::Undo => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().undo() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::Redo => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().redo() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::MoveParagraph(dir) => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().move_selected_paragraphs(dir) {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    // A paragraph move is a real edit: keep the other pane aligned.
                    self.sync_split_diff_other_viewport();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::MoveOutlineSection(dir) => self.move_selected_outline_section(dir),
            AppCommand::JumpDiffHunk { forward } => self.jump_to_diff_hunk(forward),
            AppCommand::OutlineMoveSelection(mv) => self.execute_outline_selection_move(mv),
            AppCommand::OutlineJumpSelected => {
                self.refresh_outline_cache();
                let selected = self.workspace.outline_selected_index();
                self.jump_to_outline_entry(selected)
            }
            AppCommand::OutlineReturnToEditor => self.focus_primary_editor(),
            AppCommand::PairingCancel => {
                let Some(prompt) = self.bt.active_pairing_prompt().cloned() else {
                    return RefreshMode::None;
                };
                if self.bt.cancel_pairing_prompt(prompt.id) {
                    self.reset_pairing_modal_state();
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::None
                }
            }
            AppCommand::RecoveryAccept => {
                self.accept_current_recovery();
                RefreshMode::ForceFull
            }
            AppCommand::RecoveryDiscard => {
                self.discard_current_recovery();
                RefreshMode::ForceFull
            }
            AppCommand::RecoveryDefer => {
                self.defer_current_recovery();
                RefreshMode::ForceFull
            }
        }
    }
}
