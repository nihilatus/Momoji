//! Touch hit-testing translation and focus-priority routing.
//!
//! Modal touch surfaces live in `app/surfaces/`; non-modal outline, split,
//! candidate-bar, and body page zones stay here.

use crate::app::{ImeTarget, PaneId, RefreshMode, WorkspaceMode, WriterApp};
use crate::bluetooth::BtCommand;
use crate::hardware::HardwareBackend;
use crate::kernel::{RectF, WritingDirection};
use crate::render::native_touch_to_logical;
use crate::ui::{
    bt_badge_rect, compute_outline_geometry, compute_split_geometry, hit_test_outline,
    menu_trigger_rect, CandidateTapAction, FuriganaTouchAction, LexiconTouchAction, MenuTab,
    MenuTouchAction, OutlineTouchAction, PairingDialogAction, RecoveryDialogAction,
    ZhuyinTouchAction, SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};

/// Candidate-bar tap kind for the `[touch]` diagnostic outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CandidateTouch {
    Pick,
    Focus,
}

/// Body page zone tapped (28% / 44% / 28% zones, direction-aware).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum BodyPageTouch {
    Prev,
    Next,
    Cursor,
}

/// Single-exit touch routing outcome. `handle_touch_tap_inner`
/// returns this with the refresh mode so the outer wrapper can emit
/// exactly one `[touch]` line per tap (no early return can skip it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum TouchOutcome {
    PairingDialog(PairingDialogAction),
    Menu(MenuTouchAction),
    RecoveryDialog(RecoveryDialogAction),
    LexiconOverlay(LexiconTouchAction),
    ZhuyinOverlay(ZhuyinTouchAction),
    FuriganaOverlay(FuriganaTouchAction),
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
        // (`app::surfaces::ActiveModal`): pairing > menu > recovery,
        // then candidate/outline/split/body zones below.
        if let Some(modal) = self.active_modal() {
            return modal
                .handle_touch(self, hw, lw, lh, lx, ly)
                .into_outcome_and_refresh();
        }

        // Bottom-right [ ☰ ] trigger
        if menu_trigger_rect(lw, lh).contains(lx, ly) {
            let closed_overlay = self.open_menu_default();
            if self.has_bluetooth {
                self.bt.send(BtCommand::Refresh);
            }
            let refresh = if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::QualityGc16
            };
            return (TouchOutcome::MenuTrigger, refresh);
        }

        // Candidate bar tap when active
        if self.last_candidate_bar.is_some() {
            if let Some(tap) = self
                .last_candidate_bar
                .as_ref()
                .and_then(|bar| bar.hit_test(lx, ly))
            {
                if let Some((kind, refresh)) = self.apply_candidate_bar_tap(tap) {
                    return (TouchOutcome::CandidateBar(kind), refresh);
                }
            }
        } else if self.has_bluetooth && bt_badge_rect(lw, lh).contains(lx, ly) {
            // Tapping the KB status badge opens the Bluetooth tab directly
            let closed_overlay = self.open_menu_tab(MenuTab::Bluetooth);
            self.bt.send(BtCommand::Refresh);
            let refresh = if closed_overlay {
                RefreshMode::ForceFull
            } else {
                RefreshMode::QualityGc16
            };
            return (TouchOutcome::BtBadge, refresh);
        }

        self.route_non_modal_workspace_tap(lw, lh, lx, ly)
    }

    /// Routes a candidate-bar touch tap to the active [`ImeTarget`] owner.
    /// In `RubyField` mode the selected candidate commits strictly into
    /// `FuriganaEditState.reading_input` (sanitized) without touching the
    /// body buffer, dirty flags, or viewport.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub(in crate::app) fn apply_candidate_bar_tap(
        &mut self,
        tap: CandidateTapAction,
    ) -> Option<(CandidateTouch, RefreshMode)> {
        match self.ime_target() {
            ImeTarget::RubyField => match tap {
                CandidateTapAction::PickCandidate(idx) => {
                    let committed = self.ime.pick_candidate_by_index(idx)?;
                    let _ = self.ime.take_last_committed_conversion();
                    if !committed.is_empty() {
                        let _ = self.insert_ruby_text_into_overlay(&committed, 0);
                    }
                    if self.ime.phase() != crate::ime::ImePhase::CandidateBar {
                        self.last_candidate_bar = None;
                    }
                    Some((CandidateTouch::Pick, RefreshMode::QualityGc16))
                }
                CandidateTapAction::FocusCandidate(idx) => self
                    .ime
                    .focus_candidate_by_index(idx)
                    .then_some((CandidateTouch::Focus, RefreshMode::QualityGc16)),
            },
            ImeTarget::BodyEditor => match tap {
                CandidateTapAction::PickCandidate(idx) => {
                    if let Some(mode) = self.reject_if_read_only(false) {
                        return Some((CandidateTouch::Pick, mode));
                    }
                    let committed = self.ime.pick_candidate_by_index(idx)?;
                    self.observe_learning_dirty();
                    let committed_conversion = self.ime.take_last_committed_conversion();
                    if !committed.is_empty() {
                        let effective = self.format_body_ime_commit(
                            &committed,
                            committed_conversion,
                            self.config().auto_ruby_mode,
                        );
                        self.doc_buffer_mut().insert(&effective);
                        self.mark_doc_dirty();
                    }
                    self.workspace.sync_active_pane_from_buffer();
                    self.workspace.sync_inactive_pane_with_document();
                    self.viewport_mut().reset_to_cursor();
                    self.sync_split_diff_other_viewport();
                    Some((CandidateTouch::Pick, RefreshMode::QualityGc16))
                }
                CandidateTapAction::FocusCandidate(idx) => self
                    .ime
                    .focus_candidate_by_index(idx)
                    .then_some((CandidateTouch::Focus, RefreshMode::QualityGc16)),
            },
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn route_non_modal_workspace_tap(
        &mut self,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> (TouchOutcome, RefreshMode) {
        match self.workspace.mode() {
            WorkspaceMode::Outline { .. } => self.handle_outline_tap(lw, lh, lx, ly),
            WorkspaceMode::Split { .. } => self.handle_split_tap(lw, lh, lx, ly),
            WorkspaceMode::Single => {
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
        }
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
