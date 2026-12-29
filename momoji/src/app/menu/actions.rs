//! Menu action application and read-only `OverlayMenuState` projection.

use crate::app::{
    AutoRubyCommitPolicy, CommitImeOptions, ExitReason, PaneId, RefreshMode, TeardownReason,
    WriterApp,
};
use crate::bluetooth::BtCommand;
use crate::hardware::HardwareBackend;
use crate::ui::{MenuTab, MenuTouchAction, OverlayMenuState};

#[deny(clippy::wildcard_enum_match_arm)]
fn is_exit_confirm_action(action: &MenuTouchAction) -> bool {
    match action {
        MenuTouchAction::ArmExitConfirm | MenuTouchAction::ConfirmExit => true,
        MenuTouchAction::None
        | MenuTouchAction::CloseMenu
        | MenuTouchAction::SelectTab(_)
        | MenuTouchAction::SetBrightness(_)
        | MenuTouchAction::SetWarmth(_)
        | MenuTouchAction::SetDirection(_)
        | MenuTouchAction::SetOrientation(_)
        | MenuTouchAction::SetFontSize(_)
        | MenuTouchAction::SetFontWeight(_)
        | MenuTouchAction::SetFontFamily(_)
        | MenuTouchAction::SetNativeImeMode(_)
        | MenuTouchAction::SetKeyboardLayout(_)
        | MenuTouchAction::SetSpaceWidthMode(_)
        | MenuTouchAction::SetVerticalArrowMode(_)
        | MenuTouchAction::SetDraftFocusMode(_)
        | MenuTouchAction::SetAutoRubyMode(_)
        | MenuTouchAction::CreateNewDraft
        | MenuTouchAction::SaveCurrentDraft
        | MenuTouchAction::ReloadUserDict
        | MenuTouchAction::ToggleOutline
        | MenuTouchAction::ToggleSplitScreen
        | MenuTouchAction::ToggleSplitDiff
        | MenuTouchAction::ToggleOpenDraftInSecondary
        | MenuTouchAction::OpenDraftInSecondary(_)
        | MenuTouchAction::SelectDraft(_)
        | MenuTouchAction::SetDraftPage(_)
        | MenuTouchAction::BtTogglePower(_)
        | MenuTouchAction::BtToggleScan
        | MenuTouchAction::BtConnectDevice(_)
        | MenuTouchAction::BtDisconnectDevice(_)
        | MenuTouchAction::BtCancelConnect
        | MenuTouchAction::BtRemoveDevice(_)
        | MenuTouchAction::BtSetPage(_)
        | MenuTouchAction::FullRefresh => false,
    }
}

impl WriterApp {
    #[deny(clippy::wildcard_enum_match_arm)]
    fn on_menu_tab_selected(&mut self, tab: MenuTab) {
        match tab {
            MenuTab::Bluetooth => self.bt.send(BtCommand::Refresh),
            MenuTab::Draft => {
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
            MenuTab::Basic | MenuTab::Text | MenuTab::Input => {}
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn apply_menu_action<H: HardwareBackend>(
        &mut self,
        action: MenuTouchAction,
        hw: &mut H,
    ) -> RefreshMode {
        if !is_exit_confirm_action(&action) {
            self.menu.disarm_exit_confirm();
        }
        match action {
            MenuTouchAction::None => RefreshMode::None,
            MenuTouchAction::CloseMenu => {
                self.menu.close();
                RefreshMode::ForceFull
            }
            MenuTouchAction::SelectTab(tab) => {
                if !self.has_bluetooth && tab == MenuTab::Bluetooth {
                    return RefreshMode::None;
                }
                self.menu.set_active_tab(tab);
                self.on_menu_tab_selected(tab);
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
            MenuTouchAction::SetNativeImeMode(en) => {
                if !en {
                    self.commit_ime_into_active_document_with(CommitImeOptions {
                        show_read_only_notice: false,
                        sync_inactive_pane: true,
                        clear_phantom_gap: true,
                        reset_viewport: true,
                        auto_ruby: AutoRubyCommitPolicy::FollowConfig,
                    });
                }
                self.update_config(|config| config.ime.native_mode = en);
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
            MenuTouchAction::SetAutoRubyMode(en) => {
                if en && !self.typeset_profile.ruby_features_enabled {
                    return RefreshMode::None;
                }
                self.update_config(|config| config.auto_ruby_mode = en);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::CreateNewDraft => {
                let created = self.create_and_switch_new_draft();
                self.menu.close();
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
                self.menu.close();
                RefreshMode::ForceFull
            }
            MenuTouchAction::ReloadUserDict => {
                let count = self
                    .ime
                    .learning_store_mut()
                    .map(|store| store.reload_user_dict())
                    .unwrap_or(0);
                self.set_notice(crate::locale::active::format_user_dict_reloaded(count));
                RefreshMode::QualityGc16
            }
            // Phase 4C `[ 原稿 ]` workspace row: mode switches close the
            // menu into the editor; the secondary-open flag simply flips
            // (the menu stays up so its inverted state is visible).
            MenuTouchAction::ToggleOutline => {
                self.menu.close();
                self.toggle_outline()
            }
            MenuTouchAction::ToggleSplitScreen => {
                self.menu.close();
                self.toggle_split_screen()
            }
            MenuTouchAction::ToggleSplitDiff => {
                // Always close the menu: with no `.bak` the toggle
                // only sets the status-bar notice, which must be
                // visible once the menu overlay is gone — hence ForceFull
                // whenever the menu was up, so no menu pixels linger.
                let was_menu_open = self.menu.is_open();
                let mode = self.toggle_split_diff();
                self.menu.close();
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
            MenuTouchAction::ToggleOpenDraftInSecondary => {
                self.menu.toggle_open_draft_in_secondary();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::OpenDraftInSecondary(id) => self.open_draft_in_secondary_pane(&id),
            MenuTouchAction::SelectDraft(id) => {
                if id != self.current_draft_id() {
                    let closed_overlay =
                        self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
                    let Some(flush) = self.flush_before_transition("SelectDraft") else {
                        self.menu.close();
                        return if closed_overlay {
                            RefreshMode::ForceFull
                        } else {
                            RefreshMode::QualityGc16
                        };
                    };
                    // Active pane switches drafts; a draft already open in
                    // the other pane is shared, never loaded twice.
                    match self.load_or_open_document(&id, false) {
                        Some(document_id) => {
                            let active = self.workspace.active_pane_id();
                            self.workspace.assign_document_to_pane(active, document_id);
                            self.workspace.close_unreferenced_documents();
                            self.viewport_mut().reset_to_cursor();
                            self.update_last_draft_config();
                            if let Some(aux_label) = flush.auxiliary_failure_label() {
                                self.set_notice(
                                    crate::locale::active::format_aux_failure_draft_saved(
                                        aux_label,
                                    ),
                                );
                            }
                        }
                        None => {
                            self.set_notice(crate::locale::active::format_draft_load_failed(&id));
                            self.menu.close();
                            return if closed_overlay {
                                RefreshMode::ForceFull
                            } else {
                                RefreshMode::QualityGc16
                            };
                        }
                    }
                }
                self.menu.close();
                RefreshMode::ForceFull
            }
            MenuTouchAction::SetDraftPage(p) => {
                self.menu.set_draft_page(p);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtTogglePower(on) => {
                self.bt.send(BtCommand::SetPowered(on));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtToggleScan => {
                self.menu.set_bt_page(0);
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
                self.menu.set_bt_page(p);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::FullRefresh => {
                self.menu.close();
                RefreshMode::ForceFull
            }
            MenuTouchAction::ArmExitConfirm => {
                self.menu.arm_exit_confirm();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::ConfirmExit => {
                let flush = self.flush_and_save_draft_result(false);
                if !flush.manuscript_saved() && !self.menu.exit_save_failure_confirmed() {
                    self.menu.mark_exit_save_failure_and_close();
                    self.set_notice(crate::locale::active::NOTICE_EXIT_SAVE_FAILED);
                    return RefreshMode::ForceFull;
                }
                if flush.manuscript_saved() {
                    self.log_auxiliary_flush_failure("ConfirmExit", &flush);
                }
                self.request_exit(ExitReason::ReturnToKobo);
                RefreshMode::None
            }
        }
    }

    /// Phase 4C: opens `draft_id` in the Secondary pane (enabling split
    /// screen first when needed) after the usual flush guard. The
    /// Primary pane and its document are untouched; opening the
    /// Primary's own draft yields same-draft dual view.
    fn open_draft_in_secondary_pane(&mut self, draft_id: &str) -> RefreshMode {
        let closed_overlay = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        let Some(flush) = self.flush_before_transition("OpenDraftInSecondary") else {
            self.menu.close();
            return if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::QualityGc16
            };
        };
        let Some(document_id) = self.load_or_open_document(draft_id, false) else {
            self.set_notice(crate::locale::active::format_draft_load_failed(draft_id));
            self.menu.close();
            return if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::QualityGc16
            };
        };
        // Split and outline are mutually exclusive; any active diff
        // belonged to the previous Secondary document.
        self.workspace.exit_outline();
        self.clear_split_diff_state();
        if !self.workspace.is_split() {
            self.workspace.enter_split_with_primary_focus();
        }
        self.workspace
            .assign_document_to_pane(PaneId::Secondary, document_id);
        self.workspace.close_unreferenced_documents();
        self.update_last_draft_config();
        if let Some(aux_label) = flush.auxiliary_failure_label() {
            self.set_notice(crate::locale::active::format_aux_failure_draft_saved(
                aux_label,
            ));
        }
        // One-shot flag: a successful secondary open resets it, so
        // the next menu visit cannot misroute a primary switch.
        self.menu.clear_open_draft_in_secondary();
        self.menu.close();
        RefreshMode::ForceFull
    }

    pub fn build_menu_state(&self) -> OverlayMenuState {
        let bt_snap = self.bt.latest();
        let active_tab = if !self.has_bluetooth && self.menu.active_tab() == MenuTab::Bluetooth {
            MenuTab::Basic
        } else {
            self.menu.active_tab()
        };
        OverlayMenuState {
            active_tab,
            exit_confirm_armed: self.menu.exit_confirm_armed(),
            has_bluetooth: self.has_bluetooth,
            device_name: self.device_name,
            genko_cells_per_sheet: self.typeset_profile.genko_cells_per_sheet(),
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
            ruby_features_enabled: self.typeset_profile.ruby_features_enabled,
            auto_ruby_mode: self.config().auto_ruby_mode
                && self.typeset_profile.ruby_features_enabled,
            drafts: self.drafts.summaries().to_vec(),
            current_draft_id: self.current_draft_id().to_string(),
            draft_page: self.menu.draft_page(),
            user_dict_word_count: self
                .ime
                .learning_store()
                .map(|store| store.user_word_count())
                .unwrap_or(0),
            outline_open: self.workspace.is_outline_open(),
            split_enabled: self.workspace.is_split(),
            split_diff_enabled: self.is_split_diff_active(),
            open_draft_in_secondary: self.menu.open_draft_in_secondary(),
            bt_powered: bt_snap.powered,
            bt_scanning: bt_snap.scanning,
            bt_status: bt_snap.status.clone(),
            bt_connecting_mac: bt_snap.connecting_mac.clone(),
            bt_active_keyboard_name: self.active_keyboard_name().map(str::to_string),
            bt_devices: bt_snap.devices.clone(),
            bt_page: self.menu.bt_page(),
        }
    }
}
