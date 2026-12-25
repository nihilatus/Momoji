//! Touch hit-testing translation and focus-priority routing.
//!
//! Modal touch helpers (`handle_pairing_modal_tap`, `handle_recovery_modal_tap`)
//! are isolated so Phase 5C can lift them directly into `app/surfaces/`.

use crate::app::keymap::InputContext;
use crate::app::{PaneId, RefreshMode, WriterApp};
use crate::bluetooth::BtCommand;
use crate::hardware::HardwareBackend;
use crate::kernel::{RectF, WritingDirection};
use crate::render::native_touch_to_logical;
use crate::ui::{
    bt_badge_rect, compute_outline_geometry, compute_split_geometry, hit_test_outline,
    hit_test_overlay_menu, hit_test_pairing_dialog, hit_test_recovery_dialog, menu_trigger_rect,
    CandidateTapAction, MenuTab, MenuTouchAction, OutlineTouchAction, PairingDialogAction,
    RecoveryDialogAction, SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};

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
            return self.handle_pairing_modal_tap(lw, lh, lx, ly);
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
            return self.handle_recovery_modal_tap(lw, lh, lx, ly);
        }

        // Bottom-right [ ☰ ] trigger
        if menu_trigger_rect(lw, lh).contains(lx, ly) {
            self.menu.open_default();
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
            self.menu.open_tab(MenuTab::Bluetooth);
            self.bt.send(BtCommand::Refresh);
            return (TouchOutcome::BtBadge, RefreshMode::QualityGc16);
        }

        if self.workspace.is_outline_open() {
            return self.handle_outline_tap(lw, lh, lx, ly);
        }

        if self.workspace.is_split() {
            return self.handle_split_tap(lw, lh, lx, ly);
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

    fn handle_pairing_modal_tap(
        &mut self,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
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
        (TouchOutcome::PairingDialog(action), mode)
    }

    fn handle_recovery_modal_tap(
        &mut self,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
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
        (TouchOutcome::RecoveryDialog(action), mode)
    }

    /// Phase 4B outline routing: panel taps act on the outline
    /// (close / page / jump-to-heading / focus); an editor tap
    /// while outline-focused only returns focus (never pages),
    /// and while editor-focused it pages within the editor rect.
    fn handle_outline_tap(
        &mut self,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
        self.refresh_outline_cache();
        let geometry = compute_outline_geometry(
            lw,
            lh,
            self.workspace.outline_cache().entries.len(),
            self.workspace.outline_cache().page_start,
        );
        if geometry.divider.contains(lx, ly) {
            return (TouchOutcome::None, RefreshMode::None);
        }
        if geometry.panel.contains(lx, ly) {
            let action = hit_test_outline(&geometry, lx, ly);
            let mode = match action {
                OutlineTouchAction::Close => self.close_outline(),
                OutlineTouchAction::PrevPage => {
                    let cache = self.workspace.outline_cache();
                    let new_start = cache.page_start.saturating_sub(geometry.per_page);
                    if new_start == cache.page_start {
                        RefreshMode::None
                    } else {
                        self.workspace.outline_cache_mut().page_start = new_start;
                        RefreshMode::QualityGc16
                    }
                }
                OutlineTouchAction::NextPage => {
                    let per_page = geometry.per_page.max(1);
                    let cache = self.workspace.outline_cache();
                    let last_start = if cache.entries.is_empty() {
                        0
                    } else {
                        ((cache.entries.len() - 1) / per_page) * per_page
                    };
                    let new_start = (cache.page_start + per_page).min(last_start);
                    if new_start == cache.page_start {
                        RefreshMode::None
                    } else {
                        self.workspace.outline_cache_mut().page_start = new_start;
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
        (TouchOutcome::None, RefreshMode::None)
    }

    /// Phase 4A split routing: a tap in the inactive pane only switches
    /// focus (never pages); a tap in the active pane applies the usual
    /// page zones scoped to that pane's rect.
    fn handle_split_tap(
        &mut self,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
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
        if hit_pane != self.workspace.active_pane_id() {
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
        (TouchOutcome::BodyPage(page), mode)
    }
}
