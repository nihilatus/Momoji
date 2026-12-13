use super::{RefreshMode, WriterApp};
use crate::fbink::FbInk;
use crate::render::plan_dirty_rects;
use crate::ui::{
    render_overlay_menu, render_recovery_dialog, render_sleep_screen_native, render_writer_screen,
    WriterRenderModel,
};

impl WriterApp {
    pub fn render_and_flush(&mut self, fb: &FbInk, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        let (lw, lh) = self.config.orientation.logical_size(self.native_w, self.native_h);
        self.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let snap = self.doc_buffer.build_display_snapshot(&ime_state);
        let metrics = self.doc_buffer.text_metrics();
        let notice_str = self
            .status_notice
            .as_ref()
            .map(|(s, _)| s.as_str())
            .or(self.save_error_notice.as_deref());

        let model = WriterRenderModel {
            content: &snap.display_text,
            cursor_byte: snap.display_cursor_byte,
            clause_spans: &snap.clause_spans,
            selection_start_byte: snap.selection_start_byte,
            selection_end_byte: snap.selection_end_byte,
            file_name: &self.current_draft_id,
            doc_dirty: self.doc_dirty,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: ime_state.mode_badge(),
            draft_focus_mode: self.config.draft_focus_mode,
            battery_pct: self.device_state.battery_pct,
            is_charging: self.device_state.is_charging,
            bt_keyboard_connected: self.active_keyboard_name.is_some(),
            status_notice: notice_str,
            phantom_gap: self.phantom_gap.as_ref(),
            show_candidate_bar: !self.menu_open
                && !self.has_pending_recovery()
                && ime_state.show_candidate_bar(),
            candidates: &ime_state.active_candidates,
            selected_candidate_index: ime_state.selected_candidate_index,
        };

        self.last_candidate_bar = render_writer_screen(
            &mut self.logical_canvas,
            &mut self.fonts,
            &mut self.viewport,
            self.config.direction,
            self.config.font_family,
            self.config.font_size_px as f32,
            self.config.font_weight,
            &model,
        );

        if self.menu_open {
            let menu_state = self.build_menu_state();
            render_overlay_menu(&mut self.logical_canvas, &mut self.fonts, &menu_state);
        } else if let Some(candidate) = self.current_recovery().cloned() {
            render_recovery_dialog(
                &mut self.logical_canvas,
                &mut self.fonts,
                &candidate,
                self.pending_recoveries.len(),
            );
        }

        self.logical_canvas.project_to_native(
            self.config.orientation,
            self.native_w,
            self.native_h,
            &mut self.curr_native_gray,
        );

        let full_screen = !self.has_drawn_once || mode == RefreshMode::ForceFull;
        if full_screen {
            let _ = fb.draw_gray(
                &self.curr_native_gray,
                self.native_w as u16,
                self.native_h as u16,
                0,
                0,
                2,    // WFM_GC16
                true, // flashing full refresh
            );
            self.has_drawn_once = true;
        } else {
            let rects = plan_dirty_rects(
                &self.prev_native_gray,
                &self.curr_native_gray,
                self.native_w,
                self.native_h,
            );
            let wfm_code = match mode {
                RefreshMode::FastDu => 0,
                _ => 2, // non-flashing GC16 for sharp text & menus
            };
            for r in rects {
                let slice = r.extract_pixels(&self.curr_native_gray, self.native_w);
                let _ = fb.draw_gray(&slice, r.w, r.h, r.x, r.y, wfm_code, false);
            }
        }

        self.prev_native_gray.copy_from_slice(&self.curr_native_gray);
    }

    pub fn render_sleep_screen(&mut self) -> Vec<u8> {
        render_sleep_screen_native(
            self.native_w,
            self.native_h,
            self.config.orientation,
            self.config.direction,
            self.config.font_family,
            self.config.font_weight,
            &mut self.fonts,
        )
    }
}
