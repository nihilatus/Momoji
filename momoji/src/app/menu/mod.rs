//! Overlay-menu state container with encapsulated transitions.

mod actions;
mod touch;

pub(in crate::app) use touch::TouchOutcome;

use crate::app::{TeardownReason, WriterApp};
use crate::ui::MenuTab;

/// Overlay-menu state: menu visibility, active tab, the two-step
/// exit confirmation (armed + save-failure latch), draft/Bluetooth
/// list paging, and the one-shot open-in-secondary menu flag.
pub(in crate::app) struct MenuOverlayState {
    open: bool,
    active_tab: MenuTab,
    exit_confirm_armed: bool,
    exit_save_failure_confirmed: bool,
    draft_page: usize,
    bt_page: usize,
    /// Phase 4C `[ 原稿 ]` menu flag: when on, tapping a draft row opens
    /// it in the Secondary pane instead of the active pane.
    open_draft_in_secondary: bool,
}

impl MenuOverlayState {
    pub(in crate::app) fn new() -> Self {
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

    pub(in crate::app) fn is_open(&self) -> bool {
        self.open
    }

    pub(in crate::app) fn open_default(&mut self) {
        self.open = true;
        self.exit_confirm_armed = false;
    }

    pub(in crate::app) fn open_tab(&mut self, tab: MenuTab) {
        self.open = true;
        self.active_tab = tab;
        self.exit_confirm_armed = false;
    }

    pub(in crate::app) fn close(&mut self) {
        self.open = false;
    }

    pub(in crate::app) fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub(in crate::app) fn active_tab(&self) -> MenuTab {
        self.active_tab
    }

    pub(in crate::app) fn set_active_tab(&mut self, tab: MenuTab) {
        self.active_tab = tab;
    }

    pub(in crate::app) fn is_bluetooth_tab_open(&self) -> bool {
        self.open && self.active_tab == MenuTab::Bluetooth
    }

    pub(in crate::app) fn is_draft_tab_open(&self) -> bool {
        self.open && self.active_tab == MenuTab::Draft
    }

    pub(in crate::app) fn exit_confirm_armed(&self) -> bool {
        self.exit_confirm_armed
    }

    pub(in crate::app) fn arm_exit_confirm(&mut self) {
        self.exit_confirm_armed = true;
    }

    pub(in crate::app) fn disarm_exit_confirm(&mut self) {
        self.exit_confirm_armed = false;
    }

    pub(in crate::app) fn exit_save_failure_confirmed(&self) -> bool {
        self.exit_save_failure_confirmed
    }

    pub(in crate::app) fn mark_exit_save_failure_and_close(&mut self) {
        self.exit_save_failure_confirmed = true;
        self.exit_confirm_armed = false;
        self.open = false;
    }

    /// Drops the exit-save-failure latch (only callers verify that no
    /// document still carries a save error).
    pub(in crate::app) fn clear_exit_save_failure(&mut self) {
        self.exit_save_failure_confirmed = false;
    }

    pub(in crate::app) fn draft_page(&self) -> usize {
        self.draft_page
    }

    pub(in crate::app) fn set_draft_page(&mut self, page: usize) {
        self.draft_page = page;
    }

    pub(in crate::app) fn bt_page(&self) -> usize {
        self.bt_page
    }

    pub(in crate::app) fn set_bt_page(&mut self, page: usize) {
        self.bt_page = page;
    }

    pub(in crate::app) fn open_draft_in_secondary(&self) -> bool {
        self.open_draft_in_secondary
    }

    pub(in crate::app) fn toggle_open_draft_in_secondary(&mut self) {
        self.open_draft_in_secondary = !self.open_draft_in_secondary;
    }

    pub(in crate::app) fn clear_open_draft_in_secondary(&mut self) {
        self.open_draft_in_secondary = false;
    }

    /// Dismisses the overlay for a key press (closes it and disarms
    /// the exit confirmation). Returns whether it had been open.
    pub(in crate::app) fn dismiss_for_key(&mut self) -> bool {
        let was_open = self.open;
        if was_open {
            self.open = false;
            self.exit_confirm_armed = false;
        }
        was_open
    }
}

impl WriterApp {
    pub fn menu_open(&self) -> bool {
        self.menu.is_open()
    }

    pub fn set_menu_open(&mut self, open: bool) {
        if open {
            let _ = self.teardown_transient_modes(TeardownReason::MenuOpen);
        }
        self.menu.set_open(open);
    }

    pub(in crate::app) fn open_menu_default(&mut self) -> bool {
        let closed_overlay = self.teardown_transient_modes(TeardownReason::MenuOpen);
        self.menu.open_default();
        closed_overlay
    }

    pub(in crate::app) fn open_menu_tab(&mut self, tab: MenuTab) -> bool {
        let closed_overlay = self.teardown_transient_modes(TeardownReason::MenuOpen);
        let tab = if !self.has_bluetooth && tab == MenuTab::Bluetooth {
            MenuTab::Basic
        } else {
            tab
        };
        self.menu.open_tab(tab);
        closed_overlay
    }

    pub fn active_tab(&self) -> MenuTab {
        self.menu.active_tab()
    }

    pub fn set_active_tab(&mut self, tab: MenuTab) {
        let tab = if !self.has_bluetooth && tab == MenuTab::Bluetooth {
            MenuTab::Basic
        } else {
            tab
        };
        self.menu.set_active_tab(tab);
    }

    pub fn exit_confirm_armed(&self) -> bool {
        self.menu.exit_confirm_armed()
    }

    pub fn exit_save_failure_confirmed(&self) -> bool {
        self.menu.exit_save_failure_confirmed()
    }

    pub fn open_draft_in_secondary(&self) -> bool {
        self.menu.open_draft_in_secondary()
    }
}
