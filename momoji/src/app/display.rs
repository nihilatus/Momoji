use super::{RefreshMode, WriterApp, DISPLAY_RETRY_BACKOFFS_MS};
use crate::display::{DisplayBackend, Waveform};
use crate::render::plan_dirty_rects;
use crate::ui::{
    render_overlay_menu, render_pairing_dialog, render_recovery_dialog, render_sleep_screen_native,
    render_writer_screen_cached, WriterRenderModel,
};
use std::time::Duration;

impl WriterApp {
    pub fn render_and_flush<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        let (lw, lh) = self
            .config
            .orientation
            .logical_size(self.native_w, self.native_h);
        self.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let metrics = self.doc_buffer.text_metrics();
        let notice_str = self
            .status_notice
            .as_ref()
            .map(|(s, _)| s.as_str())
            .or(self.save_error_notice.as_deref());
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();

        let (selection_start, selection_end) = self
            .doc_buffer
            .selection_range()
            .map_or((None, None), |(start, end)| (Some(start), Some(end)));
        let model = WriterRenderModel {
            // The cached renderer reads visible paragraphs via slice_cow on
            // the buffer; the legacy fallback overrides `content` itself.
            content: "",
            cursor_byte: self.doc_buffer.cursor(),
            clause_spans: &[],
            selection_start_byte: selection_start,
            selection_end_byte: selection_end,
            file_name: &self.current_draft_id,
            doc_dirty: self.doc_dirty,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
            ime_mode_badge: self.config.ime.mode_badge(),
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

        self.last_candidate_bar = render_writer_screen_cached(
            &mut self.logical_canvas,
            &mut self.fonts,
            &mut self.viewport,
            self.config.direction,
            self.config.font_family,
            self.config.font_size_px as f32,
            self.config.font_weight,
            &model,
            &self.doc_buffer,
            &ime_state,
            self.phantom_gap.as_ref(),
            &mut self.layout_cache,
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
            &mut self.rendered_native_gray,
        );

        let effective_mode = mode.merge(self.pending_retry_mode);
        let full_screen = self.needs_full_refresh || effective_mode == RefreshMode::ForceFull;
        let mut all_submitted = true;

        if full_screen {
            let Ok(native_w) = u16::try_from(self.native_w) else {
                eprintln!("[display] Native width {} exceeds u16::MAX", self.native_w);
                return;
            };
            let Ok(native_h) = u16::try_from(self.native_h) else {
                eprintln!("[display] Native height {} exceeds u16::MAX", self.native_h);
                return;
            };
            match fb.draw_gray(
                &self.rendered_native_gray,
                native_w,
                native_h,
                0,
                0,
                Waveform::Gc16,
                true, // flashing full refresh
            ) {
                Ok(()) => {
                    self.needs_full_refresh = false;
                    self.submitted_native_gray
                        .copy_from_slice(&self.rendered_native_gray);
                }
                Err(error) => {
                    eprintln!("[display] Full-screen update failed: {}", error);
                    self.needs_full_refresh = true;
                    all_submitted = false;
                }
            }
        } else {
            let rects = plan_dirty_rects(
                &self.submitted_native_gray,
                &self.rendered_native_gray,
                self.native_w,
                self.native_h,
            );
            let waveform = match effective_mode {
                RefreshMode::FastDu => Waveform::Du,
                _ => Waveform::Gc16, // non-flashing GC16 for sharp text & menus
            };
            for r in rects {
                let slice = r.extract_pixels(&self.rendered_native_gray, self.native_w);
                match fb.draw_gray(&slice, r.w, r.h, r.x, r.y, waveform, false) {
                    Ok(()) => {
                        r.copy_pixels(
                            &self.rendered_native_gray,
                            &mut self.submitted_native_gray,
                            self.native_w,
                        );
                    }
                    Err(error) => {
                        eprintln!(
                            "[display] Partial update at ({},{}) {}x{} failed: {}",
                            r.x, r.y, r.w, r.h, error
                        );
                        all_submitted = false;
                        break;
                    }
                }
            }
        }

        if all_submitted {
            self.pending_retry_mode = RefreshMode::None;
            self.display_retry_at = None;
            self.display_retry_attempts = 0;

            if let Some(prompt_id) = newly_rendered_prompt_id {
                if let Err(error) = fb.wait_for_complete() {
                    eprintln!(
                        "[display] Pairing modal wait_for_complete failed: {}",
                        error
                    );
                }
                self.last_rendered_pairing_prompt_id = Some(prompt_id);
                self.bt.notify_pairing_prompt_rendered(prompt_id);
            }
        } else {
            let failed_mode = if full_screen {
                RefreshMode::ForceFull
            } else {
                effective_mode
            };
            self.pending_retry_mode = self.pending_retry_mode.merge(failed_mode);
            if let Some(&delay_ms) = DISPLAY_RETRY_BACKOFFS_MS.get(self.display_retry_attempts) {
                self.display_retry_attempts += 1;
                self.display_retry_at = Some(self.now() + Duration::from_millis(delay_ms));
            } else {
                self.display_retry_at = None;
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{stop_test_app, test_app};
    use crate::bluetooth::{PairingPrompt, PairingPromptKind, PairingUiAction};
    use crate::display::DisplayError;
    use crate::ime::{HardwareKeyStroke, KeyCode};
    use crate::render::dirty_rect::NativeDirtyRect;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct DrawCall {
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        waveform: Waveform,
        is_flashing: bool,
    }

    struct RecordingDisplay {
        width: usize,
        height: usize,
        panel_pixels: RefCell<Vec<u8>>,
        scripted_results: RefCell<VecDeque<Result<(), DisplayError>>>,
        calls: RefCell<Vec<DrawCall>>,
        wait_for_complete_calls: Cell<usize>,
    }

    impl RecordingDisplay {
        fn new(width: usize, height: usize, sentinel: u8) -> Self {
            Self {
                width,
                height,
                panel_pixels: RefCell::new(vec![sentinel; width * height]),
                scripted_results: RefCell::new(VecDeque::new()),
                calls: RefCell::new(Vec::new()),
                wait_for_complete_calls: Cell::new(0),
            }
        }

        fn push_results(&self, results: impl IntoIterator<Item = Result<(), DisplayError>>) {
            self.scripted_results.borrow_mut().extend(results);
        }

        fn take_calls(&self) -> Vec<DrawCall> {
            std::mem::take(&mut *self.calls.borrow_mut())
        }

        fn panel_pixels(&self) -> Vec<u8> {
            self.panel_pixels.borrow().clone()
        }

        fn fill_panel(&self, value: u8) {
            self.panel_pixels.borrow_mut().fill(value);
        }

        fn wait_calls(&self) -> usize {
            self.wait_for_complete_calls.get()
        }
    }

    impl DisplayBackend for RecordingDisplay {
        fn draw_gray(
            &self,
            data: &[u8],
            width: u16,
            height: u16,
            x: u16,
            y: u16,
            waveform: Waveform,
            is_flashing: bool,
        ) -> Result<(), DisplayError> {
            let call = DrawCall {
                x,
                y,
                w: width,
                h: height,
                waveform,
                is_flashing,
            };
            self.calls.borrow_mut().push(call);
            let outcome = self
                .scripted_results
                .borrow_mut()
                .pop_front()
                .unwrap_or(Ok(()));
            outcome?;

            let w = usize::from(width);
            let h = usize::from(height);
            let x0 = usize::from(x);
            let y0 = usize::from(y);
            assert!(x0 + w <= self.width);
            assert!(y0 + h <= self.height);
            assert!(data.len() >= w * h);
            let mut panel = self.panel_pixels.borrow_mut();
            for row in 0..h {
                let dst_start = (y0 + row) * self.width + x0;
                let src_start = row * w;
                panel[dst_start..dst_start + w].copy_from_slice(&data[src_start..src_start + w]);
            }
            Ok(())
        }

        fn wait_for_complete(&self) -> Result<(), DisplayError> {
            self.wait_for_complete_calls
                .set(self.wait_for_complete_calls.get() + 1);
            Ok(())
        }
    }

    fn trigger_two_disjoint_dirty_regions(app: &mut WriterApp) {
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
    }

    #[test]
    fn initial_full_refresh_failure_keeps_full_refresh_required_and_recovers() {
        let (mut app, root) = test_app("initial_full_failure");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);

        let failed_calls = fb.take_calls();
        assert_eq!(failed_calls.len(), 1);
        assert_eq!(
            failed_calls[0],
            DrawCall {
                x: 0,
                y: 0,
                w: app.native_w as u16,
                h: app.native_h as u16,
                waveform: Waveform::Gc16,
                is_flashing: true,
            }
        );
        assert!(app.needs_full_refresh);
        assert_eq!(app.pending_retry_mode, RefreshMode::ForceFull);
        assert!(fb.panel_pixels().iter().all(|&p| p == 0xAA));
        assert_ne!(app.submitted_native_gray, app.rendered_native_gray);

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert_eq!(recovery_calls[0], failed_calls[0]);
        assert!(!app.needs_full_refresh);
        assert_eq!(app.pending_retry_mode, RefreshMode::None);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);
        assert_eq!(app.submitted_native_gray, app.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn sleep_invalidation_and_wake_full_refresh_failure_stays_full_refresh() {
        let (mut app, root) = test_app("sleep_wake_full_failure");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert!(!app.needs_full_refresh);

        // Simulate sleep screen written directly to framebuffer and display state invalidated.
        fb.fill_panel(0x55);
        app.invalidate_display_state();
        assert!(app.needs_full_refresh);

        fb.push_results([Err(DisplayError::Os(libc::EAGAIN))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let failed_calls = fb.take_calls();
        assert_eq!(failed_calls.len(), 1);
        assert!(failed_calls[0].is_flashing);
        assert_eq!(failed_calls[0].waveform, Waveform::Gc16);
        assert!(app.needs_full_refresh);
        assert!(fb.panel_pixels().iter().all(|&p| p == 0x55));

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert_eq!(
            recovery_calls[0],
            DrawCall {
                x: 0,
                y: 0,
                w: app.native_w as u16,
                h: app.native_h as u16,
                waveform: Waveform::Gc16,
                is_flashing: true,
            }
        );
        assert!(!app.needs_full_refresh);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn partial_refresh_second_rect_failure_commits_first_and_retries_only_second() {
        let (mut app, root) = test_app("partial_second_failure");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();

        trigger_two_disjoint_dirty_regions(&mut app);
        fb.push_results([Ok(()), Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::QualityGc16);

        let first_calls = fb.take_calls();
        assert_eq!(first_calls.len(), 2);
        assert!(!first_calls[0].is_flashing);
        assert!(!first_calls[1].is_flashing);
        assert_eq!(first_calls[0].waveform, Waveform::Gc16);
        assert_eq!(first_calls[1].waveform, Waveform::Gc16);

        let r0 = NativeDirtyRect {
            x: first_calls[0].x,
            y: first_calls[0].y,
            w: first_calls[0].w,
            h: first_calls[0].h,
        };
        let r1 = NativeDirtyRect {
            x: first_calls[1].x,
            y: first_calls[1].y,
            w: first_calls[1].w,
            h: first_calls[1].h,
        };
        assert_eq!(
            r0.extract_pixels(&app.submitted_native_gray, app.native_w),
            r0.extract_pixels(&app.rendered_native_gray, app.native_w)
        );
        assert_eq!(
            r0.extract_pixels(&fb.panel_pixels(), app.native_w),
            r0.extract_pixels(&app.rendered_native_gray, app.native_w)
        );
        assert_ne!(
            r1.extract_pixels(&app.submitted_native_gray, app.native_w),
            r1.extract_pixels(&app.rendered_native_gray, app.native_w)
        );
        assert_ne!(
            r1.extract_pixels(&fb.panel_pixels(), app.native_w),
            r1.extract_pixels(&app.rendered_native_gray, app.native_w)
        );
        assert_eq!(app.pending_retry_mode, RefreshMode::QualityGc16);

        // Even if the next trigger is FastDu, pending QualityGc16 must not be downgraded and r0 is not resent.
        app.render_and_flush(&fb, RefreshMode::FastDu);
        let retry_calls = fb.take_calls();
        assert_eq!(retry_calls, vec![first_calls[1].clone()]);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);
        assert_eq!(app.submitted_native_gray, app.rendered_native_gray);
        assert_eq!(app.pending_retry_mode, RefreshMode::None);

        stop_test_app(app, root);
    }

    #[test]
    fn partial_refresh_first_rect_failure_aborts_second_and_retries_both() {
        let (mut app, root) = test_app("partial_first_failure");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let before_panel = fb.panel_pixels();
        fb.take_calls();

        trigger_two_disjoint_dirty_regions(&mut app);
        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::FastDu);

        let failed_calls = fb.take_calls();
        assert_eq!(failed_calls.len(), 1);
        assert_eq!(failed_calls[0].waveform, Waveform::Du);
        assert!(!failed_calls[0].is_flashing);
        assert_eq!(fb.panel_pixels(), before_panel);
        assert_eq!(app.submitted_native_gray, before_panel);

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let retry_calls = fb.take_calls();
        assert_eq!(retry_calls.len(), 2);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);
        assert_eq!(app.submitted_native_gray, app.rendered_native_gray);
        assert_eq!(app.pending_retry_mode, RefreshMode::None);

        stop_test_app(app, root);
    }

    #[test]
    fn auto_retry_via_tick_timers_recovers_without_new_input_and_is_bounded() {
        // Part A: transient failure recovers automatically once retry timer fires.
        let (mut app, root) = test_app("auto_retry_transient");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(app.display_retry_attempts, 1);
        assert!(app.display_retry_at.is_some());
        assert_eq!(app.tick_timers(), RefreshMode::None);

        app.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let retry_mode = app.tick_timers();
        assert_eq!(retry_mode, RefreshMode::ForceFull);
        assert!(app.display_retry_at.is_none());

        app.render_and_flush(&fb, retry_mode);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);
        assert_eq!(app.display_retry_attempts, 0);
        assert_eq!(app.tick_timers(), RefreshMode::None);
        stop_test_app(app, root);

        // Part B: persistent failure stops scheduling background retries after 3 attempts,
        // but still recovers when hardware succeeds on a later user event.
        let (mut app, root) = test_app("auto_retry_bounded");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);
        fb.push_results(vec![Err(DisplayError::Os(libc::EIO)); 4]);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(app.display_retry_attempts, 1);
        assert!(app.display_retry_at.is_some());

        for expected_attempt in 2..=DISPLAY_RETRY_BACKOFFS_MS.len() {
            app.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
            let mode = app.tick_timers();
            assert_eq!(mode, RefreshMode::ForceFull);
            app.render_and_flush(&fb, mode);
            assert_eq!(app.display_retry_attempts, expected_attempt);
            assert!(app.display_retry_at.is_some());
        }

        // Third retry (4th total attempt) exhausts the backoff table.
        app.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let final_retry = app.tick_timers();
        assert_eq!(final_retry, RefreshMode::ForceFull);
        app.render_and_flush(&fb, final_retry);
        assert_eq!(app.display_retry_attempts, DISPLAY_RETRY_BACKOFFS_MS.len());
        assert!(app.display_retry_at.is_none());
        assert_eq!(app.tick_timers(), RefreshMode::None);
        assert!(app.needs_full_refresh);
        assert_eq!(app.pending_retry_mode, RefreshMode::ForceFull);

        // Once hardware recovers, even a FastDu event triggers the preserved full refresh.
        fb.take_calls();
        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert!(recovery_calls[0].is_flashing);
        assert_eq!(recovery_calls[0].waveform, Waveform::Gc16);
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);
        assert_eq!(app.display_retry_attempts, 0);
        stop_test_app(app, root);
    }

    #[test]
    fn pairing_modal_does_not_ack_rendered_when_display_submit_fails() {
        let (mut app, root) = test_app("pairing_modal_fail_no_ack");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();

        let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
        let actions_cb = Arc::clone(&actions);
        let sink = app.bt.pairing_sink();
        sink.set_responder(Arc::new(move |action| {
            actions_cb.lock().unwrap().push(action);
        }));

        let prompt_id = sink.next_prompt_id();
        let fixture = momoji_test_support::pairing_prompt("hhkb_enter_839201");
        sink.show(PairingPrompt {
            id: prompt_id,
            kind: PairingPromptKind::EnterOnKeyboard,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: false,
        });

        let refresh = app.tick_timers();
        assert_eq!(refresh, RefreshMode::QualityGc16);

        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, refresh);

        assert_eq!(fb.wait_calls(), 0);
        assert_eq!(app.last_rendered_pairing_prompt_id, None);
        assert!(actions.lock().unwrap().is_empty());

        app.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let retry = app.tick_timers();
        assert_eq!(retry, RefreshMode::QualityGc16);
        app.render_and_flush(&fb, retry);

        assert_eq!(fb.wait_calls(), 1);
        assert_eq!(app.last_rendered_pairing_prompt_id, Some(prompt_id));
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[PairingUiAction::Rendered { prompt_id }]
        );
        assert_eq!(fb.panel_pixels(), app.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn normal_typing_stays_asynchronous_without_wait_for_complete() {
        let (mut app, root) = test_app("async_typing");
        let fb = RecordingDisplay::new(app.native_w, app.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let gc16_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        app.render_and_flush(&fb, gc16_mode);
        let commit_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
        app.render_and_flush(&fb, commit_mode);
        app.render_and_flush(&fb, RefreshMode::FastDu);

        assert_eq!(fb.wait_calls(), 0);
        stop_test_app(app, root);
    }
}
