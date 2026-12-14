use super::{RefreshMode, WriterApp};
use crate::display::EinkDisplay;
use crate::render::plan_dirty_rects;
use crate::ui::{
    render_overlay_menu, render_pairing_dialog, render_recovery_dialog, render_sleep_screen_native,
    render_writer_screen, WriterRenderModel,
};

impl WriterApp {
    pub fn render_and_flush(&mut self, fb: &EinkDisplay, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        let (lw, lh) = self
            .config
            .orientation
            .logical_size(self.native_w, self.native_h);
        self.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let snap = self.doc_buffer.build_display_snapshot(&ime_state);
        let metrics = self.doc_buffer.text_metrics();
        let notice_str = self
            .status_notice
            .as_ref()
            .map(|(s, _)| s.as_str())
            .or(self.save_error_notice.as_deref());
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();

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
                && active_pairing_prompt.is_none()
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

        if let Some(ref prompt) = active_pairing_prompt {
            render_pairing_dialog(&mut self.logical_canvas, &mut self.fonts, prompt);
        }
        let newly_rendered_prompt_id = active_pairing_prompt
            .as_ref()
            .map(|p| p.id)
            .filter(|&id| self.last_rendered_pairing_prompt_id != Some(id));

        self.logical_canvas.project_to_native(
            self.config.orientation,
            self.native_w,
            self.native_h,
            &mut self.curr_native_gray,
        );

        let full_screen = !self.has_drawn_once || mode == RefreshMode::ForceFull;
        if full_screen {
            if let Err(error) = fb.draw_gray(
                &self.curr_native_gray,
                self.native_w as u16,
                self.native_h as u16,
                0,
                0,
                2,    // WFM_GC16
                true, // flashing full refresh
            ) {
                eprintln!("[display] Full-screen update failed (rc={})", error);
            }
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
                if let Err(error) = fb.draw_gray(&slice, r.w, r.h, r.x, r.y, wfm_code, false) {
                    eprintln!(
                        "[display] Partial update at ({},{}) {}x{} failed (rc={})",
                        r.x, r.y, r.w, r.h, error
                    );
                }
            }
        }

        if let Some(prompt_id) = newly_rendered_prompt_id {
            if let Err(error) = fb.wait_for_complete() {
                eprintln!(
                    "[display] Pairing modal wait_for_complete failed (rc={})",
                    error
                );
            }
            self.last_rendered_pairing_prompt_id = Some(prompt_id);
            self.bt.notify_pairing_prompt_rendered(prompt_id);
        }

        self.prev_native_gray
            .copy_from_slice(&self.curr_native_gray);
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

    pub fn render_status_screen(&mut self, message: &str) -> Vec<u8> {
        let (lw, lh) = self
            .config
            .orientation
            .logical_size(self.native_w, self.native_h);
        let mut canvas = crate::render::GrayCanvas::new(lw, lh);
        canvas.clear(0xFF);

        if !message.is_empty() && lw > 0 && lh > 0 {
            let lines: Vec<&str> = message.split('\n').collect();
            let target_size = 72.0f32;
            let max_line_width = lines
                .iter()
                .map(|line| {
                    self.fonts.measure_text(
                        line,
                        self.config.font_family,
                        target_size,
                        self.config.font_weight,
                    )
                })
                .fold(0.0f32, f32::max);
            let width_scale = if max_line_width > 0.0 {
                ((lw as f32 * 0.9) / max_line_width).min(1.0)
            } else {
                1.0
            };
            let line_count = lines.len() as f32;
            let line_step_scale = 1.45;
            let height_scale =
                ((lh as f32 * 0.8) / (line_count * target_size * line_step_scale)).min(1.0);
            let font_size = (target_size * width_scale.min(height_scale)).max(10.0);
            let line_step = font_size * line_step_scale;
            let total_height = (line_count - 1.0) * line_step + font_size;
            let start_y = (lh as f32 - total_height) * 0.5 + font_size * 0.85;

            for (index, line) in lines.iter().enumerate() {
                let width = self.fonts.measure_text(
                    line,
                    self.config.font_family,
                    font_size,
                    self.config.font_weight,
                );
                self.fonts.draw_text(
                    &mut canvas,
                    line,
                    (lw as f32 - width) * 0.5,
                    start_y + index as f32 * line_step,
                    self.config.font_family,
                    font_size,
                    self.config.font_weight,
                    0x00,
                    None,
                );
            }
        }

        let mut native = vec![0xFFu8; self.native_w * self.native_h];
        canvas.project_to_native(
            self.config.orientation,
            self.native_w,
            self.native_h,
            &mut native,
        );
        native
    }
}
