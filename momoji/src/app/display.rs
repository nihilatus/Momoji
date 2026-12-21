use super::{PaneDrawStamp, PaneId, PaneState, RefreshMode, WriterApp, DISPLAY_RETRY_BACKOFFS_MS};
use crate::bluetooth::PairingPrompt;
use crate::config::{ScreenOrientation, WriterFontFamily};
use crate::display::{DisplayBackend, Waveform};
use crate::ime::{ImePhase, ImeRenderState, KkcCandidate};
use crate::render::{plan_dirty_rects, GrayCanvas, RectF};
use crate::ui::writer_view::{
    compute_candidate_bar_layout, render_candidate_bar, render_status_bar,
    render_writer_body_cached, WriterBodyInput, WriterFrameInput, WriterTypography,
};
use crate::ui::{
    compute_outline_geometry, compute_split_geometry, render_outline_panel, render_overlay_menu,
    render_pairing_dialog, render_recovery_dialog, render_sleep_screen_native,
    render_split_title_bar, render_writer_screen_cached, SplitGeometry, WriterRenderModel,
    SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};
use crate::writer::compute_page_numbers;
use std::time::{Duration, Instant};

/// Owned snapshot of the fields a [`WriterRenderModel`] needs from one
/// pane/document, so the model can borrow this snapshot without holding
/// a borrow on `WriterApp` while the canvas/fonts are mutated.
struct PaneRenderSnapshot {
    file_name: String,
    notice_owned: Option<String>,
    doc_dirty: bool,
    committed_char_count: usize,
    committed_genko_cells: usize,
}

/// Body rect of a split pane: the pane rect minus its top title bar.
/// The renderer must neither draw under the title bar nor count the
/// title strip as text rows.
fn split_body_rect(pane_rect: RectF) -> RectF {
    RectF::new(
        pane_rect.left,
        pane_rect.top + SPLIT_TITLE_HEIGHT,
        pane_rect.right,
        pane_rect.bottom,
    )
}

/// Display-side state: logical/native frame buffers, refresh-retry
/// bookkeeping, the rendered pairing-prompt latch, and split-render
/// incremental tracking (geometry/font-key/config-epoch/overlay).
#[derive(Debug, Clone, Copy, Default)]
struct FlushPerfBreakdown {
    project_us: u64,
    dirty_us: u64,
    extract_us: u64,
    draw_us: u64,
    blit_us: u64,
    ioctl_us: u64,
    rects: usize,
    pixels: u64,
    full_screen: bool,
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

pub(super) struct DisplayState {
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
}

impl DisplayState {
    pub(super) fn new(lw: usize, lh: usize, native_w: usize, native_h: usize) -> Self {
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
        }
    }

    /// Clears split-preservation tracking so re-entering split (or any
    /// preserved split pixels after sleep/wake-style invalidation)
    /// redraws every pane fully on the next frame.
    pub(super) fn invalidate_split_cache(&mut self, panes: &mut [PaneState; 2]) {
        self.split_last_geometry = None;
        self.split_last_font_key = None;
        self.split_overlay_was_active = false;
        for pane in panes.iter_mut() {
            pane.last_drawn_stamp = None;
        }
    }

    pub(super) fn invalidate_display_state(&mut self, panes: &mut [PaneState; 2]) {
        self.needs_full_refresh = true;
        self.pending_retry_mode = RefreshMode::None;
        self.display_retry_at = None;
        self.display_retry_attempts = 0;
        // Any preserved split pixels are void after sleep/wake-style
        // invalidation; force both panes to redraw on the next frame.
        self.invalidate_split_cache(panes);
    }

    pub(super) fn bump_config_epoch(&mut self) {
        self.split_config_epoch = self.split_config_epoch.wrapping_add(1);
    }

    pub(super) fn reset_pairing_modal_state(&mut self) {
        self.last_rendered_pairing_prompt_id = None;
    }

    pub(super) fn has_pending_retry(&self) -> bool {
        self.display_retry_at.is_some()
    }

    /// Returns the pending retry mode once its backoff deadline has
    /// passed (clearing the deadline), or `None` when no retry is due.
    pub(super) fn poll_due_retry(&mut self, now: Instant) -> Option<RefreshMode> {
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
    pub(super) fn force_display_retry_due(&mut self, now: Instant) {
        self.display_retry_at = Some(now.checked_sub(Duration::from_millis(1)).unwrap_or(now));
    }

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
            let draw_res = fb.draw_gray(
                &self.rendered_native_gray,
                native_w,
                native_h,
                0,
                0,
                Waveform::Gc16,
                true, // flashing full refresh
            );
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
                let draw_res = fb.draw_gray(&slice, r.w, r.h, r.x, r.y, waveform, false);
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
    /// Clears split-preservation tracking so re-entering split (or any
    /// preserved split pixels after sleep/wake-style invalidation)
    /// redraws every pane fully on the next frame.
    pub(super) fn invalidate_split_cache(&mut self) {
        self.display
            .invalidate_split_cache(&mut self.workspace.panes);
    }

    pub fn invalidate_display_state(&mut self) {
        self.display
            .invalidate_display_state(&mut self.workspace.panes);
    }

    pub fn needs_full_refresh(&self) -> bool {
        self.display.needs_full_refresh
    }

    pub fn pending_retry_mode(&self) -> RefreshMode {
        self.display.pending_retry_mode
    }

    pub fn has_display_retry_scheduled(&self) -> bool {
        self.display.display_retry_at.is_some()
    }

    pub fn display_retry_attempts(&self) -> usize {
        self.display.display_retry_attempts
    }

    pub fn submitted_native_gray(&self) -> &[u8] {
        &self.display.submitted_native_gray
    }

    pub fn rendered_native_gray(&self) -> &[u8] {
        &self.display.rendered_native_gray
    }

    pub fn last_rendered_pairing_prompt_id(&self) -> Option<u64> {
        self.display.last_rendered_pairing_prompt_id
    }

    pub fn reset_pairing_modal_state(&mut self) {
        self.display.reset_pairing_modal_state();
    }

    /// Test-only: makes the pending display retry due immediately.
    #[cfg(test)]
    pub(super) fn force_display_retry_due(&mut self) {
        let now = self.now();
        self.display.force_display_retry_due(now);
    }

    pub fn native_size(&self) -> (usize, usize) {
        (self.display.native_w, self.display.native_h)
    }

    /// Projects via [`DisplayState`] and notifies the Bluetooth pairing
    /// sink once a newly rendered prompt has been submitted.
    fn flush_rendered_to_display<D: DisplayBackend>(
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

    fn owned_status_notice(&self) -> Option<String> {
        self.status_notice
            .as_ref()
            .map(|(s, _)| s.clone())
            .or_else(|| self.save_error_notice().map(str::to_string))
    }

    /// Snapshot core: file name / dirty / metrics come from document
    /// `doc_idx`; the notice is passed explicitly because callers
    /// derive it differently. Cursor, selection and phantom gap are
    /// read by the renderer from the buffer / pane directly, so they
    /// are not part of this snapshot.
    fn snapshot_for_document(
        &self,
        doc_idx: usize,
        notice_owned: Option<String>,
    ) -> PaneRenderSnapshot {
        let doc = &self.workspace.documents[doc_idx];
        let metrics = doc.buffer.text_metrics();
        PaneRenderSnapshot {
            file_name: doc.draft_id.clone(),
            notice_owned,
            doc_dirty: doc.is_dirty(),
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
        }
    }

    /// Snapshot for the single-pane / global status-bar model of the
    /// document at `doc_idx`, carrying the current status notice.
    fn pane_render_snapshot(&self, doc_idx: usize) -> PaneRenderSnapshot {
        self.snapshot_for_document(doc_idx, self.owned_status_notice())
    }

    fn build_writer_render_model<'a>(
        &self,
        snapshot: &'a PaneRenderSnapshot,
        candidates: &'a [KkcCandidate],
        selected_candidate_index: usize,
        show_candidate_bar: bool,
    ) -> WriterRenderModel<'a> {
        WriterRenderModel {
            file_name: &snapshot.file_name,
            doc_dirty: snapshot.doc_dirty,
            committed_char_count: snapshot.committed_char_count,
            committed_genko_cells: snapshot.committed_genko_cells,
            ime_mode_badge: self.config().ime.mode_badge(),
            draft_focus_mode: self.config().draft_focus_mode,
            battery_pct: self.device_state().battery_pct,
            is_charging: self.device_state().is_charging,
            bt_keyboard_connected: self.active_keyboard_name().is_some(),
            status_notice: snapshot.notice_owned.as_deref(),
            show_candidate_bar,
            candidates,
            selected_candidate_index,
        }
    }

    /// Single global status bar (for `pane_id`) + candidate bar, shared
    /// by split and outline rendering.
    fn render_global_status_and_candidate_bar(
        &mut self,
        pane_id: PaneId,
        lw: usize,
        lh: usize,
        show_candidate: bool,
        ime_state: &ImeRenderState,
    ) {
        let doc_idx = self
            .workspace
            .document_index(self.pane(pane_id).document_id)
            .expect("pane document must be open");
        let snapshot = self.pane_render_snapshot(doc_idx);
        let global_model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            show_candidate,
        );
        let direction = self.config().direction;
        render_status_bar(
            &mut self.display.logical_canvas,
            &mut self.fonts,
            &self.workspace.panes[pane_id.index()].viewport,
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
                render_candidate_bar(&mut self.display.logical_canvas, &mut self.fonts, &layout);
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
    /// be forgotten on one path.
    fn render_overlays_and_flush<D: DisplayBackend>(
        &mut self,
        fb: &D,
        mode: RefreshMode,
        active_pairing_prompt: Option<&PairingPrompt>,
    ) {
        if self.menu.open {
            let menu_state = self.build_menu_state();
            render_overlay_menu(
                &mut self.display.logical_canvas,
                &mut self.fonts,
                &menu_state,
            );
        } else if let Some(candidate) = self.current_recovery().cloned() {
            render_recovery_dialog(
                &mut self.display.logical_canvas,
                &mut self.fonts,
                &candidate,
                self.pending_recoveries.len(),
            );
        }
        if let Some(prompt) = active_pairing_prompt {
            render_pairing_dialog(&mut self.display.logical_canvas, &mut self.fonts, prompt);
        }
        let newly_rendered_prompt_id = active_pairing_prompt
            .map(|p| p.id)
            .filter(|&id| self.display.last_rendered_pairing_prompt_id != Some(id));
        self.flush_rendered_to_display(fb, mode, newly_rendered_prompt_id);
    }

    pub fn take_last_frame_perf(&mut self) -> Option<FramePerfBreakdown> {
        self.display.last_frame_perf.take()
    }

    pub fn render_and_flush<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        if !crate::sys_util::perf_debug_enabled() {
            self.render_and_flush_inner(fb, mode);
            return;
        }
        crate::sys_util::perf_reset_body_render();
        self.display.last_flush_perf = None;
        self.display.last_preserve_inactive = None;
        let t0 = Instant::now();
        self.render_and_flush_inner(fb, mode);
        let total_us = crate::sys_util::duration_us(t0.elapsed());
        let (body_us, body_calls) = crate::sys_util::perf_take_body_render();
        let flush = self.display.last_flush_perf.take().unwrap_or_default();
        self.display.last_frame_perf = Some(FramePerfBreakdown {
            total_us,
            body_us,
            body_calls,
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
            preserve_inactive: self.display.last_preserve_inactive.take(),
        });
    }

    fn render_and_flush_inner<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        if self.workspace.is_split() {
            self.render_and_flush_split(fb, mode);
            return;
        }
        if self.workspace.is_outline_open() {
            self.render_and_flush_outline(fb, mode);
            return;
        }
        // Single-pane path (Phase 3 behaviour, unchanged): invalidate any
        // split-preservation tracking so re-enabling split redraws fully.
        self.invalidate_split_cache();
        let (lw, lh) = self
            .config()
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        self.display.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();
        let active_pane_idx = self.workspace.active_pane.index();
        let active_doc_id = self.workspace.panes[active_pane_idx].document_id;
        let active_doc_idx = self
            .workspace
            .document_index(active_doc_id)
            .expect("active pane document must be open");
        let snapshot = self.pane_render_snapshot(active_doc_idx);
        let model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            !self.menu.open
                && !self.has_pending_recovery()
                && active_pairing_prompt.is_none()
                && ime_state.show_candidate_bar(),
        );

        let phantom_owned = self.workspace.panes[active_pane_idx].phantom_gap.clone();
        let input = WriterFrameInput {
            typography: WriterTypography {
                direction: self.config().direction,
                family: self.config().font_family,
                font_size_px: self.config().font_size_px as f32,
                weight_level: self.config().font_weight,
            },
            model: &model,
            buf: &self.workspace.documents[active_doc_idx].buffer,
            ime: &ime_state,
            phantom_gap: phantom_owned.as_ref(),
            diff: None,
        };
        self.last_candidate_bar = render_writer_screen_cached(
            &mut self.display.logical_canvas,
            &mut self.fonts,
            &mut self.workspace.panes[active_pane_idx].viewport,
            &mut self.workspace.panes[active_pane_idx].layout_cache,
            &input,
        );

        self.render_overlays_and_flush(fb, mode, active_pairing_prompt.as_ref());
    }

    /// Current draw stamp for a pane (see [`PaneDrawStamp`]): everything
    /// that determines its split body pixels right now.
    fn pane_draw_stamp(&self, pane_id: PaneId, body_rect: RectF) -> Option<PaneDrawStamp> {
        let pane = self.pane(pane_id);
        let doc = self.document(pane.document_id)?;
        let is_active = pane_id == self.workspace.active_pane;
        let has_ime_or_phantom =
            pane.phantom_gap.is_some() || (is_active && self.ime.render_state().is_composing());
        Some(PaneDrawStamp {
            document_id: pane.document_id,
            doc_generation: doc.buffer.doc_generation(),
            edit_version: doc.buffer.edit_version(),
            cursor: pane.cursor,
            selection_anchor: pane.selection_anchor,
            manual_start_unit: pane.viewport.manual_start_unit,
            displayed_start_unit: pane.viewport.last_displayed_start_unit,
            is_active,
            has_ime_or_phantom,
            body_rect,
            // Phase 4C: the other pane's edits change the cache key, which
            // stamps this pane stale and forces its diff marks to redraw.
            diff_enabled: self.is_split_diff_active(),
            diff_key: self
                .workspace
                .split_diff_state()
                .and_then(|state| state.cache.key),
        })
    }

    /// Renders one split pane's body (the pane rect below its title bar)
    /// directly into the logical canvas, clipped to the body rect so it
    /// keeps the single-mode 48px bottom margin and can never paint
    /// over the divider, title bars, or the other pane. The global
    /// status bar is drawn once by the caller. On completion the pane's
    /// draw stamp is refreshed to reflect exactly what was drawn.
    fn render_split_pane(&mut self, pane_id: PaneId, pane_rect: RectF) {
        let body_rect = split_body_rect(pane_rect);
        self.render_pane_into_body(pane_id, body_rect, true);
    }

    /// Renders one pane's body into exactly `body_rect` of the logical
    /// canvas. Split rendering passes `update_stamp = true`; outline
    /// rendering leaves draw stamps untouched.
    fn render_pane_into_body(&mut self, pane_id: PaneId, body_rect: RectF, update_stamp: bool) {
        let pane_idx = pane_id.index();
        let doc_id = self.workspace.panes[pane_idx].document_id;
        let Some(doc_idx) = self.workspace.document_index(doc_id) else {
            return;
        };
        let is_active = pane_id == self.workspace.active_pane;
        let active_doc_id = self.active_document_id();
        let pane_cursor = self.workspace.panes[pane_idx].cursor;
        let pane_anchor = self.workspace.panes[pane_idx].selection_anchor;

        // Point an inactive pane's buffer cursor at the pane's own cursor
        // so the cached renderer pages/draws the cursor correctly. For a
        // shared document this temporarily displaces the active pane's
        // buffer cursor, which is restored right after rendering.
        let restore: Option<(usize, Option<usize>)> = if !is_active {
            let buffer = &mut self.workspace.documents[doc_idx].buffer;
            let saved = (buffer.cursor(), buffer.selection_anchor());
            buffer.set_cursor_and_selection(pane_cursor, pane_anchor);
            if doc_id == active_doc_id {
                Some(saved)
            } else {
                None
            }
        } else {
            None
        };

        let phantom_owned = if is_active {
            self.workspace.panes[pane_idx].phantom_gap.clone()
        } else {
            None
        };
        let ime_pane = if is_active {
            self.ime.render_state()
        } else {
            ImeRenderState {
                phase: ImePhase::Idle,
                inline_text: String::new(),
                inline_cursor_byte: 0,
                clause_spans: Vec::new(),
                active_candidates: Vec::new(),
                selected_candidate_index: 0,
            }
        };
        let direction = self.config().direction;
        let font_family = self.config().font_family;
        let font_size_px = self.config().font_size_px as f32;
        let font_weight = self.config().font_weight;
        // Phase 4C: only an active split-diff pane carries a diff context
        // (Secondary = left/baseline, Primary = right/current); every
        // other render passes `None` and is pixel-identical to before.
        let diff_ctx = if self.is_split_diff_active() {
            self.ensure_diff_cache();
            let (from_left, other_doc_id) = if pane_id == PaneId::Secondary {
                (true, self.pane(PaneId::Primary).document_id)
            } else {
                (false, self.pane(PaneId::Secondary).document_id)
            };
            self.workspace
                .document_index(other_doc_id)
                .and_then(|other_idx| {
                    // Field-level borrow of `mode` only, so the mutable
                    // pane borrows in the render call below stay disjoint.
                    match &self.workspace.mode {
                        super::WorkspaceMode::Split { diff: Some(state) } => {
                            Some(crate::ui::DiffRenderContext {
                                hunks: &state.cache.hunks,
                                from_left,
                                other_tree: self.workspace.documents[other_idx]
                                    .buffer
                                    .paragraph_tree(),
                                inline_cache: Some(&state.cache.inline_cache),
                            })
                        }
                        _ => None,
                    }
                })
        } else {
            None
        };
        let input = WriterBodyInput {
            typography: WriterTypography {
                direction,
                family: font_family,
                font_size_px,
                weight_level: font_weight,
            },
            buf: &self.workspace.documents[doc_idx].buffer,
            ime: &ime_pane,
            phantom_gap: phantom_owned.as_ref(),
            diff: diff_ctx,
        };
        render_writer_body_cached(
            &mut self.display.logical_canvas,
            body_rect,
            &mut self.fonts,
            &mut self.workspace.panes[pane_idx].viewport,
            &mut self.workspace.panes[pane_idx].layout_cache,
            &input,
        );

        if let Some((cursor, anchor)) = restore {
            self.workspace.documents[doc_idx]
                .buffer
                .set_cursor_and_selection(cursor, anchor);
        }
        self.workspace.panes[pane_idx].layout_refinement_dirty = false;
        if update_stamp {
            // Record what was actually drawn (post-render viewport
            // state) so the next frame can tell "unchanged" from
            // "edited since".
            if let Some(stamp) = self.pane_draw_stamp(pane_id, body_rect) {
                self.workspace.panes[pane_idx].last_drawn_stamp = Some(stamp);
            }
        }
    }

    /// Phase 4A split-screen rendering. Both panes, the 3px divider, both
    /// title bars and the single global status/candidate bars are composed
    /// fresh onto the cleared logical canvas. The one optimization: when
    /// nothing structural changed and the inactive pane's document did not
    /// change, its body pixels are preserved from the previous frame so
    /// `plan_dirty_rects` skips that half entirely.
    fn render_and_flush_split<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        let (lw, lh) = self
            .config()
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        let geometry = compute_split_geometry(lw, lh, self.config().direction);
        let ime_state = self.ime.render_state();
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();
        let show_candidate = !self.menu.open
            && !self.has_pending_recovery()
            && active_pairing_prompt.is_none()
            && ime_state.show_candidate_bar();
        let overlay_now = self.menu.open
            || active_pairing_prompt.is_some()
            || self.has_pending_recovery()
            || show_candidate;
        let font_key = (
            self.config().font_size_px,
            self.config().font_family,
            self.config().font_weight,
        );
        let active_id = self.workspace.active_pane;
        let inactive_id = active_id.other();

        let inactive_rect = geometry.pane_rect(inactive_id == PaneId::Primary);
        let active_rect = geometry.pane_rect(active_id == PaneId::Primary);
        let inactive_body_rect = split_body_rect(inactive_rect);

        // Synchronize pane cursors BEFORE the preservation decision so the
        // inactive pane's current stamp reflects edits made through the
        // active pane (same-draft dual view). The stored stamp is only
        // refreshed inside `render_split_pane` after a real render, so a
        // mismatch reliably means "this pane must redraw" — covering
        // same-draft typing, focus switches that commit IME or clear a
        // phantom gap, and secondary document changes alike.
        self.workspace.sync_active_pane_from_buffer();
        self.workspace.sync_pane_with_document(inactive_id);
        // Phase 4C: rebuild the diff cache before stamping so an edit in
        // either pane changes both panes' stamps (no stale marks, and
        // the preservation shortcut below cannot skip the update).
        self.ensure_diff_cache();

        let current_inactive_stamp = self.pane_draw_stamp(inactive_id, inactive_body_rect);
        let can_preserve = mode != RefreshMode::ForceFull
            && !self.display.needs_full_refresh
            && self.display.split_last_geometry == Some(geometry)
            && self.display.split_last_font_key == Some(font_key)
            && self.display.split_last_config_epoch == self.display.split_config_epoch
            && !overlay_now
            && !self.display.split_overlay_was_active
            && !self.pane(inactive_id).layout_refinement_dirty
            && current_inactive_stamp.is_some()
            && self.pane(inactive_id).last_drawn_stamp == current_inactive_stamp;

        // In-place path: when the inactive pane can be preserved and
        // the logical canvas size is unchanged, keep its
        // pixels exactly where they are — only whiten the active pane
        // rect and the bottom status strip for repainting. No wholesale
        // clear and no copy-out/copy-back of the inactive half.
        let preserve_inactive = can_preserve
            && self.display.logical_canvas.width == lw
            && self.display.logical_canvas.height == lh;
        self.display.last_preserve_inactive = Some(preserve_inactive);
        if preserve_inactive {
            self.display.logical_canvas.fill_rect(active_rect, 0xFF);
            self.display.logical_canvas.fill_rect(
                RectF::new(0.0, lh as f32 - STATUS_BAR_HEIGHT, lw as f32, lh as f32),
                0xFF,
            );
        } else {
            self.display.logical_canvas.resize_and_clear(lw, lh, 0xFF);
        }

        if !preserve_inactive {
            self.render_split_pane(inactive_id, inactive_rect);
        }
        self.render_split_pane(active_id, active_rect);

        // 3px pure-black divider, then both title bars.
        self.display
            .logical_canvas
            .fill_rect(geometry.divider, 0x00);
        let same_doc =
            self.pane(PaneId::Primary).document_id == self.pane(PaneId::Secondary).document_id;
        for pane_id in PaneId::ALL {
            let rect = geometry.pane_rect(pane_id == PaneId::Primary);
            let doc_id = self.pane(pane_id).document_id;
            let (file_name, dirty, read_only) = {
                let doc = self.document(doc_id).expect("pane document must be open");
                (doc.draft_id.clone(), doc.is_dirty(), doc.is_read_only())
            };
            let (cur_page, total_pages) = {
                let viewport = &self.pane(pane_id).viewport;
                compute_page_numbers(
                    viewport.last_displayed_start_unit,
                    viewport.last_units_per_page,
                    viewport.last_total_units,
                )
            };
            let mut tags = String::new();
            if read_only {
                tags.push_str(" [読専]");
            }
            if self.is_split_diff_active() {
                tags.push_str(" [差分]");
            }
            if same_doc {
                tags.push_str(" [同稿]");
            }
            let label = format!(
                "{}{}{} {}/{}",
                file_name,
                if dirty { "*" } else { "" },
                tags,
                cur_page,
                total_pages
            );
            render_split_title_bar(
                &mut self.display.logical_canvas,
                &mut self.fonts,
                rect,
                pane_id == active_id,
                &label,
            );
        }

        // Single global status bar (active pane) + candidate bar.
        self.render_global_status_and_candidate_bar(active_id, lw, lh, show_candidate, &ime_state);

        self.display.split_last_geometry = Some(geometry);
        self.display.split_last_font_key = Some(font_key);
        self.display.split_last_config_epoch = self.display.split_config_epoch;
        self.display.split_overlay_was_active = overlay_now;

        self.render_overlays_and_flush(fb, mode, active_pairing_prompt.as_ref());
    }

    /// Phase 4B outline rendering: the primary editor pane is drawn
    /// directly into the logical canvas at the outline geometry's
    /// editor rect, beside the outline panel and 2px divider. The
    /// whole frame is composed fresh onto the cleared logical canvas,
    /// so menu/dialog/candidate overlays can never leave ghosts.
    fn render_and_flush_outline<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        self.invalidate_split_cache();
        let (lw, lh) = self
            .config()
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        self.refresh_outline_cache();
        let geometry = compute_outline_geometry(
            lw,
            lh,
            self.workspace.outline_cache.entries.len(),
            self.workspace.outline_cache.page_start,
        );
        self.workspace.outline_cache.page_start = geometry.page_start;

        self.display.logical_canvas.resize_and_clear(lw, lh, 0xFF);
        self.render_pane_into_body(PaneId::Primary, geometry.editor, false);
        self.display
            .logical_canvas
            .fill_rect(geometry.divider, 0x00);
        render_outline_panel(
            &mut self.display.logical_canvas,
            &mut self.fonts,
            &geometry,
            &self.workspace.outline_cache.entries,
            self.workspace.outline_cache.selected,
            self.workspace.outline_focused(),
        );

        // Single global status bar (primary pane) + candidate bar.
        let ime_state = self.ime.render_state();
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();
        let show_candidate = !self.workspace.outline_focused()
            && !self.menu.open
            && !self.has_pending_recovery()
            && active_pairing_prompt.is_none()
            && ime_state.show_candidate_bar();
        self.render_global_status_and_candidate_bar(
            PaneId::Primary,
            lw,
            lh,
            show_candidate,
            &ime_state,
        );
        self.render_overlays_and_flush(fb, mode, active_pairing_prompt.as_ref());
    }

    pub fn render_sleep_screen(&mut self) -> Vec<u8> {
        let orientation = self.config().orientation;
        let direction = self.config().direction;
        let font_family = self.config().font_family;
        let font_weight = self.config().font_weight;
        render_sleep_screen_native(
            self.display.native_w,
            self.display.native_h,
            orientation,
            direction,
            font_family,
            font_weight,
            &mut self.fonts,
        )
    }

    pub fn render_status_screen(&mut self, message: &str) -> Vec<u8> {
        let (lw, lh) = self
            .config()
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        let mut canvas = crate::render::GrayCanvas::new(lw, lh);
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
                    font_family,
                    font_size,
                    font_weight,
                    0x00,
                    None,
                );
            }
        }

        let mut native = vec![0xFFu8; self.display.native_w * self.display.native_h];
        canvas.project_to_native(
            self.config().orientation,
            self.display.native_w,
            self.display.native_h,
            &mut native,
        );
        native
    }
}
