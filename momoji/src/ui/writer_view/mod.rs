mod candidate_bar;
mod diff_marks;
mod horizontal;
mod status_bar;
mod vertical;

use crate::ime::KkcCandidate;
use crate::kernel::RectF;
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::writer::{
    virtual_para_start_unit, AbsoluteClauseSpan, BodyInsets, PaneLayoutCache, ParagraphLayout,
    ParagraphPatch, PreparedWindow, WriterDocumentBuffer, WriterTypography, WriterViewport,
};
use diff_marks::ParaDiffMark;
use std::ops::{Range, RangeInclusive};

pub const STATUS_BAR_HEIGHT: f32 = 76.0;
pub const MARGIN_H: f32 = BodyInsets::DEFAULT.horizontal;
pub const MARGIN_TOP: f32 = BodyInsets::DEFAULT.top;
pub const MARGIN_BOTTOM_BASE: f32 = BodyInsets::DEFAULT.bottom;
pub const MENU_TRIGGER_W: f32 = 160.0;

pub(crate) use candidate_bar::render_candidate_bar;
pub use candidate_bar::{
    compute_candidate_bar_layout, CandidateBarLayout, CandidateSlotLayout, CandidateTapAction,
};
pub use diff_marks::DiffRenderContext;
pub(crate) use status_bar::render_status_bar;
pub use status_bar::{bt_badge_rect, menu_trigger_rect};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BodyRenderMetrics {
    pub elapsed_us: u64,
    pub calls: u32,
}

impl BodyRenderMetrics {
    pub fn record_add(&mut self, other: Self) {
        self.elapsed_us = self.elapsed_us.saturating_add(other.elapsed_us);
        self.calls = self.calls.saturating_add(other.calls);
    }

    pub fn with_added_us(mut self, extra_us: u64) -> Self {
        self.elapsed_us = self.elapsed_us.saturating_add(extra_us);
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct BodyRenderOutput {
    pub metrics: BodyRenderMetrics,
    pub candidate_bar: Option<CandidateBarLayout>,
}

/// Read-only snapshot passed to `render_writer_body`: all layout convergence
/// and overlay assembly happen beforehand in `writer/viewport` + `app/frame_prep`.
#[derive(Clone, Copy)]
pub struct PreparedPaneFrame<'a> {
    pub window: &'a PreparedWindow,
    pub buf: &'a WriterDocumentBuffer,
    pub cache: &'a PaneLayoutCache,
    pub diff: Option<DiffRenderContext<'a>>,
}

/// Read-only snapshot passed to `render_writer_screen`.
#[derive(Clone, Copy)]
pub struct PreparedScreenFrame<'a> {
    pub pane: PreparedPaneFrame<'a>,
    pub viewport: &'a WriterViewport,
    pub model: &'a WriterRenderModel<'a>,
}

pub(crate) struct ParagraphDrawCtx {
    pub bounds: RectF,
    pub typography: WriterTypography,
    pub selection: Option<Range<usize>>,
    pub visible_units: RangeInclusive<usize>,
}

pub(crate) struct ParagraphSlice<'a> {
    pub content: &'a str,
    pub layout: &'a ParagraphLayout,
    pub para_start_byte: usize,
    pub para_start_unit: usize,
    pub patch_local_base: usize,
    pub clause_spans: &'a [AbsoluteClauseSpan],
    pub overlay: Option<&'a ParagraphPatch>,
    pub diff_mark: Option<&'a ParaDiffMark>,
}

#[derive(Clone, Copy)]
pub struct WriterRenderModel<'a> {
    pub file_name: &'a str,
    pub doc_dirty: bool,
    pub committed_char_count: usize,
    pub committed_genko_cells: usize,
    pub ime_mode_badge: &'a str,
    pub draft_focus_mode: bool,
    pub auto_ruby_mode: bool,
    pub battery_pct: u8,
    pub is_charging: bool,
    pub bt_keyboard_connected: bool,
    pub status_notice: Option<&'a str>,
    pub show_candidate_bar: bool,
    pub candidates: &'a [KkcCandidate],
    pub selected_candidate_index: usize,
}

pub(super) enum VisibleParaEvent<'a> {
    PatchSideBar {
        para_start_unit: usize,
        visual_units: usize,
        mark: &'a ParaDiffMark,
    },
    Slice(&'a ParagraphSlice<'a>),
}

/// Shared paragraph traversal helper used by both vertical and horizontal
/// body renderers without mutating the layout cache or viewport.
pub(super) fn for_each_visible_para(
    frame: &PreparedPaneFrame<'_>,
    mut on_event: impl FnMut(VisibleParaEvent<'_>),
) {
    let window = frame.window;
    let overlay = window.overlay.as_ref();
    let end_unit = *window.visible_units.end();
    let mut para_idx = window.first_para_idx;
    while para_idx < frame.cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(frame.cache, overlay, para_idx);
        if para_start_unit > end_unit {
            break;
        }
        let info = frame.cache.paragraph_info(para_idx).unwrap();
        if let Some(patch) = overlay.and_then(|o| o.patch_for_para(para_idx)) {
            let mark = diff_marks::para_diff_mark(
                frame.buf,
                frame.diff,
                info.para_start_byte,
                info.para_body_end_byte - info.para_start_byte,
                false,
            );
            if let Some(mark) = &mark {
                on_event(VisibleParaEvent::PatchSideBar {
                    para_start_unit,
                    visual_units: patch.total_visual_units,
                    mark,
                });
            }
            for sub in &patch.subs {
                let slice = ParagraphSlice {
                    content: &patch.text[sub.byte_range.clone()],
                    layout: &sub.layout,
                    para_start_byte: info.para_start_byte + sub.byte_range.start,
                    para_start_unit: para_start_unit + sub.sub_start_unit,
                    patch_local_base: sub.byte_range.start,
                    clause_spans: &patch.clause_spans,
                    overlay: Some(patch),
                    diff_mark: None,
                };
                on_event(VisibleParaEvent::Slice(&slice));
            }
        } else {
            let layout = window.paragraph_layout(frame.cache, para_idx);
            let body_cow = frame
                .buf
                .slice_cow(info.para_start_byte..info.para_body_end_byte);
            let mark = diff_marks::para_diff_mark(
                frame.buf,
                frame.diff,
                info.para_start_byte,
                body_cow.len(),
                true,
            );
            let slice = ParagraphSlice {
                content: &body_cow,
                layout,
                para_start_byte: info.para_start_byte,
                para_start_unit,
                patch_local_base: 0,
                clause_spans: &[],
                overlay: None,
                diff_mark: mark.as_ref(),
            };
            on_event(VisibleParaEvent::Slice(&slice));
        }
        para_idx += 1;
    }
}

/// Renders only the text body into `frame.window.body_rect` of `canvas`:
/// whitens exactly that rect and clips all body drawing to it so glyphs,
/// cursors, and selection shading can never paint outside the pane.
pub fn render_writer_body(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    frame: &PreparedPaneFrame<'_>,
) -> BodyRenderOutput {
    let perf_t0 = crate::sys_util::perf_debug_enabled().then(std::time::Instant::now);
    let body_rect = frame.window.body_rect;
    canvas.fill_rect(body_rect, 0xFF);
    canvas.with_clip(body_rect, |canvas| {
        match frame.window.typography.direction {
            crate::kernel::WritingDirection::VerticalRl => {
                vertical::render_vertical_body(canvas, fonts, frame)
            }
            crate::kernel::WritingDirection::Horizontal => {
                horizontal::render_horizontal_body(canvas, fonts, frame)
            }
        }
    });
    let elapsed_us = perf_t0
        .map(|t0| crate::sys_util::duration_us(t0.elapsed()))
        .unwrap_or(0);
    BodyRenderOutput {
        metrics: BodyRenderMetrics {
            elapsed_us,
            calls: 1,
        },
        candidate_bar: None,
    }
}

pub fn render_writer_screen(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    frame: &PreparedScreenFrame<'_>,
) -> BodyRenderOutput {
    let mut output = render_writer_body(canvas, fonts, &frame.pane);
    let typography = frame.pane.window.typography;
    let model = frame.model;
    render_status_bar(canvas, fonts, frame.viewport, typography.direction, model);
    if model.show_candidate_bar && !model.candidates.is_empty() {
        let bar_layout = compute_candidate_bar_layout(
            canvas.width,
            canvas.height,
            model.candidates,
            model.selected_candidate_index,
            typography.font_size_px,
            fonts,
        );
        if let Some(ref layout) = bar_layout {
            render_candidate_bar(canvas, fonts, layout);
        }
        output.candidate_bar = bar_layout;
    }
    output
}

#[cfg(test)]
mod tests;
