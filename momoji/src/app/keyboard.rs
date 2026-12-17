use super::keymap::{
    direct_edit_op_for_stroke, format_key_stroke, resolve_key, should_log_key, AppCommand,
    BlockReason, DirectEditOp, InputContext, KeyDecision,
};
use super::{RefreshMode, WriterApp};
use crate::bluetooth::BtCommand;
use crate::ime::{HardwareKeyStroke, ImeKeyOutcome, ImePhase, KeyCode, WritingDirection};
use crate::input::KeyboardLifecycle;
use crate::ui::MenuTab;
use crate::writer::{CursorMoveDirection, PhantomDeletionGap};
use std::time::Duration;

const DELETE_REFLOW_DELAY: Duration = Duration::from_millis(400);

/// Side-effect switches for
/// [`WriterApp::commit_ime_into_active_document_with`]. Defaults match
/// the plain commit path: read-only notice shown, no phantom clear,
/// no inactive-pane sync, viewport reset to the cursor.
#[derive(Debug, Clone, Copy)]
pub(super) struct CommitImeOptions {
    pub show_read_only_notice: bool,
    pub sync_inactive_pane: bool,
    pub clear_phantom_gap: bool,
    pub reset_viewport: bool,
}

impl Default for CommitImeOptions {
    fn default() -> Self {
        Self {
            show_read_only_notice: true,
            sync_inactive_pane: false,
            clear_phantom_gap: false,
            reset_viewport: true,
        }
    }
}

impl WriterApp {
    pub fn handle_key_stroke(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        let ctx = self.input_context();
        let ime_jp_before = self.config().ime.japanese_mode;
        let (mode, decision) = self.handle_key_stroke_inner(stroke);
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
        let ime_jp_after = self.config().ime.japanese_mode;
        let ime_jp_changed = ime_jp_before != ime_jp_after;
        if should_log_key(ctx, stroke, decision, ime_jp_changed) {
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
    fn split_diff_sync_snapshot(&self) -> (usize, u64, Option<usize>) {
        (
            self.doc_buffer().cursor(),
            self.doc_buffer().edit_version(),
            self.viewport().manual_start_unit,
        )
    }

    fn handle_key_stroke_inner(&mut self, stroke: HardwareKeyStroke) -> (RefreshMode, KeyDecision) {
        let ctx = self.input_context();
        let caps = self.editor_key_caps();
        let was_menu_open = ctx == InputContext::OverlayMenu;
        if was_menu_open {
            self.menu.dismiss_for_key();
        }
        let decision = resolve_key(ctx, caps, stroke);
        let mode = match decision {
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
                let mode = self.execute_command(cmd);
                // Split-diff sync for genuine edits through Ctrl
                // shortcuts (select-all/copy/cut/paste/undo/redo).
                // Excluded: pane switches and split-diff toggles,
                // whose activation paths sync (or deliberately do
                // not) exactly once themselves.
                if matches!(
                    cmd,
                    AppCommand::SelectAll
                        | AppCommand::Copy
                        | AppCommand::Cut
                        | AppCommand::Paste
                        | AppCommand::Undo
                        | AppCommand::Redo
                ) && sync_snapshot != self.split_diff_sync_snapshot()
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
        };
        (mode, decision)
    }

    /// Routes a stroke through the IME (the ime/ module stays the
    /// sole executor of mode toggles and conversion keys), falling
    /// back to direct edits when the IME declines the stroke.
    fn route_through_ime(&mut self, stroke: HardwareKeyStroke, was_menu_open: bool) -> RefreshMode {
        let was_idle_with_sel =
            self.ime.phase() == ImePhase::Idle && self.doc_buffer().has_selection();
        let mut ime_prefs = self.config().ime;
        let preceding = self.doc_buffer().preceding_context(4);
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());
        let direction = self.config().direction;
        let outcome = self
            .ime
            .handle_key(stroke, &mut ime_prefs, direction, &preceding, vis_range);
        if ime_prefs != self.config().ime {
            self.update_config(|config| config.ime = ime_prefs);
        }
        self.sync_learning_dirty();
        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let would_edit = !commit_text.is_empty()
                    || delete_before_chars > 0
                    || self.ime.phase() != ImePhase::Idle;
                if self.active_document().is_read_only() && would_edit {
                    if self.ime.phase() != ImePhase::Idle {
                        let _ = self.ime.flush_and_commit_all();
                    }
                    self.last_candidate_bar = None;
                    self.clear_phantom_gap();
                    self.set_notice(super::READ_ONLY_NOTICE);
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                self.clear_phantom_gap();
                if !commit_text.is_empty() || delete_before_chars > 0 {
                    self.doc_buffer_mut()
                        .apply_ime_commit(&commit_text, delete_before_chars);
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else if was_idle_with_sel && self.ime.phase() != ImePhase::Idle {
                    self.doc_buffer_mut().delete_selection();
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else {
                    self.viewport_mut().reset_to_cursor();
                }
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            ImeKeyOutcome::NotHandled => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let mode = self.handle_direct_edit(stroke, was_menu_open);
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
        }
    }

    /// Executes an [`AppCommand`] resolved by `keymap.rs`. All
    /// stroke-to-command parsing lives in the keymap; this is the
    /// single execution dispatch for editor/outline/modal commands.
    fn execute_command(&mut self, cmd: AppCommand) -> RefreshMode {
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
                    self.switch_active_pane(self.workspace.active_pane.other())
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
                let selected = self.workspace.outline_cache.selected;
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

    /// Post-IME fallback: classify the declined stroke and execute it
    /// as a direct edit (draft-focus/read-only guards still apply here,
    /// since the keymap routed this stroke to the IME first).
    fn handle_direct_edit(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        match direct_edit_op_for_stroke(stroke) {
            Some(op) => self.execute_direct_edit(op, stroke, was_menu_open),
            None => RefreshMode::None,
        }
    }

    fn execute_direct_edit(
        &mut self,
        op: DirectEditOp,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        if self.config().draft_focus_mode
            && matches!(
                op,
                DirectEditOp::Arrow(_)
                    | DirectEditOp::Home
                    | DirectEditOp::End
                    | DirectEditOp::ForwardDelete
            )
        {
            return if was_menu_open {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }

        let had_sel = self.doc_buffer().has_selection();
        match op {
            DirectEditOp::ClearSelection => {
                if self.doc_buffer_mut().clear_selection() {
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::Backspace => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                let prev_cursor = self.doc_buffer().cursor();
                let pending_deleted =
                    if !had_sel && prev_cursor > 0 && prev_cursor < self.doc_buffer().byte_len() {
                        self.doc_buffer().prev_cluster_before(prev_cursor)
                    } else {
                        None
                    };
                if self.doc_buffer_mut().backspace() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    if let Some((expected_cursor, deleted)) = pending_deleted {
                        let new_cursor = self.doc_buffer().cursor();
                        if new_cursor == expected_cursor
                            && new_cursor < self.doc_buffer().byte_len()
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
            DirectEditOp::ForwardDelete => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                let prev_cursor = self.doc_buffer().cursor();
                let old_len = self.doc_buffer().byte_len();
                let pending_deleted = if !had_sel && prev_cursor < old_len {
                    self.doc_buffer()
                        .next_cluster_at(prev_cursor)
                        .filter(|(next, _)| *next < old_len)
                } else {
                    None
                };
                if self.doc_buffer_mut().delete_forward() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    if let Some((_next_end, deleted)) = pending_deleted {
                        let del_len = old_len.saturating_sub(self.doc_buffer().byte_len());
                        if self.doc_buffer().cursor() == prev_cursor
                            && prev_cursor < self.doc_buffer().byte_len()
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
            DirectEditOp::InsertTab => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                self.clear_phantom_gap();
                self.doc_buffer_mut().insert("\u{3000}");
                self.mark_doc_dirty();
                self.viewport_mut().reset_to_cursor();
                RefreshMode::QualityGc16
            }
            DirectEditOp::Arrow(arrow_key) => {
                self.clear_phantom_gap();
                let moved = if stroke.ctrl {
                    match arrow_key {
                        KeyCode::Left | KeyCode::Up => {
                            self.doc_buffer_mut().move_word_left(stroke.shift)
                        }
                        _ => self.doc_buffer_mut().move_word_right(stroke.shift),
                    }
                } else {
                    let pane_idx = self.workspace.active_pane.index();
                    let doc_id = self.workspace.panes[pane_idx].document_id;
                    let doc_idx = self
                        .workspace
                        .document_index(doc_id)
                        .expect("active pane document must be open");
                    let rows_per_col = self.workspace.panes[pane_idx].viewport.last_rows_per_col;
                    let horizontal_max_width = self.workspace.panes[pane_idx]
                        .viewport
                        .last_horizontal_max_width;
                    // Hoist Copy config values before the call: the layout
                    // cache receiver and the fonts-capturing measurer borrow
                    // other fields mutably in the same expression.
                    let direction = self.config().direction;
                    let font_family = self.config().font_family;
                    let font_size_px = self.config().font_size_px as f32;
                    let font_weight = self.config().font_weight;
                    let cursor_dir = match arrow_key {
                        KeyCode::Up => CursorMoveDirection::Up,
                        KeyCode::Down => CursorMoveDirection::Down,
                        KeyCode::Left => CursorMoveDirection::Left,
                        _ => CursorMoveDirection::Right,
                    };
                    let target = match direction {
                        WritingDirection::VerticalRl => self.workspace.panes[pane_idx]
                            .layout_cache
                            .move_cursor_vertical_rl(
                                &self.workspace.documents[doc_idx].buffer,
                                rows_per_col,
                                cursor_dir,
                            ),
                        WritingDirection::Horizontal => self.workspace.panes[pane_idx]
                            .layout_cache
                            .move_cursor_horizontal(
                                &self.workspace.documents[doc_idx].buffer,
                                horizontal_max_width,
                                font_family,
                                font_size_px,
                                font_weight,
                                &mut |s: &str,
                                      fam: crate::config::WriterFontFamily,
                                      sz: f32,
                                      wt: i8| {
                                    self.fonts.measure_text(s, fam, sz, wt)
                                },
                                cursor_dir,
                            ),
                    };
                    self.doc_buffer_mut().move_cursor(target, stroke.shift)
                };
                if moved {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::Home => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().move_line_start(stroke.shift) {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::End => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().move_line_end(stroke.shift) {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::PageUp => {
                if self.viewport_mut().page_prev() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::PageDown => {
                if self.viewport_mut().page_next() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
        }
    }
    pub fn handle_keyboard_lifecycle_changed(
        &mut self,
        active_name: Option<String>,
        lifecycle: KeyboardLifecycle,
    ) -> RefreshMode {
        let mut requested_live_adoption = false;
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
            }
        }
        if self.active_keyboard_name() == active_name.as_deref() {
            if requested_live_adoption {
                self.bt
                    .send(BtCommand::NotifyEvdevState { connected: true });
                self.bt.send(BtCommand::Refresh);
            }
            return RefreshMode::None;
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
        if requested_live_adoption || (self.menu.open && self.menu.active_tab == MenuTab::Bluetooth)
        {
            self.bt.send(BtCommand::Refresh);
        }
        RefreshMode::QualityGc16
    }

    pub(super) fn record_phantom_delete(
        &mut self,
        anchor_byte: usize,
        deleted: &str,
        forward: bool,
    ) {
        if deleted.contains('\n') {
            self.clear_phantom_gap();
            return;
        }
        let pane = self.active_pane_mut();
        match pane.phantom_gap.as_mut() {
            Some(existing) if !forward && existing.anchor_byte == anchor_byte + deleted.len() => {
                existing.anchor_byte = anchor_byte;
                existing.hidden_text.insert_str(0, deleted);
                existing.cursor_at_gap_end = false;
            }
            Some(existing) if forward && existing.anchor_byte == anchor_byte => {
                existing.hidden_text.push_str(deleted);
                existing.cursor_at_gap_end = true;
            }
            _ => {
                pane.phantom_gap = Some(PhantomDeletionGap {
                    anchor_byte,
                    hidden_text: deleted.to_string(),
                    cursor_at_gap_end: forward,
                });
            }
        }
        let deadline = self.now() + DELETE_REFLOW_DELAY;
        self.active_pane_mut().phantom_deadline = Some(deadline);
    }

    pub(super) fn clear_phantom_gap(&mut self) {
        self.active_pane_mut().clear_phantom();
    }
    /// Commits any IME composition into the active document (discarding it
    /// for read-only documents). Returns true when text was inserted.
    pub(super) fn commit_ime_into_active_document(&mut self) -> bool {
        self.commit_ime_into_active_document_with(CommitImeOptions::default())
    }

    /// [`Self::commit_ime_into_active_document`] with caller-specific
    /// side effects, so menu/persistence flushes share one commit path
    /// instead of drifting copies.
    pub(super) fn commit_ime_into_active_document_with(
        &mut self,
        options: CommitImeOptions,
    ) -> bool {
        let flushed = self.ime.flush_and_commit_all();
        // Committing clauses records selections in the learning store.
        self.sync_learning_dirty();
        if flushed.is_empty() {
            return false;
        }
        if self.active_document().is_read_only() {
            if options.show_read_only_notice {
                self.set_notice(super::READ_ONLY_NOTICE);
            }
            return false;
        }
        if options.clear_phantom_gap {
            self.clear_phantom_gap();
        }
        self.doc_buffer_mut().insert(&flushed);
        self.mark_doc_dirty();
        if options.sync_inactive_pane {
            self.workspace.sync_inactive_pane_with_document();
        }
        if options.reset_viewport {
            self.viewport_mut().reset_to_cursor();
        }
        true
    }

    /// Read-only guard shared by keyboard edit routes: when the active
    /// document is read-only, shows the read-only notice and returns the
    /// refresh mode for the rejection (`ForceFull` when a menu was just
    /// closed, otherwise `QualityGc16`). Returns `None` when writable.
    pub(super) fn reject_if_read_only(&mut self, was_menu_open: bool) -> Option<RefreshMode> {
        if !self.active_document().is_read_only() {
            return None;
        }
        self.set_notice(super::READ_ONLY_NOTICE);
        Some(if was_menu_open {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        })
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
}
