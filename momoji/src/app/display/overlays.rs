//! Global status/candidate bars and modal overlay rendering tail.
//!
//! `render_overlays_and_flush` is the single shared overlay hook for
//! single-pane, split, and outline rendering (Phase 5C `ModalSurface` seam).

use crate::app::{PaneId, RefreshMode, WriterApp};
use crate::display::DisplayBackend;
use crate::ime::ImeRenderState;
use crate::kernel::PairingPrompt;
use crate::ui::writer_view::{
    compute_candidate_bar_layout, render_candidate_bar, render_status_bar,
};
use crate::ui::{render_overlay_menu, render_pairing_dialog, render_recovery_dialog};

impl WriterApp {
    /// Single global status bar (for `pane_id`) + candidate bar, shared
    /// by split and outline rendering.
    pub(super) fn render_global_status_and_candidate_bar(
        &mut self,
        pane_id: PaneId,
        lw: usize,
        lh: usize,
        show_candidate: bool,
        ime_state: &ImeRenderState,
    ) {
        let doc_id = self.pane(pane_id).document_id;
        let snapshot = self.pane_render_snapshot(doc_id);
        let global_model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            show_candidate,
        );
        let direction = self.config().direction;
        render_status_bar(
            self.display.logical_canvas_mut(),
            &mut self.fonts,
            &self.workspace.pane(pane_id).viewport,
            direction,
            &global_model,
        );
        if show_candidate && !ime_state.active_candidates.is_empty() {
            let font_size_px = self.config().font_size_px as f32;
            let layout = compute_candidate_bar_layout(
                lw,
                lh,
                &ime_state.active_candidates,
                ime_state.selected_candidate_index,
                font_size_px,
                &mut self.fonts,
            );
            if let Some(layout) = layout {
                render_candidate_bar(self.display.logical_canvas_mut(), &mut self.fonts, &layout);
                self.last_candidate_bar = Some(layout);
            } else {
                self.last_candidate_bar = None;
            }
        } else {
            self.last_candidate_bar = None;
        }
    }

    /// Menu / recovery / pairing overlays, then flush. Shared tail of
    /// the single-pane, split and outline paths so a new overlay cannot
    /// be forgotten on one path (Phase 5C `ModalSurface` seam).
    pub(super) fn render_overlays_and_flush<D: DisplayBackend>(
        &mut self,
        fb: &D,
        mode: RefreshMode,
        active_pairing_prompt: Option<&PairingPrompt>,
    ) {
        if self.menu.is_open() {
            let menu_state = self.build_menu_state();
            render_overlay_menu(
                self.display.logical_canvas_mut(),
                &mut self.fonts,
                &menu_state,
            );
        } else if let Some(candidate) = self.current_recovery().cloned() {
            render_recovery_dialog(
                self.display.logical_canvas_mut(),
                &mut self.fonts,
                &candidate,
                self.pending_recoveries.len(),
            );
        }
        if let Some(prompt) = active_pairing_prompt {
            render_pairing_dialog(self.display.logical_canvas_mut(), &mut self.fonts, prompt);
        }
        let newly_rendered_prompt_id = active_pairing_prompt
            .map(|p| p.id)
            .filter(|&id| self.display.last_rendered_pairing_prompt_id() != Some(id));
        self.flush_rendered_to_display(fb, mode, newly_rendered_prompt_id);
    }
}
