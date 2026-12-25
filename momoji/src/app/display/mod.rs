//! Display state: logical/native frame buffers, refresh-retry bookkeeping,
//! pairing-prompt latch, and split-render incremental tracking.

mod flush;
mod frame_prep;
mod overlays;
mod scene;

pub use flush::FramePerfBreakdown;

use super::{RefreshMode, WriterApp};
use crate::kernel::WriterFontFamily;
use crate::render::GrayCanvas;
use crate::ui::{BodyRenderMetrics, SplitGeometry};
use flush::FlushPerfBreakdown;
use std::time::Instant;

#[cfg(test)]
use std::time::Duration;

pub(in crate::app) struct DisplayState {
    logical_canvas: GrayCanvas,
    submitted_native_gray: Vec<u8>,
    rendered_native_gray: Vec<u8>,
    native_w: usize,
    native_h: usize,
    needs_full_refresh: bool,
    pending_retry_mode: RefreshMode,
    display_retry_at: Option<Instant>,
    display_retry_attempts: usize,
    last_rendered_pairing_prompt_id: Option<u64>,
    split_config_epoch: u64,
    split_last_geometry: Option<SplitGeometry>,
    split_last_font_key: Option<(u16, WriterFontFamily, i8)>,
    split_last_config_epoch: u64,
    split_overlay_was_active: bool,
    last_flush_perf: Option<FlushPerfBreakdown>,
    last_frame_perf: Option<FramePerfBreakdown>,
    last_preserve_inactive: Option<bool>,
    frame_body_metrics: BodyRenderMetrics,
}

impl DisplayState {
    pub(in crate::app) fn new(lw: usize, lh: usize, native_w: usize, native_h: usize) -> Self {
        Self {
            logical_canvas: GrayCanvas::new(lw, lh),
            submitted_native_gray: vec![0xFFu8; native_w * native_h],
            rendered_native_gray: vec![0xFFu8; native_w * native_h],
            native_w,
            native_h,
            needs_full_refresh: true,
            pending_retry_mode: RefreshMode::None,
            display_retry_at: None,
            display_retry_attempts: 0,
            last_rendered_pairing_prompt_id: None,
            split_config_epoch: 0,
            split_last_geometry: None,
            split_last_font_key: None,
            split_last_config_epoch: 0,
            split_overlay_was_active: false,
            last_flush_perf: None,
            last_frame_perf: None,
            last_preserve_inactive: None,
            frame_body_metrics: BodyRenderMetrics::default(),
        }
    }

    pub(super) fn logical_canvas_mut(&mut self) -> &mut GrayCanvas {
        &mut self.logical_canvas
    }

    pub(super) fn canvas_matches_size(&self, lw: usize, lh: usize) -> bool {
        self.logical_canvas.width == lw && self.logical_canvas.height == lh
    }

    pub(super) fn native_size(&self) -> (usize, usize) {
        (self.native_w, self.native_h)
    }

    pub(super) fn needs_full_refresh(&self) -> bool {
        self.needs_full_refresh
    }

    pub(super) fn pending_retry_mode(&self) -> RefreshMode {
        self.pending_retry_mode
    }

    pub(super) fn display_retry_attempts(&self) -> usize {
        self.display_retry_attempts
    }

    pub(super) fn submitted_native_gray(&self) -> &[u8] {
        &self.submitted_native_gray
    }

    pub(super) fn rendered_native_gray(&self) -> &[u8] {
        &self.rendered_native_gray
    }

    pub(super) fn last_rendered_pairing_prompt_id(&self) -> Option<u64> {
        self.last_rendered_pairing_prompt_id
    }

    pub(super) fn reset_body_metrics(&mut self) {
        self.frame_body_metrics = BodyRenderMetrics::default();
    }

    pub(super) fn record_body_metrics(&mut self, metrics: BodyRenderMetrics) {
        self.frame_body_metrics.record_add(metrics);
    }

    pub(super) fn begin_frame_perf(&mut self) {
        self.reset_body_metrics();
        self.last_flush_perf = None;
        self.last_preserve_inactive = None;
    }

    pub(super) fn set_last_preserve_inactive(&mut self, preserve: bool) {
        self.last_preserve_inactive = Some(preserve);
    }

    pub(super) fn finish_frame_perf(&mut self, total_us: u64, mode: RefreshMode) {
        let body_metrics = std::mem::take(&mut self.frame_body_metrics);
        let flush = self.last_flush_perf.take().unwrap_or_default();
        self.last_frame_perf = Some(FramePerfBreakdown {
            total_us,
            body_us: body_metrics.elapsed_us,
            body_calls: body_metrics.calls,
            project_us: flush.project_us,
            dirty_us: flush.dirty_us,
            extract_us: flush.extract_us,
            draw_us: flush.draw_us,
            blit_us: flush.blit_us,
            ioctl_us: flush.ioctl_us,
            rects: flush.rects,
            pixels: flush.pixels,
            full_screen: flush.full_screen,
            mode,
            preserve_inactive: self.last_preserve_inactive.take(),
        });
    }

    pub(super) fn take_last_frame_perf(&mut self) -> Option<FramePerfBreakdown> {
        self.last_frame_perf.take()
    }

    pub(super) fn can_preserve_split_frame(
        &self,
        geometry: SplitGeometry,
        font_key: (u16, WriterFontFamily, i8),
        overlay_now: bool,
    ) -> bool {
        !self.needs_full_refresh
            && self.split_last_geometry == Some(geometry)
            && self.split_last_font_key == Some(font_key)
            && self.split_last_config_epoch == self.split_config_epoch
            && !overlay_now
            && !self.split_overlay_was_active
    }

    pub(super) fn record_split_frame(
        &mut self,
        geometry: SplitGeometry,
        font_key: (u16, WriterFontFamily, i8),
        overlay_now: bool,
    ) {
        self.split_last_geometry = Some(geometry);
        self.split_last_font_key = Some(font_key);
        self.split_last_config_epoch = self.split_config_epoch;
        self.split_overlay_was_active = overlay_now;
    }

    /// Clears split-preservation tracking so re-entering split (or any
    /// preserved split pixels after sleep/wake-style invalidation)
    /// redraws every pane fully on the next frame.
    pub(in crate::app) fn invalidate_split_cache(&mut self) {
        self.split_last_geometry = None;
        self.split_last_font_key = None;
        self.split_overlay_was_active = false;
    }

    pub(in crate::app) fn invalidate_display_state(&mut self) {
        self.needs_full_refresh = true;
        self.pending_retry_mode = RefreshMode::None;
        self.display_retry_at = None;
        self.display_retry_attempts = 0;
        // Any preserved split pixels are void after sleep/wake-style
        // invalidation; force both panes to redraw on the next frame.
        self.invalidate_split_cache();
    }

    pub(in crate::app) fn bump_config_epoch(&mut self) {
        self.split_config_epoch = self.split_config_epoch.wrapping_add(1);
    }

    pub(in crate::app) fn reset_pairing_modal_state(&mut self) {
        self.last_rendered_pairing_prompt_id = None;
    }

    pub(in crate::app) fn has_pending_retry(&self) -> bool {
        self.display_retry_at.is_some()
    }

    /// Returns the pending retry mode once its backoff deadline has
    /// passed (clearing the deadline), or `None` when no retry is due.
    pub(in crate::app) fn poll_due_retry(&mut self, now: Instant) -> Option<RefreshMode> {
        if let Some(retry_at) = self.display_retry_at {
            if now >= retry_at {
                self.display_retry_at = None;
                return Some(self.pending_retry_mode);
            }
        }
        None
    }

    /// Test-only: forces the pending display retry to be due at `now`.
    #[cfg(test)]
    pub(in crate::app) fn force_display_retry_due(&mut self, now: Instant) {
        self.display_retry_at = Some(now.checked_sub(Duration::from_millis(1)).unwrap_or(now));
    }
}

impl WriterApp {
    /// Clears split-preservation tracking so re-entering split (or any
    /// preserved split pixels after sleep/wake-style invalidation)
    /// redraws every pane fully on the next frame.
    pub(in crate::app) fn invalidate_split_cache(&mut self) {
        self.display.invalidate_split_cache();
        self.workspace.clear_all_draw_stamps();
    }

    pub fn invalidate_display_state(&mut self) {
        self.display.invalidate_display_state();
        self.workspace.clear_all_draw_stamps();
    }

    pub fn needs_full_refresh(&self) -> bool {
        self.display.needs_full_refresh()
    }

    pub fn pending_retry_mode(&self) -> RefreshMode {
        self.display.pending_retry_mode()
    }

    pub fn has_display_retry_scheduled(&self) -> bool {
        self.display.has_pending_retry()
    }

    pub fn display_retry_attempts(&self) -> usize {
        self.display.display_retry_attempts()
    }

    pub fn submitted_native_gray(&self) -> &[u8] {
        self.display.submitted_native_gray()
    }

    pub fn rendered_native_gray(&self) -> &[u8] {
        self.display.rendered_native_gray()
    }

    pub fn last_rendered_pairing_prompt_id(&self) -> Option<u64> {
        self.display.last_rendered_pairing_prompt_id()
    }

    pub fn reset_pairing_modal_state(&mut self) {
        self.display.reset_pairing_modal_state();
    }

    /// Test-only: makes the pending display retry due immediately.
    #[cfg(test)]
    pub(in crate::app) fn force_display_retry_due(&mut self) {
        let now = self.now();
        self.display.force_display_retry_due(now);
    }

    pub fn native_size(&self) -> (usize, usize) {
        self.display.native_size()
    }

    pub fn take_last_frame_perf(&mut self) -> Option<FramePerfBreakdown> {
        self.display.take_last_frame_perf()
    }
}
