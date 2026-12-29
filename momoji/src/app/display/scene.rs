//! Scene composition for single-pane, split, and outline modes, plus the
//! shared overlay rendering tail (menu / recovery / pairing).

use super::frame_prep::{
    prepare_pane_diff_marks, prepare_pane_window, single_pane_body_rect, PanePrepRequest,
};
use crate::app::{
    DocumentId, ImeTarget, PaneDrawStamp, PaneId, RefreshMode, WorkspaceMode, WriterApp,
};
use crate::display::DisplayBackend;
use crate::kernel::{ImeCandidate, ImeRenderState, RectF};
use crate::ui::{
    compute_outline_geometry, compute_split_geometry, render_outline_panel, render_split_title_bar,
    render_writer_body, render_writer_screen, PreparedPaneFrame, PreparedScreenFrame,
    WriterRenderModel, SPLIT_TITLE_HEIGHT, STATUS_BAR_HEIGHT,
};
use crate::writer::compute_page_numbers;
use std::time::Instant;

/// Owned snapshot of the fields a [`WriterRenderModel`] needs from one
/// pane/document, so the model can borrow this snapshot without holding
/// a borrow on `WriterApp` while the canvas/fonts are mutated.
pub(in crate::app) struct PaneRenderSnapshot {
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

impl WriterApp {
    /// IME render state visible to body panes. Returns an idle state while
    /// `RubyField` owns the IME so furigana pre-edit never ghosts inside the
    /// main manuscript paragraph.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub(crate) fn body_ime_render_state(&self) -> ImeRenderState {
        match self.ime_target() {
            ImeTarget::BodyEditor => self.ime.render_state(),
            ImeTarget::RubyField => ImeRenderState::idle(),
        }
    }

    fn owned_status_notice(&self) -> Option<String> {
        self.status_notice
            .as_ref()
            .map(|(s, _)| s.clone())
            .or_else(|| self.save_error_notice().map(str::to_string))
    }

    /// Snapshot core: file name / dirty / metrics come from `doc_id`;
    /// the notice is passed explicitly because callers derive it
    /// differently. Cursor, selection and phantom gap are read by the
    /// renderer from the buffer / pane directly, so they are not part
    /// of this snapshot.
    fn snapshot_for_document(
        &self,
        doc_id: DocumentId,
        notice_owned: Option<String>,
    ) -> PaneRenderSnapshot {
        let doc = self
            .workspace
            .document(doc_id)
            .expect("pane document must be open");
        let metrics = doc.buffer.text_metrics();
        PaneRenderSnapshot {
            file_name: doc.draft_id.clone(),
            notice_owned,
            doc_dirty: doc.is_dirty(),
            committed_char_count: metrics.visible_grapheme_count,
            committed_genko_cells: metrics.genko_cells,
        }
    }

    /// Snapshot for the single-pane / global status-bar model of
    /// `doc_id`, carrying the current status notice.
    pub(in crate::app) fn pane_render_snapshot(&self, doc_id: DocumentId) -> PaneRenderSnapshot {
        self.snapshot_for_document(doc_id, self.owned_status_notice())
    }

    pub(in crate::app) fn build_writer_render_model<'a>(
        &self,
        snapshot: &'a PaneRenderSnapshot,
        candidates: &'a [ImeCandidate],
        selected_candidate_index: usize,
        show_candidate_bar: bool,
    ) -> WriterRenderModel<'a> {
        WriterRenderModel {
            file_name: &snapshot.file_name,
            doc_dirty: snapshot.doc_dirty,
            committed_char_count: snapshot.committed_char_count,
            committed_genko_cells: snapshot.committed_genko_cells,
            ime_mode_badge: crate::locale::active::ime_mode_badge(self.config().ime.native_mode),
            draft_focus_mode: self.config().draft_focus_mode,
            auto_ruby_mode: self.config().auto_ruby_mode
                && self.typeset_profile.ruby_features_enabled,
            battery_pct: self.device_state().battery_pct,
            is_charging: self.device_state().is_charging,
            bt_keyboard_connected: self.active_keyboard_name().is_some(),
            status_notice: snapshot.notice_owned.as_deref(),
            show_candidate_bar,
            candidates,
            selected_candidate_index,
        }
    }

    pub fn render_and_flush<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        if !crate::sys_util::perf_debug_enabled() {
            self.render_and_flush_inner(fb, mode);
            return;
        }
        self.display.begin_frame_perf();
        let t0 = Instant::now();
        self.render_and_flush_inner(fb, mode);
        let total_us = crate::sys_util::duration_us(t0.elapsed());
        self.display.finish_frame_perf(total_us, mode);
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn render_and_flush_inner<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        match self.workspace.mode() {
            WorkspaceMode::Split { .. } => {
                self.render_and_flush_split(fb, mode);
                return;
            }
            WorkspaceMode::Outline { .. } => {
                self.render_and_flush_outline(fb, mode);
                return;
            }
            WorkspaceMode::Single => {}
        }
        // Single-pane path (Phase 3 behaviour, unchanged): invalidate any
        // split-preservation tracking so re-enabling split redraws fully.
        self.invalidate_split_cache();
        let (native_w, native_h) = self.display.native_size();
        let (lw, lh) = self.config().orientation.logical_size(native_w, native_h);
        self.display
            .logical_canvas_mut()
            .resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.body_ime_render_state();
        let active_doc_id = self.active_document_id();
        let snapshot = self.pane_render_snapshot(active_doc_id);
        let model = self.build_writer_render_model(
            &snapshot,
            &ime_state.active_candidates,
            ime_state.selected_candidate_index,
            !self.has_any_modal() && ime_state.show_candidate_bar(),
        );

        let phantom_owned = self.workspace.active_pane().phantom_gap().cloned();
        let typography = self.writer_typography();
        let body_rect = single_pane_body_rect(lw, lh);
        let (window, prep_us) = {
            let (pane, doc) = self.workspace.active_pane_and_doc_mut();
            let req = PanePrepRequest {
                body_rect,
                typography,
                buf: &doc.buffer,
                ime: &ime_state,
                phantom_gap: phantom_owned.as_ref(),
            };
            let (viewport, cache) = pane.viewport_and_cache_mut();
            prepare_pane_window(viewport, cache, &mut self.fonts, &req)
        };
        let active_pane = self.workspace.active_pane();
        let active_doc = self.workspace.active_document();
        let frame = PreparedScreenFrame {
            pane: PreparedPaneFrame {
                window: &window,
                buf: &active_doc.buffer,
                cache: active_pane.layout_cache(),
                diff: None,
            },
            viewport: active_pane.viewport(),
            model: &model,
        };
        let output =
            render_writer_screen(self.display.logical_canvas_mut(), &mut self.fonts, &frame);
        self.display
            .record_body_metrics(output.metrics.with_added_us(prep_us));
        self.last_candidate_bar = output.candidate_bar;

        self.render_overlays_and_flush(fb, mode);
    }

    /// Current draw stamp for a pane (see [`PaneDrawStamp`]): everything
    /// that determines its split body pixels right now.
    fn pane_draw_stamp(&self, pane_id: PaneId, body_rect: RectF) -> Option<PaneDrawStamp> {
        let pane = self.pane(pane_id);
        let doc = self.document(pane.document_id())?;
        let is_active = pane_id == self.workspace.active_pane_id();
        let has_ime_or_phantom = pane.phantom_gap().is_some()
            || (is_active && self.body_ime_render_state().is_composing());
        Some(PaneDrawStamp {
            document_id: pane.document_id(),
            doc_generation: doc.buffer.doc_generation(),
            edit_version: doc.buffer.edit_version(),
            cursor: pane.cursor(),
            selection_anchor: pane.selection_anchor(),
            manual_start_unit: pane.viewport().manual_start_unit(),
            displayed_start_unit: pane.viewport().displayed_start_unit(),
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
        let Some((doc_id, pane_cursor, pane_anchor)) = self
            .workspace
            .document(self.workspace.pane(pane_id).document_id())
            .map(|_| {
                let pane = self.workspace.pane(pane_id);
                (pane.document_id(), pane.cursor(), pane.selection_anchor())
            })
        else {
            return;
        };
        let is_active = pane_id == self.workspace.active_pane_id();
        let active_doc_id = self.active_document_id();

        // Point an inactive pane's buffer cursor at the pane's own cursor
        // so the cached renderer pages/draws the cursor correctly. For a
        // shared document this temporarily displaces the active pane's
        // buffer cursor, which is restored right after rendering.
        let restore: Option<(usize, Option<usize>)> = if !is_active {
            let buffer = &mut self
                .workspace
                .document_mut(doc_id)
                .expect("checked above")
                .buffer;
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
            self.workspace.pane(pane_id).phantom_gap().cloned()
        } else {
            None
        };
        let ime_pane = if is_active {
            self.body_ime_render_state()
        } else {
            ImeRenderState::idle()
        };
        if self.is_split_diff_active() {
            self.ensure_diff_cache();
        }
        let typography = self.writer_typography();
        let (window, prep_us) = {
            let (pane, doc) = self
                .workspace
                .pane_and_doc_mut(pane_id)
                .expect("checked above");
            let req = PanePrepRequest {
                body_rect,
                typography,
                buf: &doc.buffer,
                ime: &ime_pane,
                phantom_gap: phantom_owned.as_ref(),
            };
            let (viewport, cache) = pane.viewport_and_cache_mut();
            prepare_pane_window(viewport, cache, &mut self.fonts, &req)
        };
        let (diff_marks, diff_prep_us) =
            prepare_pane_diff_marks(&mut self.workspace, pane_id, &window);
        let doc = self.workspace.document(doc_id).expect("checked above");
        let frame = PreparedPaneFrame {
            window: &window,
            buf: &doc.buffer,
            cache: self.workspace.pane(pane_id).layout_cache(),
            diff: diff_marks.as_ref(),
        };
        let output = render_writer_body(self.display.logical_canvas_mut(), &mut self.fonts, &frame);
        self.display.record_body_metrics(
            output
                .metrics
                .with_added_us(prep_us.saturating_add(diff_prep_us)),
        );

        if let Some((cursor, anchor)) = restore {
            if let Some(doc) = self.workspace.document_mut(doc_id) {
                doc.buffer.set_cursor_and_selection(cursor, anchor);
            }
        }
        self.workspace
            .pane_mut(pane_id)
            .set_layout_refinement_dirty(false);
        if update_stamp {
            // Record what was actually drawn (post-render viewport
            // state) so the next frame can tell "unchanged" from
            // "edited since".
            if let Some(stamp) = self.pane_draw_stamp(pane_id, body_rect) {
                self.workspace
                    .pane_mut(pane_id)
                    .set_last_drawn_stamp(Some(stamp));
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
        let (native_w, native_h) = self.display.native_size();
        let (lw, lh) = self.config().orientation.logical_size(native_w, native_h);
        let geometry = compute_split_geometry(lw, lh, self.config().direction);
        let ime_state = self.body_ime_render_state();
        let has_modal = self.has_any_modal();
        let show_candidate = !has_modal && ime_state.show_candidate_bar();
        let overlay_now = has_modal || show_candidate;
        let font_key = (
            self.config().font_size_px,
            self.config().font_family,
            self.config().font_weight,
        );
        let active_id = self.workspace.active_pane_id();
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
            && self
                .display
                .can_preserve_split_frame(geometry, font_key, overlay_now)
            && !self.pane(inactive_id).layout_refinement_dirty()
            && current_inactive_stamp.is_some()
            && self.pane(inactive_id).last_drawn_stamp() == current_inactive_stamp;

        // In-place path: when the inactive pane can be preserved and
        // the logical canvas size is unchanged, keep its
        // pixels exactly where they are — only whiten the active pane
        // rect and the bottom status strip for repainting. No wholesale
        // clear and no copy-out/copy-back of the inactive half.
        let preserve_inactive = can_preserve && self.display.canvas_matches_size(lw, lh);
        self.display.set_last_preserve_inactive(preserve_inactive);
        if preserve_inactive {
            let canvas = self.display.logical_canvas_mut();
            canvas.fill_rect(active_rect, 0xFF);
            canvas.fill_rect(
                RectF::new(0.0, lh as f32 - STATUS_BAR_HEIGHT, lw as f32, lh as f32),
                0xFF,
            );
        } else {
            self.display
                .logical_canvas_mut()
                .resize_and_clear(lw, lh, 0xFF);
        }

        if !preserve_inactive {
            self.render_split_pane(inactive_id, inactive_rect);
        }
        self.render_split_pane(active_id, active_rect);

        // 3px pure-black divider, then both title bars.
        self.display
            .logical_canvas_mut()
            .fill_rect(geometry.divider, 0x00);
        let same_doc =
            self.pane(PaneId::Primary).document_id() == self.pane(PaneId::Secondary).document_id();
        for pane_id in PaneId::ALL {
            let rect = geometry.pane_rect(pane_id == PaneId::Primary);
            let doc_id = self.pane(pane_id).document_id();
            let (file_name, dirty, read_only) = {
                let doc = self.document(doc_id).expect("pane document must be open");
                (doc.draft_id.clone(), doc.is_dirty(), doc.is_read_only())
            };
            let (displayed_start, units_per_page, total_units) =
                self.pane(pane_id).viewport().page_window();
            let (cur_page, total_pages) =
                compute_page_numbers(displayed_start, units_per_page, total_units);
            let mut tags = String::new();
            if read_only {
                tags.push_str(crate::locale::active::SPLIT_TAG_READ_ONLY);
            }
            if self.is_split_diff_active() {
                tags.push_str(crate::locale::active::SPLIT_TAG_DIFF);
            }
            if same_doc {
                tags.push_str(crate::locale::active::SPLIT_TAG_SAME_DRAFT);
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
                self.display.logical_canvas_mut(),
                &mut self.fonts,
                rect,
                pane_id == active_id,
                &label,
            );
        }

        // Single global status bar (active pane) + candidate bar.
        self.render_global_status_and_candidate_bar(active_id, lw, lh, show_candidate, &ime_state);

        self.display
            .record_split_frame(geometry, font_key, overlay_now);

        self.render_overlays_and_flush(fb, mode);
    }

    /// Phase 4B outline rendering: the primary editor pane is drawn
    /// directly into the logical canvas at the outline geometry's
    /// editor rect, beside the outline panel and 2px divider. The
    /// whole frame is composed fresh onto the cleared logical canvas,
    /// so menu/dialog/candidate overlays can never leave ghosts.
    fn render_and_flush_outline<D: DisplayBackend>(&mut self, fb: &D, mode: RefreshMode) {
        self.invalidate_split_cache();
        let (native_w, native_h) = self.display.native_size();
        let (lw, lh) = self.config().orientation.logical_size(native_w, native_h);
        self.refresh_outline_cache();
        let geometry = compute_outline_geometry(
            lw,
            lh,
            self.workspace.outline_cache().entries.len(),
            self.workspace.outline_cache().page_start,
        );
        self.workspace.outline_cache_mut().page_start = geometry.page_start;

        self.display
            .logical_canvas_mut()
            .resize_and_clear(lw, lh, 0xFF);
        self.render_pane_into_body(PaneId::Primary, geometry.editor, false);
        self.display
            .logical_canvas_mut()
            .fill_rect(geometry.divider, 0x00);
        render_outline_panel(
            self.display.logical_canvas_mut(),
            &mut self.fonts,
            &geometry,
            &self.workspace.outline_cache().entries,
            self.workspace.outline_cache().selected,
            self.workspace.outline_focused(),
        );

        // Single global status bar (primary pane) + candidate bar.
        let ime_state = self.body_ime_render_state();
        let show_candidate = !self.workspace.outline_focused()
            && !self.has_any_modal()
            && ime_state.show_candidate_bar();
        self.render_global_status_and_candidate_bar(
            PaneId::Primary,
            lw,
            lh,
            show_candidate,
            &ime_state,
        );
        self.render_overlays_and_flush(fb, mode);
    }
}
