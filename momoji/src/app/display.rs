use super::{PaneDrawStamp, PaneId, PaneState, RefreshMode, WriterApp, DISPLAY_RETRY_BACKOFFS_MS};
use crate::bluetooth::PairingPrompt;
use crate::config::{ScreenOrientation, WriterFontFamily};
use crate::display::{DisplayBackend, Waveform};
use crate::ime::{ImePhase, ImeRenderState, KkcCandidate};
use crate::render::{plan_dirty_rects, GrayCanvas, RectF};
use crate::ui::writer_view::{
    compute_candidate_bar_layout, render_candidate_bar, render_status_bar,
};
use crate::ui::{
    compute_outline_geometry, compute_split_geometry, render_outline_panel, render_overlay_menu,
    render_pairing_dialog, render_recovery_dialog, render_sleep_screen_native,
    render_split_title_bar, render_writer_screen_cached, SplitGeometry, WriterRenderModel,
    SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};
use crate::writer::{compute_page_numbers, PhantomDeletionGap};
use std::time::{Duration, Instant};

/// Owned snapshot of the fields a [`WriterRenderModel`] needs from one
/// pane/document, so the model can borrow this snapshot without holding
/// a borrow on `WriterApp` while the canvas/fonts are mutated.
struct PaneRenderSnapshot {
    file_name: String,
    notice_owned: Option<String>,
    phantom_owned: Option<PhantomDeletionGap>,
    cursor_byte: usize,
    selection_start_byte: Option<usize>,
    selection_end_byte: Option<usize>,
    doc_dirty: bool,
    committed_char_count: usize,
    committed_genko_cells: usize,
}

/// Body rect of a split pane: the pane rect minus its top title bar
/// (review P0-3 — the renderer must neither draw under the title bar nor
/// count the title strip as text rows).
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
/// incremental tracking (geometry/font-key/config-epoch/overlay plus
/// the reused scratch canvas).
pub(super) struct DisplayState {
    pub(super) logical_canvas: GrayCanvas,
    pub(super) submitted_native_gray: Vec<u8>,
    pub(super) rendered_native_gray: Vec<u8>,
    pub(super) native_w: usize,
    pub(super) native_h: usize,
    pub(super) needs_full_refresh: bool,
    pub(super) pending_retry_mode: RefreshMode,
    pub(super) display_retry_at: Option<Instant>,
    pub(super) display_retry_attempts: usize,
    pub(super) last_rendered_pairing_prompt_id: Option<u64>,
    pub(super) split_config_epoch: u64,
    pub(super) split_last_geometry: Option<SplitGeometry>,
    pub(super) split_last_font_key: Option<(u16, WriterFontFamily, i8)>,
    pub(super) split_last_config_epoch: u64,
    pub(super) split_overlay_was_active: bool,
    /// Reused scratch canvas for split-pane rendering (review P0-3: the
    /// per-keystroke ~1.5 MB allocation is gone).
    pub(super) split_scratch_canvas: GrayCanvas,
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
            split_scratch_canvas: GrayCanvas::new(0, 0),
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
        self.logical_canvas.project_to_native(
            orientation,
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
                return None;
            };
            let Ok(native_h) = u16::try_from(self.native_h) else {
                eprintln!("[display] Native height {} exceeds u16::MAX", self.native_h);
                return None;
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
        let orientation = self.config.orientation;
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
    /// `doc_idx`; cursor, selection, phantom gap and notice are passed
    /// explicitly because split-pane scratch rendering derives them
    /// from the pane (not the shared buffer, and with no notice).
    fn snapshot_for_document(
        &self,
        doc_idx: usize,
        cursor_byte: usize,
        selection_range: Option<(usize, usize)>,
        phantom_owned: Option<PhantomDeletionGap>,
        notice_owned: Option<String>,
    ) -> PaneRenderSnapshot {
        let doc = &self.workspace.documents[doc_idx];
        let metrics = doc.buffer.text_metrics();
        let (selection_start_byte, selection_end_byte) =
            selection_range.map_or((None, None), |(s, e)| (Some(s), Some(e)));
        PaneRenderSnapshot {
            file_name: doc.draft_id.clone(),
            notice_owned,
            phantom_owned,
            cursor_byte,
            selection_start_byte,
            selection_end_byte,
            doc_dirty: doc.dirty,
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
        }
    }

    /// Snapshot for the single-pane / global status-bar model of
    /// `pane_id`'s document: buffer cursor/selection, that pane's
    /// phantom gap and the current status notice. `doc_idx` is the
    /// caller's resolved index of the pane's document.
    fn pane_render_snapshot(&self, pane_id: PaneId, doc_idx: usize) -> PaneRenderSnapshot {
        let doc = &self.workspace.documents[doc_idx];
        self.snapshot_for_document(
            doc_idx,
            doc.buffer.cursor(),
            doc.buffer.selection_range(),
            self.workspace.panes[pane_id.index()].phantom_gap.clone(),
            self.owned_status_notice(),
        )
    }

    fn build_writer_render_model<'a>(
        &self,
        snapshot: &'a PaneRenderSnapshot,
        candidates: &'a [KkcCandidate],
        selected_candidate_index: usize,
        show_candidate_bar: bool,
    ) -> WriterRenderModel<'a> {
        WriterRenderModel {
            // The cached renderer reads visible paragraphs via slice_cow on
            // the buffer; the legacy fallback overrides `content` itself.
            content: "",
            cursor_byte: snapshot.cursor_byte,
            clause_spans: &[],
            selection_start_byte: snapshot.selection_start_byte,
            selection_end_byte: snapshot.selection_end_byte,
            file_name: &snapshot.file_name,
            doc_dirty: snapshot.doc_dirty,
            committed_char_count: snapshot.committed_char_count,
            committed_genko_cells: snapshot.committed_genko_cells,
            ime_mode_badge: self.config.ime.mode_badge(),
            draft_focus_mode: self.config.draft_focus_mode,
            battery_pct: self.device_state.battery_pct,
            is_charging: self.device_state.is_charging,
            bt_keyboard_connected: self.active_keyboard_name.is_some(),
            status_notice: snapshot.notice_owned.as_deref(),
            phantom_gap: snapshot.phantom_owned.as_ref(),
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
            .document_index(self.pane(pane_id).document_id)
            .expect("pane document must be open");
        let snapshot = self.pane_render_snapshot(pane_id, doc_idx);
        let global_model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            show_candidate,
        );
        render_status_bar(
            &mut self.display.logical_canvas,
            &mut self.fonts,
            &self.workspace.panes[pane_id.index()].viewport,
            self.config.direction,
            &global_model,
        );
        if show_candidate && !ime_state.active_candidates.is_empty() {
            let layout = compute_candidate_bar_layout(
                lw,
                lh,
                &ime_state.active_candidates,
                ime_state.selected_candidate_index,
                self.config.font_size_px as f32,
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

    pub fn render_and_flush<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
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
            .config
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        self.display.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let active_pairing_prompt = self.bt.active_pairing_prompt().cloned();
        let active_pane_idx = self.workspace.active_pane.index();
        let active_doc_id = self.workspace.panes[active_pane_idx].document_id;
        let active_doc_idx = self
            .document_index(active_doc_id)
            .expect("active pane document must be open");
        let snapshot = self.pane_render_snapshot(self.workspace.active_pane, active_doc_idx);
        let model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            !self.menu.open
                && !self.has_pending_recovery()
                && active_pairing_prompt.is_none()
                && ime_state.show_candidate_bar(),
        );

        self.last_candidate_bar = render_writer_screen_cached(
            &mut self.display.logical_canvas,
            &mut self.fonts,
            &mut self.workspace.panes[active_pane_idx].viewport,
            self.config.direction,
            self.config.font_family,
            self.config.font_size_px as f32,
            self.config.font_weight,
            &model,
            &self.workspace.documents[active_doc_idx].buffer,
            &ime_state,
            snapshot.phantom_owned.as_ref(),
            &mut self.workspace.panes[active_pane_idx].layout_cache,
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
    /// into the reused scratch canvas — sized to the body plus one
    /// status-bar strip that is discarded on blit, so the pane body keeps
    /// the single-mode 48px bottom margin — then blits it into the
    /// logical canvas at the body origin. The discarded strip contained
    /// the scratch canvas's own status bar; the global status bar is
    /// drawn once by the caller. On completion the pane's draw stamp is
    /// refreshed to reflect exactly what was drawn.
    fn render_split_pane(&mut self, pane_id: PaneId, pane_rect: RectF) {
        let body_rect = split_body_rect(pane_rect);
        self.render_pane_into_body(pane_id, body_rect, true);
    }

    /// Renders one pane's body into exactly `body_rect` via the reused
    /// scratch canvas (Phase 4A mechanism), blitting the top rows and
    /// discarding the scratch status strip. Split rendering passes
    /// `update_stamp = true`; outline rendering leaves draw stamps
    /// untouched.
    fn render_pane_into_body(&mut self, pane_id: PaneId, body_rect: RectF, update_stamp: bool) {
        let pane_idx = pane_id.index();
        let doc_id = self.workspace.panes[pane_idx].document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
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

        let selection_range = match pane_anchor {
            Some(anchor) if anchor != pane_cursor => {
                Some((anchor.min(pane_cursor), anchor.max(pane_cursor)))
            }
            _ => None,
        };
        let phantom_owned = if is_active {
            self.workspace.panes[pane_idx].phantom_gap.clone()
        } else {
            None
        };
        let snapshot =
            self.snapshot_for_document(doc_idx, pane_cursor, selection_range, phantom_owned, None);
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
        let body_w = body_rect.width() as usize;
        let body_h = (body_rect.bottom - body_rect.top) as usize;
        self.display.split_scratch_canvas.resize_and_clear(
            body_w,
            body_h + STATUS_BAR_HEIGHT as usize,
            0xFF,
        );
        let model = self.build_writer_render_model(&snapshot, &[], 0, false);
        let direction = self.config.direction;
        let font_family = self.config.font_family;
        let font_size_px = self.config.font_size_px as f32;
        let font_weight = self.config.font_weight;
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
            self.document_index(other_doc_id).and_then(|other_idx| {
                // Field-level borrow of `mode` only, so the mutable
                // pane borrows in the render call below stay disjoint.
                match &self.workspace.mode {
                    super::WorkspaceMode::Split { diff: Some(state) } => {
                        Some(crate::ui::DiffRenderContext {
                            hunks: &state.cache.hunks,
                            from_left,
                            other_tree: self.workspace.documents[other_idx].buffer.paragraph_tree(),
                        })
                    }
                    _ => None,
                }
            })
        } else {
            None
        };
        crate::ui::render_writer_screen_cached_with_diff(
            &mut self.display.split_scratch_canvas,
            &mut self.fonts,
            &mut self.workspace.panes[pane_idx].viewport,
            direction,
            font_family,
            font_size_px,
            font_weight,
            &model,
            &self.workspace.documents[doc_idx].buffer,
            &ime_pane,
            snapshot.phantom_owned.as_ref(),
            &mut self.workspace.panes[pane_idx].layout_cache,
            diff_ctx,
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

        // Blit the top `body_h` rows (the scratch status strip below them
        // is discarded) into the logical canvas at the body origin.
        let dst_x = body_rect.left as usize;
        let dst_y = body_rect.top as usize;
        let canvas_w = self.display.logical_canvas.width;
        for row in 0..body_h {
            let src_start = row * body_w;
            let dst_start = (dst_y + row) * canvas_w + dst_x;
            self.display.logical_canvas.pixels[dst_start..dst_start + body_w].copy_from_slice(
                &self.display.split_scratch_canvas.pixels[src_start..src_start + body_w],
            );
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
            .config
            .orientation
            .logical_size(self.display.native_w, self.display.native_h);
        let geometry = compute_split_geometry(lw, lh, self.config.direction);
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
            self.config.font_size_px,
            self.config.font_family,
            self.config.font_weight,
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
        // mismatch reliably means "this pane must redraw" (review P0-1) —
        // covering same-draft typing, focus switches that commit IME or
        // clear a phantom gap, and secondary document changes alike.
        self.sync_active_pane_from_buffer();
        self.sync_pane_with_document(inactive_id);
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

        // In-place path (review P0-3): when the inactive pane can be
        // preserved and the logical canvas size is unchanged, keep its
        // pixels exactly where they are — only whiten the active pane
        // rect and the bottom status strip for repainting. No wholesale
        // clear and no copy-out/copy-back of the inactive half.
        let preserve_inactive = can_preserve
            && self.display.logical_canvas.width == lw
            && self.display.logical_canvas.height == lh;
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
                (doc.draft_id.clone(), doc.dirty, doc.read_only)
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
    /// into the Phase 4A scratch canvas at the outline geometry's
    /// editor rect, beside the outline panel and 2px divider. The
    /// whole frame is composed fresh onto the cleared logical canvas,
    /// so menu/dialog/candidate overlays can never leave ghosts.
    fn render_and_flush_outline<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        self.invalidate_split_cache();
        let (lw, lh) = self
            .config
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
        render_sleep_screen_native(
            self.display.native_w,
            self.display.native_h,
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
            .logical_size(self.display.native_w, self.display.native_h);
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

        let mut native = vec![0xFFu8; self.display.native_w * self.display.native_h];
        canvas.project_to_native(
            self.config.orientation,
            self.display.native_w,
            self.display.native_h,
            &mut native,
        );
        native
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{stop_test_app, test_app, test_app_with_native};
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
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);

        let failed_calls = fb.take_calls();
        assert_eq!(failed_calls.len(), 1);
        assert_eq!(
            failed_calls[0],
            DrawCall {
                x: 0,
                y: 0,
                w: app.display.native_w as u16,
                h: app.display.native_h as u16,
                waveform: Waveform::Gc16,
                is_flashing: true,
            }
        );
        assert!(app.display.needs_full_refresh);
        assert_eq!(app.display.pending_retry_mode, RefreshMode::ForceFull);
        assert!(fb.panel_pixels().iter().all(|&p| p == 0xAA));
        assert_ne!(
            app.display.submitted_native_gray,
            app.display.rendered_native_gray
        );

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert_eq!(recovery_calls[0], failed_calls[0]);
        assert!(!app.display.needs_full_refresh);
        assert_eq!(app.display.pending_retry_mode, RefreshMode::None);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(
            app.display.submitted_native_gray,
            app.display.rendered_native_gray
        );

        stop_test_app(app, root);
    }

    #[test]
    fn sleep_invalidation_and_wake_full_refresh_failure_stays_full_refresh() {
        let (mut app, root) = test_app("sleep_wake_full_failure");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert!(!app.display.needs_full_refresh);

        // Simulate sleep screen written directly to framebuffer and display state invalidated.
        fb.fill_panel(0x55);
        app.invalidate_display_state();
        assert!(app.display.needs_full_refresh);

        fb.push_results([Err(DisplayError::Os(libc::EAGAIN))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let failed_calls = fb.take_calls();
        assert_eq!(failed_calls.len(), 1);
        assert!(failed_calls[0].is_flashing);
        assert_eq!(failed_calls[0].waveform, Waveform::Gc16);
        assert!(app.display.needs_full_refresh);
        assert!(fb.panel_pixels().iter().all(|&p| p == 0x55));

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert_eq!(
            recovery_calls[0],
            DrawCall {
                x: 0,
                y: 0,
                w: app.display.native_w as u16,
                h: app.display.native_h as u16,
                waveform: Waveform::Gc16,
                is_flashing: true,
            }
        );
        assert!(!app.display.needs_full_refresh);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn partial_refresh_second_rect_failure_commits_first_and_retries_only_second() {
        let (mut app, root) = test_app("partial_second_failure");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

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
            r0.extract_pixels(&app.display.submitted_native_gray, app.display.native_w),
            r0.extract_pixels(&app.display.rendered_native_gray, app.display.native_w)
        );
        assert_eq!(
            r0.extract_pixels(&fb.panel_pixels(), app.display.native_w),
            r0.extract_pixels(&app.display.rendered_native_gray, app.display.native_w)
        );
        assert_ne!(
            r1.extract_pixels(&app.display.submitted_native_gray, app.display.native_w),
            r1.extract_pixels(&app.display.rendered_native_gray, app.display.native_w)
        );
        assert_ne!(
            r1.extract_pixels(&fb.panel_pixels(), app.display.native_w),
            r1.extract_pixels(&app.display.rendered_native_gray, app.display.native_w)
        );
        assert_eq!(app.display.pending_retry_mode, RefreshMode::QualityGc16);

        // Even if the next trigger is FastDu, pending QualityGc16 must not be downgraded and r0 is not resent.
        app.render_and_flush(&fb, RefreshMode::FastDu);
        let retry_calls = fb.take_calls();
        assert_eq!(retry_calls, vec![first_calls[1].clone()]);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(
            app.display.submitted_native_gray,
            app.display.rendered_native_gray
        );
        assert_eq!(app.display.pending_retry_mode, RefreshMode::None);

        stop_test_app(app, root);
    }

    #[test]
    fn partial_refresh_first_rect_failure_aborts_second_and_retries_both() {
        let (mut app, root) = test_app("partial_first_failure");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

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
        assert_eq!(app.display.submitted_native_gray, before_panel);

        app.render_and_flush(&fb, RefreshMode::FastDu);
        let retry_calls = fb.take_calls();
        assert_eq!(retry_calls.len(), 2);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(
            app.display.submitted_native_gray,
            app.display.rendered_native_gray
        );
        assert_eq!(app.display.pending_retry_mode, RefreshMode::None);

        stop_test_app(app, root);
    }

    #[test]
    fn auto_retry_via_tick_timers_recovers_without_new_input_and_is_bounded() {
        // Part A: transient failure recovers automatically once retry timer fires.
        let (mut app, root) = test_app("auto_retry_transient");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

        fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(app.display.display_retry_attempts, 1);
        assert!(app.display.display_retry_at.is_some());
        assert_eq!(app.tick_timers(), RefreshMode::None);

        app.display.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let retry_mode = app.tick_timers();
        assert_eq!(retry_mode, RefreshMode::ForceFull);
        assert!(app.display.display_retry_at.is_none());

        app.render_and_flush(&fb, retry_mode);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(app.display.display_retry_attempts, 0);
        assert_eq!(app.tick_timers(), RefreshMode::None);
        stop_test_app(app, root);

        // Part B: persistent failure stops scheduling background retries after 3 attempts,
        // but still recovers when hardware succeeds on a later user event.
        let (mut app, root) = test_app("auto_retry_bounded");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);
        fb.push_results(vec![Err(DisplayError::Os(libc::EIO)); 4]);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(app.display.display_retry_attempts, 1);
        assert!(app.display.display_retry_at.is_some());

        for expected_attempt in 2..=DISPLAY_RETRY_BACKOFFS_MS.len() {
            app.display.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
            let mode = app.tick_timers();
            assert_eq!(mode, RefreshMode::ForceFull);
            app.render_and_flush(&fb, mode);
            assert_eq!(app.display.display_retry_attempts, expected_attempt);
            assert!(app.display.display_retry_at.is_some());
        }

        // Third retry (4th total attempt) exhausts the backoff table.
        app.display.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let final_retry = app.tick_timers();
        assert_eq!(final_retry, RefreshMode::ForceFull);
        app.render_and_flush(&fb, final_retry);
        assert_eq!(
            app.display.display_retry_attempts,
            DISPLAY_RETRY_BACKOFFS_MS.len()
        );
        assert!(app.display.display_retry_at.is_none());
        assert_eq!(app.tick_timers(), RefreshMode::None);
        assert!(app.display.needs_full_refresh);
        assert_eq!(app.display.pending_retry_mode, RefreshMode::ForceFull);

        // Once hardware recovers, even a FastDu event triggers the preserved full refresh.
        fb.take_calls();
        app.render_and_flush(&fb, RefreshMode::FastDu);
        let recovery_calls = fb.take_calls();
        assert_eq!(recovery_calls.len(), 1);
        assert!(recovery_calls[0].is_flashing);
        assert_eq!(recovery_calls[0].waveform, Waveform::Gc16);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(app.display.display_retry_attempts, 0);
        stop_test_app(app, root);
    }

    #[test]
    fn pairing_modal_does_not_ack_rendered_when_display_submit_fails() {
        let (mut app, root) = test_app("pairing_modal_fail_no_ack");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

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
        assert_eq!(app.display.last_rendered_pairing_prompt_id, None);
        assert!(actions.lock().unwrap().is_empty());

        app.display.display_retry_at = Some(Instant::now() - Duration::from_millis(1));
        let retry = app.tick_timers();
        assert_eq!(retry, RefreshMode::QualityGc16);
        app.render_and_flush(&fb, retry);

        assert_eq!(fb.wait_calls(), 1);
        assert_eq!(app.display.last_rendered_pairing_prompt_id, Some(prompt_id));
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[PairingUiAction::Rendered { prompt_id }]
        );
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn split_portrait_render_skip_inactive_and_menu_close_leaves_no_ghost() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::hardware::KoboHardware;
        use crate::ime::WritingDirection;
        use crate::ui::{compute_split_geometry, MenuTouchAction};

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("split_portrait", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        app.drafts
            .save_draft("other.txt", "副原稿の本文です")
            .unwrap();
        app.doc_buffer_mut().insert("主原稿");
        app.mark_doc_dirty();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(app.set_pane_document(crate::app::PaneId::Secondary, "other.txt", false));
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);

        let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
        let panel = fb.panel_pixels();
        // 3px pure-black divider row across the width.
        let divider_y = geometry.divider.center_y() as usize;
        for x in (0..1072).step_by(37) {
            assert_eq!(panel[divider_y * 1072 + x], 0x00, "divider at x={x}");
        }
        // Active primary title: solid black. Inactive secondary title:
        // white interior with a black top border.
        assert_eq!(panel[17 * 1072 + 100], 0x00);
        let secondary_top = geometry.secondary.top as usize;
        assert_eq!(panel[(secondary_top + 17) * 1072 + 100], 0xFF);
        assert_eq!(panel[(secondary_top + 1) * 1072 + 50], 0x00);
        let secondary_bottom = geometry.secondary.bottom as usize;
        let baseline_secondary: Vec<u8> =
            panel[secondary_top * 1072..secondary_bottom * 1072].to_vec();

        // Typing in the primary only: no draw call may intersect the
        // secondary pane, and its panel pixels stay byte-identical.
        let mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        assert_ne!(mode, RefreshMode::None);
        app.render_and_flush(&fb, mode);
        let calls = fb.take_calls();
        for call in &calls {
            let call_top = usize::from(call.y);
            let call_bottom = call_top + usize::from(call.h);
            assert!(
                call_bottom <= secondary_top || call_top >= secondary_bottom,
                "draw call {call:?} intersects inactive secondary pane"
            );
        }
        let panel = fb.panel_pixels();
        assert_eq!(
            panel[secondary_top * 1072..secondary_bottom * 1072],
            baseline_secondary[..],
            "inactive pane pixels must be preserved across primary typing"
        );

        // Menu open then close: the close path ForceFull-repaints both
        // panes, leaving no menu ghost anywhere on the panel.
        app.menu.open = true;
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let mut hw = KoboHardware::detect();
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::CloseMenu, &mut hw),
            RefreshMode::ForceFull
        );
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(
            app.display.submitted_native_gray,
            app.display.rendered_native_gray
        );

        stop_test_app(app, root);
    }

    #[test]
    fn split_landscape_and_vertical_render_primary_placement() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::ime::WritingDirection;
        use crate::ui::compute_split_geometry;

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("split_landscape", config, 1448, 1072);
        let fb = RecordingDisplay::new(1448, 1072, 0xAA);

        // Single mode draws no title bar: top margin stays white.
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert_eq!(fb.panel_pixels()[17 * 1448 + 100], 0xFF);

        // Landscape + horizontal: primary left (black title), secondary right.
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        let panel = fb.panel_pixels();
        let geometry = compute_split_geometry(1448, 1072, WritingDirection::Horizontal);
        let divider_x = geometry.divider.center_x() as usize;
        for y in (0..900).step_by(37) {
            assert_eq!(panel[y * 1448 + divider_x], 0x00, "divider at y={y}");
        }
        assert_eq!(panel[17 * 1448 + 100], 0x00, "primary title black");
        assert_eq!(panel[17 * 1448 + 1300], 0xFF, "secondary title white");

        // Ctrl+L to vertical writing: primary moves to the RIGHT and the
        // mode switch repaints fully (flashing full-screen call present).
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::L, false, true, false,)),
            RefreshMode::ForceFull
        );
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let calls = fb.take_calls();
        assert!(
            calls
                .iter()
                .any(|c| c.is_flashing && usize::from(c.w) == 1448),
            "direction switch must fully repaint: {calls:?}"
        );
        let panel = fb.panel_pixels();
        assert_eq!(panel, app.display.rendered_native_gray);
        let geometry = compute_split_geometry(1448, 1072, WritingDirection::VerticalRl);
        let divider_x = geometry.divider.center_x() as usize;
        for y in (0..900).step_by(37) {
            assert_eq!(panel[y * 1448 + divider_x], 0x00, "divider at y={y}");
        }
        assert_eq!(panel[17 * 1448 + 100], 0xFF, "secondary (left) title white");
        assert_eq!(panel[17 * 1448 + 1300], 0x00, "primary (right) title black");

        stop_test_app(app, root);
    }

    #[test]
    fn split_same_doc_primary_typing_redraws_inactive_pane() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::ime::{HardwareKeyStroke, KeyCode, WritingDirection};
        use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ime: crate::ime::ImePrefs {
                japanese_mode: false,
                ..crate::ime::ImePrefs::default()
            },
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("split_same_doc_redraw", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        app.doc_buffer_mut()
            .set_text("あいうえお\nかきくけこ\nさしすせそ", None, true);
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();

        let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
        let secondary_top = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
        let secondary_bottom = geometry.secondary.bottom as usize;
        let baseline = fb.panel_pixels()[secondary_top * 1072..secondary_bottom * 1072].to_vec();

        // Type at the head of the shared document in the primary pane. The
        // keyboard wrapper pre-syncs the secondary pane's seen version, so
        // only the draw stamp can (and must) force its redraw.
        app.doc_buffer_mut().move_cursor(0, false);
        let mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        assert_eq!(mode, RefreshMode::QualityGc16);
        app.render_and_flush(&fb, mode);

        let calls = fb.take_calls();
        assert!(
            calls.iter().any(|c| {
                let top = usize::from(c.y);
                let bottom = top + usize::from(c.h);
                bottom > secondary_top && top < secondary_bottom
            }),
            "a draw call must update the secondary pane: {calls:?}"
        );
        let panel = fb.panel_pixels();
        assert_ne!(
            panel[secondary_top * 1072..secondary_bottom * 1072],
            baseline[..],
            "secondary pane must show the newly inserted text, not the stale frame"
        );
        assert_eq!(panel, app.display.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn split_focus_switch_leaves_no_phantom_or_ime_ghost() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::ime::{HardwareKeyStroke, KeyCode, WritingDirection};
        use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("split_focus_ghost", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        app.doc_buffer_mut()
            .set_text("あいうえおかきくけこ", None, true);
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);

        // Backspace mid-document in the primary: phantom gap draws the
        // hidden "あ" in place.
        app.doc_buffer_mut().move_cursor("あ".len(), false);
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
            RefreshMode::QualityGc16
        );
        assert!(app.has_phantom_gap());
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();

        let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
        let primary_top = (geometry.primary.top + SPLIT_TITLE_HEIGHT) as usize;
        let primary_bottom = geometry.primary.bottom as usize;
        let with_phantom = fb.panel_pixels()[primary_top * 1072..primary_bottom * 1072].to_vec();

        // Ctrl+W: phantom clears on focus switch; the leaving pane must be
        // redrawn without the ghost (only the stamp's has_ime_or_phantom
        // and is_active differ — edit_version is unchanged by the switch).
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::W, false, true, false,)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane_id(), crate::app::PaneId::Secondary);
        assert!(app.pane(crate::app::PaneId::Primary).phantom_gap.is_none());
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let without_phantom = fb.panel_pixels()[primary_top * 1072..primary_bottom * 1072].to_vec();
        assert_ne!(
            without_phantom, with_phantom,
            "leaving pane must be repainted without the phantom gap"
        );

        // IME preedit in the secondary, then Ctrl+W back: the commit lands
        // in the shared document and the leaving pane loses its underline.
        app.update_config(|config| config.ime.japanese_mode = true);
        let secondary_top2 = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
        let secondary_bottom2 = geometry.secondary.bottom as usize;
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let with_preedit =
            fb.panel_pixels()[secondary_top2 * 1072..secondary_bottom2 * 1072].to_vec();
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::W, false, true, false,)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane_id(), crate::app::PaneId::Primary);
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let after_commit =
            fb.panel_pixels()[secondary_top2 * 1072..secondary_bottom2 * 1072].to_vec();
        assert_ne!(
            after_commit, with_preedit,
            "leaving pane must be repainted after IME commit on focus switch"
        );
        // The pending romaji "a" flushes to hiragana "あ" on commit.
        assert!(app.doc_buffer().text().ends_with('あ'));

        stop_test_app(app, root);
    }

    #[test]
    fn split_secondary_document_change_redraws_region() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::ime::WritingDirection;
        use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("split_secondary_change", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        app.doc_buffer_mut()
            .set_text("主原稿の本文です", None, true);
        app.drafts
            .save_draft("other.txt", "副原稿の内容です\n第二行目です\n第三行目です")
            .unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();

        let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
        let secondary_top = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
        let secondary_bottom = geometry.secondary.bottom as usize;
        let baseline = fb.panel_pixels()[secondary_top * 1072..secondary_bottom * 1072].to_vec();

        assert!(app.set_pane_document(crate::app::PaneId::Secondary, "other.txt", false));
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        let calls = fb.take_calls();
        assert!(
            calls.iter().any(|c| {
                let top = usize::from(c.y);
                let bottom = top + usize::from(c.h);
                bottom > secondary_top && top < secondary_bottom
            }),
            "a draw call must update the secondary pane: {calls:?}"
        );
        let panel = fb.panel_pixels();
        // Boolean form: assert_ne! would dump both megabyte buffers.
        assert!(
            panel[secondary_top * 1072..secondary_bottom * 1072] != baseline[..],
            "secondary region must show the newly opened document"
        );
        assert_eq!(panel, app.display.rendered_native_gray);

        stop_test_app(app, root);
    }

    #[test]
    fn normal_typing_stays_asynchronous_without_wait_for_complete() {
        let (mut app, root) = test_app("async_typing");
        let fb = RecordingDisplay::new(app.display.native_w, app.display.native_h, 0xAA);

        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let gc16_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        app.render_and_flush(&fb, gc16_mode);
        let commit_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
        app.render_and_flush(&fb, commit_mode);
        app.render_and_flush(&fb, RefreshMode::FastDu);

        assert_eq!(fb.wait_calls(), 0);
        stop_test_app(app, root);
    }

    #[test]
    fn outline_render_portrait_selection_focus_and_menu_no_ghost() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::hardware::KoboHardware;
        use crate::ime::WritingDirection;
        use crate::ui::{compute_outline_geometry, MenuTouchAction};

        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::Horizontal,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("outline_portrait", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        let doc =
            "# 第一章\n本文一です\n## 小節\n本文です\n# 第二章\n本文二です\n# 第三章\n本文三です";
        app.doc_buffer_mut().set_text(doc, None, true);
        assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
        assert!(app.outline_focused());
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);

        let panel_w = 1072usize;
        let panel = fb.panel_pixels();
        let geometry = compute_outline_geometry(1072, 1448, app.outline_entries().len(), 0);
        // 2px pure-black horizontal divider under the panel.
        let divider_y = geometry.divider.center_y() as usize;
        for x in (0..1072).step_by(37) {
            assert_eq!(panel[divider_y * panel_w + x], 0x00, "divider x={x}");
        }
        // Focused title bar is black at its right side (away from ×).
        let title_y = (geometry.title_rect.top + 17.0) as usize;
        assert_eq!(panel[title_y * panel_w + 900], 0x00, "focused title black");
        // Selected row (cursor is in # 第三章, entry 3) is inverted;
        // the first row's left edge stays white.
        let sel_y = geometry.row_rect(3).center_y() as usize;
        assert_eq!(
            panel[sel_y * panel_w + 2],
            0x00,
            "selected row inverted (selected={}, start={})",
            app.outline_selected_index(),
            app.outline_page_start()
        );
        let row0_y = geometry.row_rect(0).center_y() as usize;
        assert_eq!(panel[row0_y * panel_w + 2], 0xFF, "unselected row white");
        // The editor below the divider shows the manuscript.
        let editor_top = geometry.editor.top as usize;
        assert!(
            panel[editor_top * panel_w..(editor_top + 400) * panel_w]
                .iter()
                .any(|&p| p != 0xFF),
            "editor pane must render text under the outline"
        );

        // Escape: focus returns to the editor, title bar goes white.
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
            RefreshMode::QualityGc16
        );
        assert!(!app.outline_focused());
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        // Settle any layout refinement, then snapshot the baseline.
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let panel = fb.panel_pixels();
        assert_eq!(
            panel[title_y * panel_w + 900],
            0xFF,
            "unfocused title white"
        );
        let baseline = panel.clone();

        // Menu open then close: the ForceFull repaint of the outline
        // layout must leave the panel byte-identical to the baseline
        // (no menu ghost anywhere).
        app.menu.open = true;
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        fb.take_calls();
        let mut hw = KoboHardware::detect();
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::CloseMenu, &mut hw),
            RefreshMode::ForceFull
        );
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        assert_eq!(fb.panel_pixels(), baseline, "menu close left a ghost");

        stop_test_app(app, root);
    }

    #[test]
    fn outline_render_all_screen_shapes_directions_and_empty_state() {
        use crate::config::{AppConfig, ScreenOrientation};
        use crate::ime::WritingDirection;
        use crate::ui::compute_outline_geometry;

        let mut doc = String::new();
        for i in 1..=30 {
            doc.push_str(&format!("# 第{i}章\n本文{i}です\n"));
        }
        for (index, (w, h, direction)) in [
            (1072usize, 1448usize, WritingDirection::Horizontal),
            (1072, 1448, WritingDirection::VerticalRl),
            (1448, 1072, WritingDirection::Horizontal),
            (1448, 1072, WritingDirection::VerticalRl),
        ]
        .into_iter()
        .enumerate()
        {
            let config = AppConfig {
                orientation: ScreenOrientation::Portrait0,
                direction,
                ..AppConfig::default()
            };
            let (mut app, root) =
                test_app_with_native(&format!("outline_shape_{index}"), config, w, h);
            let fb = RecordingDisplay::new(w, h, 0xAA);
            app.doc_buffer_mut().set_text(doc.clone(), None, true);
            assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
            app.render_and_flush(&fb, RefreshMode::ForceFull);
            fb.take_calls();
            assert_eq!(
                fb.panel_pixels(),
                app.display.rendered_native_gray,
                "shape {index}"
            );

            let panel = fb.panel_pixels();
            let geometry = compute_outline_geometry(
                w,
                h,
                app.outline_entries().len(),
                app.outline_page_start(),
            );
            // 2px divider is pure black along its centre line.
            if geometry.vertical_divider {
                let x = geometry.divider.center_x() as usize;
                for y in (0..500).step_by(37) {
                    assert_eq!(panel[y * w + x], 0x00, "shape {index} divider y={y}");
                }
                assert_eq!(geometry.panel.width(), 480.0, "shape {index} panel clamp");
            } else {
                let y = geometry.divider.center_y() as usize;
                for x in (0..w).step_by(37) {
                    assert_eq!(panel[y * w + x], 0x00, "shape {index} divider x={x}");
                }
            }
            // With 30 chapters every shape paginates; the prev
            // button's black frame is visible at the panel bottom.
            let prev = geometry.prev_rect.expect("pagination expected");
            let corner_y = prev.top as usize;
            let corner_x = prev.left as usize;
            assert_eq!(
                panel[corner_y * w + corner_x],
                0x00,
                "shape {index} pagination frame"
            );
            // Focused title bar black away from the × glyph.
            let title_y = (geometry.title_rect.top + 17.0) as usize;
            let title_x = (geometry.panel.left + geometry.panel.width() * 0.8) as usize;
            assert_eq!(panel[title_y * w + title_x], 0x00, "shape {index} title");

            stop_test_app(app, root);
        }

        // Empty outline (no headings) renders cleanly.
        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction: WritingDirection::VerticalRl,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native("outline_empty", config, 1072, 1448);
        let fb = RecordingDisplay::new(1072, 1448, 0xAA);
        app.doc_buffer_mut()
            .set_text("本文のみです\n第二行です", None, true);
        assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
        assert!(app.outline_entries().is_empty());
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);
        // Closing returns to the single-pane layout cleanly.
        assert_eq!(app.close_outline(), RefreshMode::ForceFull);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(fb.panel_pixels(), app.display.rendered_native_gray);

        stop_test_app(app, root);
    }
}
