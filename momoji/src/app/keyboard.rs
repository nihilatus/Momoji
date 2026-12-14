use super::{RefreshMode, WriterApp};
use crate::ime::{HardwareKeyStroke, ImeKeyOutcome, ImePhase, KeyCode, WritingDirection};
use crate::writer::cjk_rules::{next_cluster_end, prev_cluster_start};
use crate::writer::{move_cursor_horizontal, move_cursor_vertical_rl};

impl WriterApp {
    pub fn handle_key_stroke(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        if let Some(prompt) = self.bt.active_pairing_prompt().cloned() {
            if stroke.ctrl && !stroke.alt && stroke.key == KeyCode::R {
                return RefreshMode::ForceFull;
            }
            if !stroke.ctrl
                && !stroke.alt
                && stroke.key == KeyCode::Escape
                && self.bt.cancel_pairing_prompt(prompt.id)
            {
                self.last_rendered_pairing_prompt_id = None;
                return RefreshMode::ForceFull;
            }
            return RefreshMode::None;
        }

        // 0. Startup recovery modal confirmation ([Y] recover / [N] discard / [Esc] defer)
        if !self.menu_open && self.has_pending_recovery() {
            if stroke.ctrl && !stroke.alt && stroke.key == KeyCode::R {
                return RefreshMode::ForceFull;
            }
            if !stroke.ctrl && !stroke.alt {
                return match stroke.key {
                    KeyCode::Y => {
                        self.accept_current_recovery();
                        RefreshMode::ForceFull
                    }
                    KeyCode::N => {
                        self.discard_current_recovery();
                        RefreshMode::ForceFull
                    }
                    KeyCode::Escape => {
                        self.defer_current_recovery();
                        RefreshMode::ForceFull
                    }
                    _ => RefreshMode::None,
                };
            }
            return RefreshMode::None;
        }

        // Close the overlay before processing keyboard shortcuts or edits.
        let was_menu_open = self.menu_open;
        if was_menu_open {
            self.menu_open = false;
            self.exit_confirm_armed = false;
            if stroke.key == KeyCode::Escape {
                return RefreshMode::ForceFull;
            }
            if stroke.ctrl || stroke.alt {
                return RefreshMode::ForceFull;
            }
        }

        // 1. Global Ctrl shortcuts & Alt+Arrow paragraph moves
        if let Some(mode) = self.handle_global_ctrl_shortcut(stroke) {
            return mode;
        }
        if let Some(mode) = self.handle_alt_paragraph_move(stroke) {
            return mode;
        }

        // 2. Route through Japanese IME
        let was_idle_with_sel =
            self.ime.phase() == ImePhase::Idle && self.doc_buffer.has_selection();
        let mut ime_prefs = self.config.ime;
        let preceding = self.doc_buffer.preceding_context(4);
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());

        let outcome = self.ime.handle_key(
            stroke,
            &mut ime_prefs,
            self.config.direction,
            &preceding,
            vis_range,
        );
        if ime_prefs != self.config.ime {
            self.update_config(|config| config.ime = ime_prefs);
        }
        self.sync_learning_dirty();

        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                self.clear_phantom_gap();
                if !commit_text.is_empty() || delete_before_chars > 0 {
                    self.doc_buffer
                        .apply_ime_commit(&commit_text, delete_before_chars);
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                } else if was_idle_with_sel && self.ime.phase() != ImePhase::Idle {
                    self.doc_buffer.delete_selection();
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                } else {
                    self.viewport.reset_to_cursor();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            ImeKeyOutcome::NotHandled => {
                let mode = self.handle_direct_edit(stroke, was_menu_open);
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
        }
    }

    fn handle_global_ctrl_shortcut(&mut self, stroke: HardwareKeyStroke) -> Option<RefreshMode> {
        if !stroke.ctrl || stroke.alt {
            return None;
        }
        let is_idle = self.ime.phase() == ImePhase::Idle;
        let allow_edit = is_idle && !self.config.draft_focus_mode;

        let mode = match stroke.key {
            KeyCode::R => {
                self.clear_phantom_gap();
                RefreshMode::ForceFull
            }
            KeyCode::O => {
                self.clear_phantom_gap();
                let orientation = self.config.orientation.next();
                self.update_config(|config| config.orientation = orientation);
                self.set_notice(format!(
                    "画面の向き: {}",
                    self.config.orientation.jp_label()
                ));
                RefreshMode::ForceFull
            }
            KeyCode::L => {
                self.clear_phantom_gap();
                let direction = match self.config.direction {
                    WritingDirection::VerticalRl => WritingDirection::Horizontal,
                    WritingDirection::Horizontal => WritingDirection::VerticalRl,
                };
                self.update_config(|config| config.direction = direction);
                RefreshMode::ForceFull
            }
            KeyCode::S => {
                self.clear_phantom_gap();
                let flush = self.flush_and_save_draft_result(true);
                if flush.manuscript_saved() {
                    self.log_auxiliary_flush_failure("Ctrl+S", &flush);
                }
                RefreshMode::QualityGc16
            }
            KeyCode::N => {
                if self.create_and_switch_new_draft() {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            KeyCode::D => {
                let focus_mode = !self.config.draft_focus_mode;
                self.update_config(|config| config.draft_focus_mode = focus_mode);
                self.set_notice(if self.config.draft_focus_mode {
                    "集中打稿モード ON"
                } else {
                    "通常編集モード"
                });
                RefreshMode::QualityGc16
            }
            KeyCode::A if allow_edit => {
                if self.doc_buffer.select_all() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::C if allow_edit => {
                if let Some(res) = self.doc_buffer.copy_selection_or_paragraph() {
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
            KeyCode::X if allow_edit => {
                self.clear_phantom_gap();
                if let Some(res) = self.doc_buffer.cut_selection_or_paragraph() {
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
            KeyCode::V if allow_edit => {
                self.clear_phantom_gap();
                if !self.clipboard.is_empty() {
                    let text = self.clipboard.clone();
                    self.doc_buffer.insert(&text);
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Z if allow_edit => {
                self.clear_phantom_gap();
                let ok = if stroke.shift {
                    self.doc_buffer.redo()
                } else {
                    self.doc_buffer.undo()
                };
                if ok {
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Y if allow_edit => {
                self.clear_phantom_gap();
                if self.doc_buffer.redo() {
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            _ => return None,
        };
        Some(mode)
    }

    fn handle_alt_paragraph_move(&mut self, stroke: HardwareKeyStroke) -> Option<RefreshMode> {
        if !stroke.alt
            || stroke.ctrl
            || self.ime.phase() != ImePhase::Idle
            || self.config.draft_focus_mode
        {
            return None;
        }
        let dir = match self.config.direction {
            WritingDirection::Horizontal => match stroke.key {
                KeyCode::Up => -1,
                KeyCode::Down => 1,
                _ => 0,
            },
            WritingDirection::VerticalRl => match stroke.key {
                KeyCode::Right | KeyCode::Up => -1,
                KeyCode::Left | KeyCode::Down => 1,
                _ => 0,
            },
        };
        if dir == 0 {
            return None;
        }
        self.clear_phantom_gap();
        if self.doc_buffer.move_selected_paragraphs(dir) {
            self.mark_doc_dirty();
            self.viewport.reset_to_cursor();
            Some(RefreshMode::QualityGc16)
        } else {
            Some(RefreshMode::None)
        }
    }

    fn handle_direct_edit(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        if self.config.draft_focus_mode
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
            return if was_menu_open {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }

        let had_sel = self.doc_buffer.has_selection();
        match stroke.key {
            KeyCode::Escape => {
                if self.doc_buffer.clear_selection() {
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Backspace => {
                let prev_cursor = self.doc_buffer.cursor();
                let pending_deleted =
                    if !had_sel && prev_cursor > 0 && prev_cursor < self.doc_buffer.text().len() {
                        let text = self.doc_buffer.text();
                        let prev = prev_cluster_start(text, prev_cursor);
                        (prev < prev_cursor).then(|| (prev, text[prev..prev_cursor].to_string()))
                    } else {
                        None
                    };
                if self.doc_buffer.backspace() {
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                    if let Some((expected_cursor, deleted)) = pending_deleted {
                        let new_cursor = self.doc_buffer.cursor();
                        if new_cursor == expected_cursor
                            && new_cursor < self.doc_buffer.text().len()
                        {
                            self.record_phantom_delete(new_cursor, &deleted, false);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::ForwardDelete => {
                let prev_cursor = self.doc_buffer.cursor();
                let old_len = self.doc_buffer.text().len();
                let pending_deleted = if !had_sel && prev_cursor < old_len {
                    let text = self.doc_buffer.text();
                    let next = next_cluster_end(text, prev_cursor);
                    (prev_cursor < next && next < old_len)
                        .then(|| text[prev_cursor..next].to_string())
                } else {
                    None
                };
                if self.doc_buffer.delete_forward() {
                    self.mark_doc_dirty();
                    self.viewport.reset_to_cursor();
                    if let Some(deleted) = pending_deleted {
                        let del_len = old_len.saturating_sub(self.doc_buffer.text().len());
                        if self.doc_buffer.cursor() == prev_cursor
                            && prev_cursor < self.doc_buffer.text().len()
                            && del_len == deleted.len()
                        {
                            self.record_phantom_delete(prev_cursor, &deleted, true);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Tab => {
                self.clear_phantom_gap();
                self.doc_buffer.insert("\u{3000}");
                self.mark_doc_dirty();
                self.viewport.reset_to_cursor();
                RefreshMode::QualityGc16
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
                self.clear_phantom_gap();
                let moved = if stroke.ctrl {
                    match stroke.key {
                        KeyCode::Left | KeyCode::Up => self.doc_buffer.move_word_left(stroke.shift),
                        _ => self.doc_buffer.move_word_right(stroke.shift),
                    }
                } else {
                    let target = match self.config.direction {
                        WritingDirection::VerticalRl => move_cursor_vertical_rl(
                            self.doc_buffer.text(),
                            self.doc_buffer.cursor(),
                            self.viewport.last_rows_per_col,
                            stroke.key,
                        ),
                        WritingDirection::Horizontal => {
                            let fam = self.config.font_family;
                            let sz = self.config.font_size_px as f32;
                            let wt = self.config.font_weight;
                            let fonts = &mut self.fonts;
                            move_cursor_horizontal(
                                self.doc_buffer.text(),
                                self.doc_buffer.cursor(),
                                self.viewport.last_horizontal_max_width,
                                sz,
                                stroke.key,
                                |cl| fonts.measure_text(cl, fam, sz, wt),
                            )
                        }
                    };
                    self.doc_buffer.move_cursor(target, stroke.shift)
                };
                if moved {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Home => {
                self.clear_phantom_gap();
                if self.doc_buffer.move_line_start(stroke.shift) {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::End => {
                self.clear_phantom_gap();
                if self.doc_buffer.move_line_end(stroke.shift) {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::PageUp => {
                if self.viewport.page_prev() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::PageDown => {
                if self.viewport.page_next() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            _ => RefreshMode::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{stop_test_app, test_app};

    #[test]
    fn backspace_and_forward_delete_capture_single_cluster_phantom_gap() {
        let (mut app, root) = test_app("phantom_delete_clusters");
        let initial = "あか\u{3099}🇯🇵い";
        app.doc_buffer.set_text(initial, None, true);
        let after_nfd = "あか\u{3099}".len();
        app.doc_buffer.move_cursor(after_nfd, false);

        // Mid-document Backspace deletes NFD cluster "か\u{3099}" and keeps tail anchored
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer.text(), "あ🇯🇵い");
        let gap = app
            .phantom_gap
            .as_ref()
            .expect("phantom gap after backspace");
        assert_eq!(gap.anchor_byte, "あ".len());
        assert_eq!(gap.hidden_text, "か\u{3099}");
        assert!(!gap.cursor_at_gap_end);

        // Consecutive ForwardDelete deletes flag cluster "🇯🇵" and merges into the same gap
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer.text(), "あい");
        let gap = app
            .phantom_gap
            .as_ref()
            .expect("phantom gap after forward delete");
        assert_eq!(gap.anchor_byte, "あ".len());
        assert_eq!(gap.hidden_text, "か\u{3099}🇯🇵");
        assert!(gap.cursor_at_gap_end);

        // Deleting the final cluster leaves no tail, so phantom gap clears
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer.text(), "あ");
        assert!(app.phantom_gap.is_none());

        // Backspace at document end also clears phantom gap
        app.doc_buffer.set_text("あいう", None, true);
        app.doc_buffer.move_cursor("あ".len(), false);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete));
        assert!(app.phantom_gap.is_some());
        app.doc_buffer
            .move_cursor(app.doc_buffer.text().len(), false);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
        assert!(app.phantom_gap.is_none());

        // Deleting a newline clears phantom gap
        app.doc_buffer.set_text("あ\nい", None, true);
        app.doc_buffer.move_cursor("あ\n".len(), false);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
        assert_eq!(app.doc_buffer.text(), "あい");
        assert!(app.phantom_gap.is_none());

        // Deleting an active selection clears phantom gap
        app.doc_buffer.set_text("あいう", None, true);
        app.doc_buffer.move_cursor("あ".len(), false);
        app.doc_buffer.move_cursor("あい".len(), true);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
        assert_eq!(app.doc_buffer.text(), "あう");
        assert!(app.phantom_gap.is_none());

        stop_test_app(app, &root);
    }
}
