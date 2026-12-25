use super::keymap::InputContext;
use super::{PaneId, RefreshMode, WriterApp};
use crate::bluetooth::BtCommand;
use crate::hardware::HardwareBackend;
use crate::kernel::{RectF, WritingDirection};
use crate::render::native_touch_to_logical;
use crate::ui::{
    bt_badge_rect, compute_outline_geometry, compute_split_geometry, hit_test_outline,
    hit_test_overlay_menu, hit_test_pairing_dialog, hit_test_recovery_dialog, menu_trigger_rect,
    CandidateTapAction, MenuTab, MenuTouchAction, OutlineTouchAction, OverlayMenuState,
    PairingDialogAction, RecoveryDialogAction, SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};

/// Overlay-menu state: menu visibility, active tab, the two-step
/// exit confirmation (armed + save-failure latch), draft/Bluetooth
/// list paging, and the one-shot open-in-secondary menu flag.
pub(super) struct MenuOverlayState {
    pub(super) open: bool,
    pub(super) active_tab: MenuTab,
    pub(super) exit_confirm_armed: bool,
    pub(super) exit_save_failure_confirmed: bool,
    pub(super) draft_page: usize,
    pub(super) bt_page: usize,
    /// Phase 4C `[ 原稿 ]` menu flag: when on, tapping a draft row opens
    /// it in the Secondary pane instead of the active pane.
    pub(super) open_draft_in_secondary: bool,
}

impl MenuOverlayState {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            active_tab: MenuTab::Basic,
            exit_confirm_armed: false,
            exit_save_failure_confirmed: false,
            draft_page: 0,
            bt_page: 0,
            open_draft_in_secondary: false,
        }
    }

    /// Dismisses the overlay for a key press (closes it and disarms
    /// the exit confirmation). Returns whether it had been open.
    pub(super) fn dismiss_for_key(&mut self) -> bool {
        let was_open = self.open;
        if was_open {
            self.open = false;
            self.exit_confirm_armed = false;
        }
        was_open
    }

    /// Drops the exit-save-failure latch (only callers verify that no
    /// document still carries a save error).
    pub(super) fn clear_exit_save_failure(&mut self) {
        self.exit_save_failure_confirmed = false;
    }
}

/// Candidate-bar tap kind for the `[touch]` diagnostic outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateTouch {
    Pick,
    Focus,
}

/// Body page zone tapped (28% / 44% / 28% zones, direction-aware).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BodyPageTouch {
    Prev,
    Next,
    Cursor,
}

/// Single-exit touch routing outcome. `handle_touch_tap_inner`
/// returns this with the refresh mode so the outer wrapper can emit
/// exactly one `[touch]` line per tap (no early return can skip it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TouchOutcome {
    PairingDialog(PairingDialogAction),
    Menu(MenuTouchAction),
    RecoveryDialog(RecoveryDialogAction),
    MenuTrigger,
    BtBadge,
    CandidateBar(CandidateTouch),
    Outline(OutlineTouchAction),
    /// Editor-zone tap while the outline list had keyboard focus:
    /// returns focus to the editor without paging.
    OutlineFocusReturn,
    SplitFocus(PaneId),
    BodyPage(BodyPageTouch),
    None,
}

impl WriterApp {
    pub fn menu_open(&self) -> bool {
        self.menu.open
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.menu.open = open;
    }

    pub fn active_tab(&self) -> MenuTab {
        self.menu.active_tab
    }

    pub fn set_active_tab(&mut self, tab: MenuTab) {
        self.menu.active_tab = tab;
    }

    pub fn exit_confirm_armed(&self) -> bool {
        self.menu.exit_confirm_armed
    }

    pub fn exit_save_failure_confirmed(&self) -> bool {
        self.menu.exit_save_failure_confirmed
    }

    /// Shared 28% / 44% / 28% body page-turning zones within `body_rect`:
    /// the outer zones page prev/next (direction-aware), the middle zone
    /// resets the viewport to the cursor. Returns the zone outcome and
    /// whether the viewport changed. Callers own the bounds check.
    fn handle_body_page_tap(
        &mut self,
        body_rect: RectF,
        lx: f32,
        ly: f32,
    ) -> (BodyPageTouch, bool) {
        let direction = self.config().direction;
        match direction {
            WritingDirection::VerticalRl => {
                let ratio_x = (lx - body_rect.left) / body_rect.width().max(1.0);
                if ratio_x >= 0.72 {
                    (BodyPageTouch::Prev, self.viewport_mut().page_prev())
                } else if ratio_x <= 0.28 {
                    (BodyPageTouch::Next, self.viewport_mut().page_next())
                } else {
                    (BodyPageTouch::Cursor, self.viewport_mut().reset_to_cursor())
                }
            }
            WritingDirection::Horizontal => {
                let ratio_y = (ly - body_rect.top) / body_rect.height().max(1.0);
                if ratio_y <= 0.28 {
                    (BodyPageTouch::Prev, self.viewport_mut().page_prev())
                } else if ratio_y >= 0.72 {
                    (BodyPageTouch::Next, self.viewport_mut().page_next())
                } else {
                    (BodyPageTouch::Cursor, self.viewport_mut().reset_to_cursor())
                }
            }
        }
    }

    pub fn handle_touch_tap<H: HardwareBackend>(
        &mut self,
        nx: u16,
        ny: u16,
        hw: &mut H,
    ) -> RefreshMode {
        let (native_w, native_h) = self.native_size();
        let (lw, lh) = self.config().orientation.logical_size(native_w, native_h);
        let (lx, ly) = native_touch_to_logical(
            self.config().orientation,
            native_w as u16,
            native_h as u16,
            nx,
            ny,
        );
        let ctx = self.input_context();
        let orient_deg = self.config().orientation.degrees();
        let (outcome, mode) = self.handle_touch_tap_inner(hw, lw, lh, lx, ly);
        // Single-exit [touch] diagnostic (one line per tap).
        eprintln!(
            "[touch] native=({nx},{ny}) logical=({lx:.0},{ly:.0}) orient={orient_deg} ctx={ctx:?} => {outcome:?} refresh={mode:?}"
        );
        mode
    }

    fn handle_touch_tap_inner<H: HardwareBackend>(
        &mut self,
        hw: &mut H,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
        // Outermost focus routing is shared with the keyboard path
        // (keymap.rs): pairing > menu > recovery, then the
        // candidate/outline/split/body zones below.
        let ctx = self.input_context();
        if ctx == InputContext::PairingModal {
            let prompt = self
                .bt
                .active_pairing_prompt()
                .cloned()
                .expect("pairing context implies an active prompt");
            let action = hit_test_pairing_dialog(lw, lh, &prompt, lx, ly);
            let mode = match action {
                PairingDialogAction::Confirm => {
                    if self.bt.confirm_pairing_prompt(prompt.id) {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::None
                    }
                }
                PairingDialogAction::Cancel => {
                    if self.bt.cancel_pairing_prompt(prompt.id) {
                        self.reset_pairing_modal_state();
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::None
                    }
                }
                PairingDialogAction::None => RefreshMode::None,
            };
            return (TouchOutcome::PairingDialog(action), mode);
        }

        if ctx == InputContext::OverlayMenu {
            let state = self.build_menu_state();
            let action = hit_test_overlay_menu(lw, lh, &state, lx, ly);
            let outcome = TouchOutcome::Menu(action.clone());
            let mode = self.apply_menu_action(action, hw);
            return (outcome, mode);
        }

        // Touch-friendly startup recovery modal dialog (works without a keyboard)
        if ctx == InputContext::RecoveryModal {
            let action = hit_test_recovery_dialog(lw, lh, lx, ly);
            let mode = match action {
                RecoveryDialogAction::Accept => {
                    self.accept_current_recovery();
                    RefreshMode::ForceFull
                }
                RecoveryDialogAction::Discard => {
                    self.discard_current_recovery();
                    RefreshMode::ForceFull
                }
                RecoveryDialogAction::Defer => {
                    self.defer_current_recovery();
                    RefreshMode::ForceFull
                }
                RecoveryDialogAction::None => RefreshMode::None,
            };
            return (TouchOutcome::RecoveryDialog(action), mode);
        }

        // Bottom-right [ ☰ ] trigger
        if menu_trigger_rect(lw, lh).contains(lx, ly) {
            self.menu.open = true;
            self.menu.exit_confirm_armed = false;
            self.bt.send(BtCommand::Refresh);
            return (TouchOutcome::MenuTrigger, RefreshMode::QualityGc16);
        }

        // Candidate bar tap when active
        if self.last_candidate_bar.is_some() {
            if let Some(tap) = self
                .last_candidate_bar
                .as_ref()
                .and_then(|bar| bar.hit_test(lx, ly))
            {
                match tap {
                    CandidateTapAction::PickCandidate(idx) => {
                        if let Some(mode) = self.reject_if_read_only(false) {
                            return (TouchOutcome::CandidateBar(CandidateTouch::Pick), mode);
                        }
                        if let Some(committed) = self.ime.pick_candidate_by_index(idx) {
                            if !committed.is_empty() {
                                self.doc_buffer_mut().insert(&committed);
                                self.mark_doc_dirty();
                            }
                            self.workspace.sync_active_pane_from_buffer();
                            self.workspace.sync_inactive_pane_with_document();
                            self.viewport_mut().reset_to_cursor();
                            self.sync_split_diff_other_viewport();
                            return (
                                TouchOutcome::CandidateBar(CandidateTouch::Pick),
                                RefreshMode::QualityGc16,
                            );
                        }
                    }
                    CandidateTapAction::FocusCandidate(idx) => {
                        if self.ime.focus_candidate_by_index(idx) {
                            return (
                                TouchOutcome::CandidateBar(CandidateTouch::Focus),
                                RefreshMode::QualityGc16,
                            );
                        }
                    }
                }
            }
        } else if bt_badge_rect(lw, lh).contains(lx, ly) {
            // Tapping the KB status badge opens the Bluetooth tab directly
            self.menu.open = true;
            self.menu.active_tab = MenuTab::Bluetooth;
            self.menu.exit_confirm_armed = false;
            self.bt.send(BtCommand::Refresh);
            return (TouchOutcome::BtBadge, RefreshMode::QualityGc16);
        }

        // Phase 4B outline routing: panel taps act on the outline
        // (close / page / jump-to-heading / focus); an editor tap
        // while outline-focused only returns focus (never pages),
        // and while editor-focused it pages within the editor rect.
        if self.workspace.is_outline_open() {
            self.refresh_outline_cache();
            let geometry = compute_outline_geometry(
                lw,
                lh,
                self.workspace.outline_cache.entries.len(),
                self.workspace.outline_cache.page_start,
            );
            if geometry.divider.contains(lx, ly) {
                return (TouchOutcome::None, RefreshMode::None);
            }
            if geometry.panel.contains(lx, ly) {
                let action = hit_test_outline(&geometry, lx, ly);
                let mode = match action {
                    OutlineTouchAction::Close => self.close_outline(),
                    OutlineTouchAction::PrevPage => {
                        let new_start = self
                            .workspace
                            .outline_cache
                            .page_start
                            .saturating_sub(geometry.per_page);
                        if new_start == self.workspace.outline_cache.page_start {
                            RefreshMode::None
                        } else {
                            self.workspace.outline_cache.page_start = new_start;
                            RefreshMode::QualityGc16
                        }
                    }
                    OutlineTouchAction::NextPage => {
                        let per_page = geometry.per_page.max(1);
                        let last_start = if self.workspace.outline_cache.entries.is_empty() {
                            0
                        } else {
                            ((self.workspace.outline_cache.entries.len() - 1) / per_page) * per_page
                        };
                        let new_start =
                            (self.workspace.outline_cache.page_start + per_page).min(last_start);
                        if new_start == self.workspace.outline_cache.page_start {
                            RefreshMode::None
                        } else {
                            self.workspace.outline_cache.page_start = new_start;
                            RefreshMode::QualityGc16
                        }
                    }
                    OutlineTouchAction::SelectEntry(index) => self.jump_to_outline_entry(index),
                    OutlineTouchAction::PanelBackground => {
                        if self.workspace.outline_focused() {
                            RefreshMode::None
                        } else {
                            self.focus_outline()
                        }
                    }
                    OutlineTouchAction::None => RefreshMode::None,
                };
                return (TouchOutcome::Outline(action), mode);
            }
            if geometry.editor.contains(lx, ly) {
                if self.workspace.outline_focused() {
                    return (
                        TouchOutcome::OutlineFocusReturn,
                        self.focus_primary_editor(),
                    );
                }
                let (page, changed) = self.handle_body_page_tap(geometry.editor, lx, ly);
                return (
                    TouchOutcome::BodyPage(page),
                    if changed {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::None
                    },
                );
            }
            return (TouchOutcome::None, RefreshMode::None);
        }

        // Phase 4A split routing: a tap in the inactive pane only switches
        // focus (never pages); a tap in the active pane applies the usual
        // page zones scoped to that pane's rect.
        if self.workspace.is_split() {
            let geometry = compute_split_geometry(lw, lh, self.config().direction);
            if geometry.divider.contains(lx, ly) {
                return (TouchOutcome::None, RefreshMode::None);
            }
            let (hit_pane, hit_rect) = if geometry.primary.contains(lx, ly) {
                (PaneId::Primary, geometry.primary)
            } else if geometry.secondary.contains(lx, ly) {
                (PaneId::Secondary, geometry.secondary)
            } else {
                return (TouchOutcome::None, RefreshMode::None);
            };
            if hit_pane != self.workspace.active_pane {
                let mode = self.switch_active_pane(hit_pane);
                return (TouchOutcome::SplitFocus(hit_pane), mode);
            }
            let body_top = hit_rect.top + SPLIT_TITLE_HEIGHT;
            if ly < body_top || ly >= hit_rect.bottom {
                return (TouchOutcome::None, RefreshMode::None);
            }
            let body_rect = RectF::new(hit_rect.left, body_top, hit_rect.right, hit_rect.bottom);
            let (page, changed) = self.handle_body_page_tap(body_rect, lx, ly);
            let mode = if changed {
                // Phase 4C: touch paging in split-diff drags the other
                // pane's viewport along (byte-bridged paragraph mapping).
                self.sync_split_diff_other_viewport();
                RefreshMode::QualityGc16
            } else {
                RefreshMode::None
            };
            return (TouchOutcome::BodyPage(page), mode);
        }

        // Body page turning zones (28% / 44% / 28%)
        let body_bottom = lh as f32 - STATUS_BAR_HEIGHT;
        if ly < body_bottom {
            let body_rect = RectF::new(0.0, 0.0, lw as f32, body_bottom);
            let (page, changed) = self.handle_body_page_tap(body_rect, lx, ly);
            return (
                TouchOutcome::BodyPage(page),
                if changed {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                },
            );
        }

        (TouchOutcome::None, RefreshMode::None)
    }

    pub fn apply_menu_action<H: HardwareBackend>(
        &mut self,
        action: MenuTouchAction,
        hw: &mut H,
    ) -> RefreshMode {
        if !matches!(
            action,
            MenuTouchAction::ArmExitConfirm | MenuTouchAction::ConfirmExit
        ) {
            self.menu.exit_confirm_armed = false;
        }
        match action {
            MenuTouchAction::None => RefreshMode::None,
            MenuTouchAction::CloseMenu => {
                self.menu.open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::SelectTab(tab) => {
                self.menu.active_tab = tab;
                if tab == MenuTab::Bluetooth {
                    self.bt.send(BtCommand::Refresh);
                } else if tab == MenuTab::Draft {
                    if self.save_worker_is_busy() {
                        // Never block the menu on the in-flight write:
                        // show the cached summaries now and refresh the
                        // index when the save completes.
                        self.persistence.mark_draft_index_refresh_pending();
                    } else {
                        self.persistence.clear_draft_index_refresh_pending();
                        self.drafts.refresh_index();
                    }
                }
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetBrightness(pct) => {
                self.update_config(|config| config.brightness = Some(pct));
                hw.set_frontlight(Some(pct), None);
                self.set_device_state(hw.read_state());
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetWarmth(pct) => {
                self.update_config(|config| config.warmth = Some(pct));
                hw.set_frontlight(None, Some(pct));
                self.set_device_state(hw.read_state());
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetDirection(dir) => {
                self.update_config(|config| config.direction = dir);
                // In split mode a direction change rearranges the panes;
                // force a clean full repaint to avoid ghost pixels.
                if self.workspace.is_split() {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            MenuTouchAction::SetOrientation(orient) => {
                self.update_config(|config| config.orientation = orient);
                RefreshMode::ForceFull
            }
            MenuTouchAction::SetFontSize(sz) => {
                self.update_config(|config| config.font_size_px = sz);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetFontWeight(wt) => {
                self.update_config(|config| config.font_weight = wt);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetFontFamily(fam) => {
                self.update_config(|config| config.font_family = fam);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetJapaneseMode(en) => {
                if !en {
                    self.commit_ime_into_active_document_with(super::keyboard::CommitImeOptions {
                        show_read_only_notice: false,
                        sync_inactive_pane: true,
                        clear_phantom_gap: true,
                        reset_viewport: true,
                    });
                }
                self.update_config(|config| config.ime.japanese_mode = en);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetKeyboardLayout(lay) => {
                self.update_config(|config| config.ime.keyboard_layout = lay);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetSpaceWidthMode(m) => {
                self.update_config(|config| config.ime.space_width_mode = m);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetVerticalArrowMode(m) => {
                self.update_config(|config| config.ime.vertical_arrow_mode = m);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetDraftFocusMode(en) => {
                self.update_config(|config| config.draft_focus_mode = en);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::CreateNewDraft => {
                let created = self.create_and_switch_new_draft();
                self.menu.open = false;
                if created {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            MenuTouchAction::SaveCurrentDraft => {
                let flush = self.flush_and_save_draft_result(true);
                if flush.manuscript_saved() {
                    self.log_auxiliary_flush_failure("SaveCurrentDraft", &flush);
                }
                self.menu.open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::ReloadUserDict => {
                let count = self.ime.kkc_engine.user_store.reload_user_dict();
                self.set_notice(format!("ユーザー辞書再読込: {}語", count));
                RefreshMode::QualityGc16
            }
            // Phase 4C `[ 原稿 ]` workspace row: mode switches close the
            // menu into the editor; the secondary-open flag simply flips
            // (the menu stays up so its inverted state is visible).
            MenuTouchAction::ToggleOutline => {
                self.menu.open = false;
                self.toggle_outline()
            }
            MenuTouchAction::ToggleSplitScreen => {
                self.menu.open = false;
                self.toggle_split_screen()
            }
            MenuTouchAction::ToggleSplitDiff => {
                // Always close the menu: with no `.bak` the toggle
                // only sets the status-bar notice, which must be
                // visible once the menu overlay is gone — hence ForceFull
                // whenever the menu was up, so no menu pixels linger.
                let was_menu_open = self.menu.open;
                let mode = self.toggle_split_diff();
                self.menu.open = false;
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
            MenuTouchAction::ToggleOpenDraftInSecondary => {
                self.menu.open_draft_in_secondary = !self.menu.open_draft_in_secondary;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::OpenDraftInSecondary(id) => self.open_draft_in_secondary_pane(&id),
            MenuTouchAction::SelectDraft(id) => {
                if id != self.current_draft_id() {
                    self.clear_phantom_gap();
                    let Some(flush) = self.flush_before_transition("SelectDraft") else {
                        self.menu.open = false;
                        return RefreshMode::QualityGc16;
                    };
                    // Active pane switches drafts; a draft already open in
                    // the other pane is shared, never loaded twice.
                    match self.load_or_open_document(&id, false) {
                        Some(document_id) => {
                            let active = self.workspace.active_pane;
                            self.workspace.assign_document_to_pane(active, document_id);
                            self.workspace.close_unreferenced_documents();
                            self.viewport_mut().reset_to_cursor();
                            self.update_last_draft_config();
                            if let Some(aux_label) = flush.auxiliary_failure_label() {
                                self.set_notice(format!("{}（原稿は保存済）", aux_label));
                            }
                        }
                        None => {
                            self.set_notice(format!("原稿の読込失敗: {}", id));
                            self.menu.open = false;
                            return RefreshMode::QualityGc16;
                        }
                    }
                }
                self.menu.open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::SetDraftPage(p) => {
                self.menu.draft_page = p;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtTogglePower(on) => {
                self.bt.send(BtCommand::SetPowered(on));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtToggleScan => {
                self.menu.bt_page = 0;
                self.bt.send(BtCommand::ToggleScan);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtConnectDevice(mac) => {
                self.bt.send(BtCommand::Connect(mac));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtDisconnectDevice(mac) => {
                self.bt.send(BtCommand::Disconnect(mac));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtCancelConnect => {
                self.bt.send(BtCommand::CancelOp);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtRemoveDevice(mac) => {
                if self
                    .config()
                    .bt_last_mac
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case(&mac))
                    .unwrap_or(false)
                {
                    self.update_config(|config| {
                        config.bt_last_mac = None;
                        config.bt_last_name = None;
                    });
                }
                self.bt.send(BtCommand::Remove(mac));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtSetPage(p) => {
                self.menu.bt_page = p;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::FullRefresh => {
                self.menu.open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::ArmExitConfirm => {
                self.menu.exit_confirm_armed = true;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::ConfirmExit => {
                let flush = self.flush_and_save_draft_result(false);
                if !flush.manuscript_saved() && !self.menu.exit_save_failure_confirmed {
                    self.menu.exit_save_failure_confirmed = true;
                    self.menu.exit_confirm_armed = false;
                    self.menu.open = false;
                    self.set_notice("保存失敗！再度終了すると未保存のまま終了します");
                    return RefreshMode::ForceFull;
                }
                if flush.manuscript_saved() {
                    self.log_auxiliary_flush_failure("ConfirmExit", &flush);
                }
                self.request_exit(super::ExitReason::ReturnToKobo);
                RefreshMode::None
            }
        }
    }

    /// Phase 4C: opens `draft_id` in the Secondary pane (enabling split
    /// screen first when needed) after the usual flush guard. The
    /// Primary pane and its document are untouched; opening the
    /// Primary's own draft yields same-draft dual view.
    fn open_draft_in_secondary_pane(&mut self, draft_id: &str) -> RefreshMode {
        self.clear_phantom_gap();
        let Some(flush) = self.flush_before_transition("OpenDraftInSecondary") else {
            self.menu.open = false;
            return RefreshMode::QualityGc16;
        };
        let Some(document_id) = self.load_or_open_document(draft_id, false) else {
            self.set_notice(format!("原稿の読込失敗: {}", draft_id));
            self.menu.open = false;
            return RefreshMode::QualityGc16;
        };
        // Split and outline are mutually exclusive; any active diff
        // belonged to the previous Secondary document.
        self.workspace.exit_outline();
        self.clear_split_diff_state();
        if !self.workspace.is_split() {
            self.workspace.enter_split();
            self.workspace.active_pane = PaneId::Primary;
        }
        self.workspace
            .assign_document_to_pane(PaneId::Secondary, document_id);
        self.workspace.close_unreferenced_documents();
        self.update_last_draft_config();
        if let Some(aux_label) = flush.auxiliary_failure_label() {
            self.set_notice(format!("{}（原稿は保存済）", aux_label));
        }
        // One-shot flag: a successful secondary open resets it, so
        // the next menu visit cannot misroute a primary switch.
        self.menu.open_draft_in_secondary = false;
        self.menu.open = false;
        RefreshMode::ForceFull
    }

    pub fn build_menu_state(&self) -> OverlayMenuState {
        let bt_snap = self.bt.latest();
        OverlayMenuState {
            active_tab: self.menu.active_tab,
            exit_confirm_armed: self.menu.exit_confirm_armed,
            brightness: self.device_state().brightness,
            warmth: self.device_state().warmth,
            has_brightness: self.device_state().has_brightness,
            has_warmth: self.device_state().has_warmth,
            battery_pct: self.device_state().battery_pct,
            is_charging: self.device_state().is_charging,
            direction: self.config().direction,
            orientation: self.config().orientation,
            font_size_px: self.config().font_size_px,
            font_weight: self.config().font_weight,
            font_family: self.config().font_family,
            ime: self.config().ime,
            draft_focus_mode: self.config().draft_focus_mode,
            drafts: self.drafts.summaries().to_vec(),
            current_draft_id: self.current_draft_id().to_string(),
            draft_page: self.menu.draft_page,
            user_dict_word_count: self.ime.kkc_engine.user_store.user_word_count(),
            outline_open: self.workspace.is_outline_open(),
            split_enabled: self.workspace.is_split(),
            split_diff_enabled: self.is_split_diff_active(),
            open_draft_in_secondary: self.menu.open_draft_in_secondary,
            bt_powered: bt_snap.powered,
            bt_scanning: bt_snap.scanning,
            bt_status_text: bt_snap.status_text.clone(),
            bt_connecting_mac: bt_snap.connecting_mac.clone(),
            bt_active_keyboard_name: self.active_keyboard_name().map(str::to_string),
            bt_devices: bt_snap.devices.clone(),
            bt_page: self.menu.bt_page,
        }
    }
}
