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
        let mode = self.handle_key_stroke_inner(stroke);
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

    fn handle_key_stroke_inner(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        if let Some(prompt) = self.bt.active_pairing_prompt().cloned() {
            if stroke.ctrl && !stroke.alt && stroke.key == KeyCode::R {
                return RefreshMode::ForceFull;
            }
            if !stroke.ctrl
                && !stroke.alt
                && stroke.key == KeyCode::Escape
                && self.bt.cancel_pairing_prompt(prompt.id)
            {
                self.reset_pairing_modal_state();
                return RefreshMode::ForceFull;
            }
            return RefreshMode::None;
        }

        // 0. Startup recovery modal confirmation ([Y] recover / [N] discard / [Esc] defer)
        if !self.menu.open && self.has_pending_recovery() {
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
        let was_menu_open = self.menu.dismiss_for_key();
        if was_menu_open {
            if stroke.key == KeyCode::Escape {
                return RefreshMode::ForceFull;
            }
            if stroke.ctrl || stroke.alt {
                return RefreshMode::ForceFull;
            }
        }

        // Phase 4B: while keyboard focus is in the outline list, its
        // handler owns the stroke (Alt+Arrow chapter moves are taken
        // before the editor paragraph move below, and general typing
        // must never leak into the manuscript).
        if self.outline_open() && self.outline_focused() {
            return self.handle_outline_focused_stroke(stroke, was_menu_open);
        }

        // Phase 4C: Alt+PageUp/Down diff navigation owns the stroke in
        // split-diff mode (before IME and the paragraph-move handler).
        if let Some(mode) = self.handle_split_diff_navigation(stroke) {
            return mode;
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
                // Read-only protection: never apply IME commits, selection
                // deletion, or newly-started composition to the document.
                // Discard any composition this stroke started/continued so
                // no invisible preedit lingers in a read-only pane.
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
                // Split-diff sync only when this stroke actually
                // committed/deleted text (cursor/edit/manual changed);
                // preedit-only strokes leave the other pane alone.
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
                // Direct edits sync only on a real cursor move, page, or
                // text change (snapshot), never on blocked/no-op keys.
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

    /// Ctrl shortcuts shared by the editor and the outline-focused
    /// handler (`R`/`O`/`L`/`S`); `None` for keys owned by the caller.
    pub(super) fn handle_common_ctrl_shortcut(&mut self, key: KeyCode) -> Option<RefreshMode> {
        Some(match key {
            KeyCode::R => {
                self.clear_phantom_gap();
                RefreshMode::ForceFull
            }
            KeyCode::O => {
                self.clear_phantom_gap();
                let orientation = self.config().orientation.next();
                self.update_config(|config| config.orientation = orientation);
                self.set_notice(format!(
                    "画面の向き: {}",
                    self.config().orientation.jp_label()
                ));
                RefreshMode::ForceFull
            }
            KeyCode::L => {
                self.clear_phantom_gap();
                let direction = match self.config().direction {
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
            _ => return None,
        })
    }

    /// Maps an Alt+Arrow key to a paragraph/section move direction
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

    fn handle_global_ctrl_shortcut(&mut self, stroke: HardwareKeyStroke) -> Option<RefreshMode> {
        if !stroke.ctrl || stroke.alt {
            return None;
        }
        let is_idle = self.ime.phase() == ImePhase::Idle;
        let read_only = self.active_document().is_read_only();
        let allow_selection = is_idle && !self.config().draft_focus_mode;
        let allow_edit = allow_selection && !read_only;
        let block_read_only = allow_selection && read_only;
        let sync_snapshot = self.split_diff_sync_snapshot();

        if block_read_only
            && matches!(
                stroke.key,
                KeyCode::X | KeyCode::V | KeyCode::Z | KeyCode::Y
            )
        {
            return self.reject_if_read_only(false);
        }

        let mode = match stroke.key {
            KeyCode::N => {
                if self.create_and_switch_new_draft() {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            KeyCode::D => {
                let focus_mode = !self.config().draft_focus_mode;
                self.update_config(|config| config.draft_focus_mode = focus_mode);
                self.set_notice(if self.config().draft_focus_mode {
                    "集中打稿モード ON"
                } else {
                    "通常編集モード"
                });
                RefreshMode::QualityGc16
            }
            KeyCode::E => self.toggle_split_screen(),
            KeyCode::B => self.toggle_split_diff(),
            KeyCode::G => self.toggle_outline(),
            KeyCode::W => {
                if self.workspace.is_outline_open() {
                    self.focus_outline()
                } else if self.workspace.is_split() {
                    self.switch_active_pane(self.workspace.active_pane.other())
                } else {
                    return None;
                }
            }
            KeyCode::A if allow_selection => {
                if self.doc_buffer_mut().select_all() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::C if allow_selection => {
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
            KeyCode::X if allow_edit => {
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
            KeyCode::V if allow_edit => {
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
            KeyCode::Z if allow_edit => {
                self.clear_phantom_gap();
                let ok = if stroke.shift {
                    self.doc_buffer_mut().redo()
                } else {
                    self.doc_buffer_mut().undo()
                };
                if ok {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Y if allow_edit => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().redo() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            _ => self.handle_common_ctrl_shortcut(stroke.key)?,
        };
        // Split-diff sync for genuine edits/moves through Ctrl shortcuts
        // (cut/paste/undo/redo/select-all). Excluded: Ctrl+W pane
        // switches (must not drag the pane just left) and Ctrl+B, whose
        // activation path syncs exactly once inside `toggle_split_diff`.
        if !matches!(stroke.key, KeyCode::W | KeyCode::B)
            && sync_snapshot != self.split_diff_sync_snapshot()
        {
            self.sync_split_diff_other_viewport();
        }
        Some(mode)
    }

    fn handle_alt_paragraph_move(&mut self, stroke: HardwareKeyStroke) -> Option<RefreshMode> {
        if !stroke.alt
            || stroke.ctrl
            || self.ime.phase() != ImePhase::Idle
            || self.config().draft_focus_mode
        {
            return None;
        }
        let dir = Self::alt_move_direction(self.config().direction, stroke.key)?;
        if let Some(mode) = self.reject_if_read_only(false) {
            return Some(mode);
        }
        self.clear_phantom_gap();
        if self.doc_buffer_mut().move_selected_paragraphs(dir) {
            self.mark_doc_dirty();
            self.viewport_mut().reset_to_cursor();
            // A paragraph move is a real edit: keep the other pane aligned.
            self.sync_split_diff_other_viewport();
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
        if self.config().draft_focus_mode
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

        let had_sel = self.doc_buffer().has_selection();
        match stroke.key {
            KeyCode::Escape => {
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
            KeyCode::Backspace => {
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
            KeyCode::ForwardDelete => {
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
            KeyCode::Tab => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                self.clear_phantom_gap();
                self.doc_buffer_mut().insert("\u{3000}");
                self.mark_doc_dirty();
                self.viewport_mut().reset_to_cursor();
                RefreshMode::QualityGc16
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
                self.clear_phantom_gap();
                let moved = if stroke.ctrl {
                    match stroke.key {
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
                    let cursor_dir = match stroke.key {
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
            KeyCode::Home => {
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
            KeyCode::End => {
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
            KeyCode::PageUp => {
                if self.viewport_mut().page_prev() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::PageDown => {
                if self.viewport_mut().page_next() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            _ => RefreshMode::None,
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
}
