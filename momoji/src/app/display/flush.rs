//! E-Ink projection, dirty-rect partial/full flushing, retry backoff,
//! and native sleep/status screens.

use super::DisplayState;
use crate::app::{RefreshMode, WriterApp, DISPLAY_RETRY_BACKOFFS_MS};
use crate::display::{DisplayBackend, DrawGrayRequest, Waveform};
use crate::kernel::ScreenOrientation;
use crate::render::{plan_dirty_rects, GrayCanvas, TextStyle};
use crate::ui::render_sleep_screen_native;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FlushPerfBreakdown {
    pub project_us: u64,
    pub dirty_us: u64,
    pub extract_us: u64,
    pub draw_us: u64,
    pub blit_us: u64,
    pub ioctl_us: u64,
    pub rects: usize,
    pub pixels: u64,
    pub full_screen: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct FramePerfBreakdown {
    pub total_us: u64,
    pub body_us: u64,
    pub body_calls: u32,
    pub project_us: u64,
    pub dirty_us: u64,
    pub extract_us: u64,
    pub draw_us: u64,
    pub blit_us: u64,
    pub ioctl_us: u64,
    pub rects: usize,
    pub pixels: u64,
    pub full_screen: bool,
    pub mode: RefreshMode,
    pub preserve_inactive: Option<bool>,
}

impl DisplayState {
    /// Projects the logical canvas and submits it (full or dirty-rect
    /// partial) exactly as the single-pane path always has.
    pub(super) fn flush_rendered_to_display<D: DisplayBackend>(
        &mut self,
        fb: &D,
        mode: RefreshMode,
        newly_rendered_prompt_id: Option<u64>,
        orientation: ScreenOrientation,
        now: impl Fn() -> Instant,
    ) -> Option<u64> {
        let perf = crate::sys_util::perf_debug_enabled();
        let t_proj = perf.then(Instant::now);
        self.logical_canvas.project_to_native(
            orientation,
            self.native_w,
            self.native_h,
            &mut self.rendered_native_gray,
        );
        let project_us = t_proj
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);

        let effective_mode = mode.merge(self.pending_retry_mode);
        let full_screen = self.needs_full_refresh || effective_mode == RefreshMode::ForceFull;
        let mut all_submitted = true;
        let mut dirty_us = 0u64;
        let mut extract_us = 0u64;
        let mut draw_us = 0u64;
        let mut blit_us = 0u64;
        let mut ioctl_us = 0u64;
        let mut rect_count = 0usize;
        let mut pixels_sum = 0u64;

        if full_screen {
            let Ok(native_w) = u16::try_from(self.native_w) else {
                eprintln!("[display] Native width {} exceeds u16::MAX", self.native_w);
                return None;
            };
            let Ok(native_h) = u16::try_from(self.native_h) else {
                eprintln!("[display] Native height {} exceeds u16::MAX", self.native_h);
                return None;
            };
            let t_draw = perf.then(Instant::now);
            let d = &self.rendered_native_gray;
            let req = DrawGrayRequest::full_screen(d, native_w, native_h, Waveform::Gc16, true);
            let draw_res = fb.draw_gray(req);
            if let Some(t) = t_draw {
                draw_us = crate::sys_util::duration_us(t.elapsed());
                if let Some(stats) = fb.last_draw_stats() {
                    blit_us = stats.blit_us;
                    ioctl_us = stats.ioctl_us;
                }
                rect_count = 1;
                pixels_sum = (self.native_w as u64).saturating_mul(self.native_h as u64);
            }
            match draw_res {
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
            let t_dirty = perf.then(Instant::now);
            let rects = plan_dirty_rects(
                &self.submitted_native_gray,
                &self.rendered_native_gray,
                self.native_w,
                self.native_h,
            );
            if let Some(t) = t_dirty {
                dirty_us = crate::sys_util::duration_us(t.elapsed());
            }
            let waveform = match effective_mode {
                RefreshMode::FastDu => Waveform::Du,
                _ => Waveform::Gc16, // non-flashing GC16 for sharp text & menus
            };
            for r in rects {
                let t_ex = perf.then(Instant::now);
                let slice = r.extract_pixels(&self.rendered_native_gray, self.native_w);
                if let Some(t) = t_ex {
                    extract_us =
                        extract_us.saturating_add(crate::sys_util::duration_us(t.elapsed()));
                }
                let t_draw = perf.then(Instant::now);
                let draw_res = fb.draw_gray(DrawGrayRequest::region(
                    &slice,
                    (r.x, r.y, r.w, r.h),
                    waveform,
                    false,
                ));
                if let Some(t) = t_draw {
                    draw_us = draw_us.saturating_add(crate::sys_util::duration_us(t.elapsed()));
                    if let Some(stats) = fb.last_draw_stats() {
                        blit_us = blit_us.saturating_add(stats.blit_us);
                        ioctl_us = ioctl_us.saturating_add(stats.ioctl_us);
                    }
                    rect_count = rect_count.saturating_add(1);
                    pixels_sum = pixels_sum.saturating_add(u64::from(r.w) * u64::from(r.h));
                }
                match draw_res {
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

        if perf {
            self.last_flush_perf = Some(FlushPerfBreakdown {
                project_us,
                dirty_us,
                extract_us,
                draw_us,
                blit_us,
                ioctl_us,
                rects: rect_count,
                pixels: pixels_sum,
                full_screen,
            });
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
                return Some(prompt_id);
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
                self.display_retry_at = Some(now() + Duration::from_millis(delay_ms));
            } else {
                self.display_retry_at = None;
            }
        }
        None
    }
}

impl WriterApp {
    /// Projects via [`DisplayState`] and notifies the Bluetooth pairing
    /// sink once a newly rendered prompt has been submitted.
    pub(super) fn flush_rendered_to_display<D: DisplayBackend>(
        &mut self,
        fb: &D,
        mode: RefreshMode,
        newly_rendered_prompt_id: Option<u64>,
    ) {
        let orientation = self.config().orientation;
        // Same clock as `WriterApp::now` (frozen base included),
        // captured by value so the retry deadline is taken at the
        // failure branch exactly as before.
        let sim_time_offset = self.sim_time_offset;
        let sim_frozen_base = self.sim_frozen_base;
        if let Some(prompt_id) = self.display.flush_rendered_to_display(
            fb,
            mode,
            newly_rendered_prompt_id,
            orientation,
            || match sim_frozen_base {
                Some(base) => base + sim_time_offset,
                None => Instant::now() + sim_time_offset,
            },
        ) {
            self.bt.notify_pairing_prompt_rendered(prompt_id);
        }
    }

    pub fn render_sleep_screen(&mut self) -> Vec<u8> {
        let (native_w, native_h) = self.display.native_size();
        render_sleep_screen_native(native_w, native_h, &mut self.fonts)
    }

    pub fn render_status_screen(&mut self, message: &str) -> Vec<u8> {
        let (native_w, native_h) = self.display.native_size();
        let (lw, lh) = self.config().orientation.logical_size(native_w, native_h);
        let mut canvas = GrayCanvas::new(lw, lh);
        canvas.clear(0xFF);

        let font_family = self.config().font_family;
        let font_weight = self.config().font_weight;
        if !message.is_empty() && lw > 0 && lh > 0 {
            let lines: Vec<&str> = message.split('\n').collect();
            let target_size = 72.0f32;
            let max_line_width = lines
                .iter()
                .map(|line| {
                    self.fonts
                        .measure_text(line, font_family, target_size, font_weight)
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
                let width = self
                    .fonts
                    .measure_text(line, font_family, font_size, font_weight);
                self.fonts.draw_text(
                    &mut canvas,
                    line,
                    (lw as f32 - width) * 0.5,
                    start_y + index as f32 * line_step,
                    TextStyle::new(font_family, font_size, font_weight, 0x00),
                    None,
                );
            }
        }

        let mut native = vec![0xFFu8; native_w * native_h];
        canvas.project_to_native(self.config().orientation, native_w, native_h, &mut native);
        native
    }
}
