//! Execution dispatch for resolved [`AppCommand`] actions.

use crate::app::keymap::AppCommand;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{
    clamp_font_size, clamp_font_weight, font_weight_jp_label, WriterFontFamily, WritingDirection,
};

impl WriterApp {
    /// Executes an [`AppCommand`] resolved by `keymap.rs`. All
    /// stroke-to-command parsing lives in the keymap; this is the
    /// single execution dispatch for editor/outline/modal commands.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub(super) fn execute_command_with_hw(
        &mut self,
        cmd: AppCommand,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> RefreshMode {
        match cmd {
            AppCommand::ForceFullRefresh => {
                self.clear_phantom_gap();
                RefreshMode::ForceFull
            }
            AppCommand::AdjustBrightness(delta) => self.adjust_frontlight_brightness(delta, hw),
            AppCommand::AdjustWarmth(delta) => self.adjust_frontlight_warmth(delta, hw),
            AppCommand::AdjustFontSize(delta) => self.adjust_font_size(delta),
            AppCommand::AdjustFontWeight(delta) => self.adjust_font_weight(delta),
            AppCommand::CycleFontFamily => self.cycle_font_family(),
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
            AppCommand::OpenLexicon => self.open_lexicon_from_cursor(),
            AppCommand::OpenFuriganaEdit => self.open_furigana_edit_from_cursor(),
            AppCommand::ToggleAutoRubyMode => {
                let next = !self.config().auto_ruby_mode;
                self.update_config(|config| config.auto_ruby_mode = next);
                self.set_notice(if next {
                    "自動ルビ ON"
                } else {
                    "自動ルビ OFF"
                });
                RefreshMode::QualityGc16
            }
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
            AppCommand::PairingCancel => crate::app::surfaces::pairing::cancel_active_pairing(self),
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

    fn adjust_frontlight_brightness(
        &mut self,
        delta: i8,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> RefreshMode {
        let cur = self.device_state().brightness;
        let next = (cur as i16 + delta as i16).clamp(0, 100) as u8;
        let notice = if next == 0 {
            "明るさ: 消灯 (0%)".to_string()
        } else {
            format!("明るさ: {}%", next)
        };
        if next != cur {
            self.update_config(|config| config.brightness = Some(next));
            if let Some(hw) = hw {
                hw.set_frontlight(Some(next), None);
                self.set_device_state(hw.read_state());
            } else {
                let mut st = self.device_state();
                st.brightness = next;
                self.set_device_state(st);
            }
            if !self.menu.is_open() {
                self.set_notice(notice);
            }
            RefreshMode::QualityGc16
        } else if self.menu.is_open() || self.status_notice() == Some(notice.as_str()) {
            RefreshMode::None
        } else {
            self.set_notice(notice);
            RefreshMode::QualityGc16
        }
    }

    fn adjust_frontlight_warmth(
        &mut self,
        delta: i8,
        hw: Option<&mut dyn HardwareBackend>,
    ) -> RefreshMode {
        let cur = self.device_state().warmth;
        let next = (cur as i16 + delta as i16).clamp(0, 100) as u8;
        let notice = if self.device_state().brightness == 0 {
            format!("色温度: {}% (消灯中)", next)
        } else {
            format!("色温度: {}%", next)
        };
        if next != cur {
            self.update_config(|config| config.warmth = Some(next));
            if let Some(hw) = hw {
                hw.set_frontlight(None, Some(next));
                self.set_device_state(hw.read_state());
            } else {
                let mut st = self.device_state();
                st.warmth = next;
                self.set_device_state(st);
            }
            if !self.menu.is_open() {
                self.set_notice(notice);
            }
            RefreshMode::QualityGc16
        } else if self.menu.is_open() || self.status_notice() == Some(notice.as_str()) {
            RefreshMode::None
        } else {
            self.set_notice(notice);
            RefreshMode::QualityGc16
        }
    }

    fn adjust_font_size(&mut self, delta: i16) -> RefreshMode {
        let cur = self.config().font_size_px;
        let next = clamp_font_size((cur as i32 + delta as i32).max(0) as u16);
        let notice = format!("文字サイズ: {}px", next);
        if next != cur {
            self.clear_phantom_gap();
            self.update_config(|config| config.font_size_px = next);
            self.set_notice(notice);
            RefreshMode::QualityGc16
        } else if self.status_notice() == Some(notice.as_str()) {
            RefreshMode::None
        } else {
            self.set_notice(notice);
            RefreshMode::QualityGc16
        }
    }

    fn adjust_font_weight(&mut self, delta: i8) -> RefreshMode {
        let cur = self.config().font_weight;
        let next = clamp_font_weight(cur.saturating_add(delta));
        let notice = if self.config().font_family.is_variable_weight() {
            format!("文字の太さ: {}", font_weight_jp_label(next))
        } else {
            format!(
                "文字の太さ: {}（{}は固定）",
                font_weight_jp_label(next),
                self.config().font_family.jp_label()
            )
        };
        if next != cur {
            self.clear_phantom_gap();
            self.update_config(|config| config.font_weight = next);
            self.set_notice(notice);
            RefreshMode::QualityGc16
        } else if self.status_notice() == Some(notice.as_str()) {
            RefreshMode::None
        } else {
            self.set_notice(notice);
            RefreshMode::QualityGc16
        }
    }

    fn cycle_font_family(&mut self) -> RefreshMode {
        let next = match self.config().font_family {
            WriterFontFamily::Mincho => WriterFontFamily::Gothic,
            WriterFontFamily::Gothic => WriterFontFamily::Kyokasho,
            WriterFontFamily::Kyokasho => WriterFontFamily::Mincho,
        };
        self.clear_phantom_gap();
        self.update_config(|config| config.font_family = next);
        self.set_notice(format!("書体: {}", next.jp_label()));
        RefreshMode::QualityGc16
    }
}
