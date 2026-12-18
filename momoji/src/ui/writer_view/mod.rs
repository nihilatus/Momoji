mod candidate_bar;
mod diff_marks;
mod horizontal;
mod status_bar;
mod vertical;
mod viewport;

use crate::config::WriterFontFamily;
use crate::ime::{ImeRenderState, KkcCandidate, WritingDirection};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{
    AbsoluteClauseSpan, LayoutKey, PaneLayoutCache, ParagraphLayout, PhantomDeletionGap,
    WriterDocumentBuffer, DEFAULT_TYPESET_METRICS,
};
use diff_marks::ParaDiffMark;
use std::ops::{Range, RangeInclusive};
use viewport::ParagraphPatch;

pub const STATUS_BAR_HEIGHT: f32 = 76.0;
pub const MARGIN_H: f32 = 72.0;
pub const MARGIN_TOP: f32 = 64.0;
pub const MARGIN_BOTTOM_BASE: f32 = 48.0;
pub const MENU_TRIGGER_W: f32 = 160.0;

pub(crate) use candidate_bar::render_candidate_bar;
pub use candidate_bar::{
    compute_candidate_bar_layout, CandidateBarLayout, CandidateSlotLayout, CandidateTapAction,
};
pub use diff_marks::DiffRenderContext;
pub(crate) use status_bar::render_status_bar;
pub use status_bar::{bt_badge_rect, menu_trigger_rect};
pub use viewport::WriterViewport;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WriterTypography {
    pub direction: WritingDirection,
    pub family: WriterFontFamily,
    pub font_size_px: f32,
    pub weight_level: i8,
}

#[derive(Clone, Copy)]
pub struct WriterFrameInput<'a> {
    pub typography: WriterTypography,
    pub model: &'a WriterRenderModel<'a>,
    pub buf: &'a WriterDocumentBuffer,
    pub ime: &'a ImeRenderState,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
    pub diff: Option<DiffRenderContext<'a>>,
}

/// Body-only rendering input: everything the text body needs, and
/// nothing about the status/candidate bars (those belong to the
/// full-screen caller, so split panes can render bodies directly).
#[derive(Clone, Copy)]
pub struct WriterBodyInput<'a> {
    pub typography: WriterTypography,
    pub buf: &'a WriterDocumentBuffer,
    pub ime: &'a ImeRenderState,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
    pub diff: Option<DiffRenderContext<'a>>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum LayoutConstraint {
    Vertical { rows_per_col: usize },
    Horizontal { max_width: f32 },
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

pub(crate) struct CachedRenderCtx<'a> {
    pub bounds: RectF,
    pub typography: WriterTypography,
    pub buf: &'a WriterDocumentBuffer,
    pub overlay: Option<&'a viewport::TransientOverlay>,
    pub selection: Option<Range<usize>>,
    pub diff: Option<DiffRenderContext<'a>>,
}

#[derive(Clone, Copy)]
pub struct WriterRenderModel<'a> {
    pub file_name: &'a str,
    pub doc_dirty: bool,
    pub committed_char_count: usize,
    pub committed_genko_cells: usize,
    pub ime_mode_badge: &'a str,
    pub draft_focus_mode: bool,
    pub battery_pct: u8,
    pub is_charging: bool,
    pub bt_keyboard_connected: bool,
    pub status_notice: Option<&'a str>,
    pub show_candidate_bar: bool,
    pub candidates: &'a [KkcCandidate],
    pub selected_candidate_index: usize,
}

/// Rows per column for vertical layout under the shared metrics.
/// At large font sizes, when the geometric slack below the last
/// in-bounds row plus the bottom margin cannot fit one more cell,
/// one row is reserved so a hanging punctuation mark (placed one
/// row past the last in-bounds row) stays inside the body bounds
/// instead of being clipped. Font sizes up to 48px always keep the
/// legacy row count.
pub(crate) fn vertical_rows_per_col(bounds_height: f32, font_size_px: f32) -> usize {
    let cell_step_y = font_size_px * DEFAULT_TYPESET_METRICS.vertical_cell_step_ratio;
    let rows = ((bounds_height / cell_step_y).floor().max(1.0)) as usize;
    let bottom_slack = (bounds_height - rows as f32 * cell_step_y) + MARGIN_BOTTOM_BASE;
    if font_size_px > 48.0 && bottom_slack < cell_step_y {
        rows.saturating_sub(1).max(1)
    } else {
        rows
    }
}

/// Renders only the text body into `body_rect` of `canvas`: whitens
/// exactly that rect, lays out with the usual margins inside it, and
/// clips all body drawing to the rect so glyphs, cursors and selection
/// shading can never paint outside the pane.
pub fn render_writer_body_cached(
    canvas: &mut GrayCanvas,
    body_rect: RectF,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    input: &WriterBodyInput<'_>,
) {
    let perf_t0 = crate::sys_util::perf_debug_enabled().then(std::time::Instant::now);
    let typography = input.typography;
    let buf = input.buf;
    let ime = input.ime;
    canvas.fill_rect(body_rect, 0xFF);
    let bounds = RectF::new(
        body_rect.left + MARGIN_H,
        body_rect.top + MARGIN_TOP,
        body_rect.right - MARGIN_H,
        body_rect.bottom - MARGIN_BOTTOM_BASE,
    );
    let rows_per_col = vertical_rows_per_col(bounds.bottom - bounds.top, typography.font_size_px);
    let max_width = (bounds.right - bounds.left).max(typography.font_size_px);
    let (key, constraint) = match typography.direction {
        WritingDirection::VerticalRl => (
            LayoutKey::vertical(rows_per_col),
            LayoutConstraint::Vertical { rows_per_col },
        ),
        WritingDirection::Horizontal => (
            LayoutKey::horizontal(
                max_width,
                typography.family,
                typography.font_size_px,
                typography.weight_level,
            ),
            LayoutConstraint::Horizontal { max_width },
        ),
    };
    cache.sync_and_prepare(
        buf,
        key,
        &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
            fonts.measure_text(s, fam, sz, wt)
        },
    );
    let overlay = viewport::TransientOverlay::build(input, constraint, cache, fonts);
    let selection = if ime.is_composing() {
        None
    } else {
        buf.selection_range().map(|(start, end)| start..end)
    };
    let ctx = CachedRenderCtx {
        bounds,
        typography,
        buf,
        overlay: overlay.as_ref(),
        selection,
        diff: input.diff,
    };
    canvas.with_clip(body_rect, |canvas| match typography.direction {
        WritingDirection::VerticalRl => {
            vertical::render_vertical_cached(canvas, fonts, viewport, cache, &ctx)
        }
        WritingDirection::Horizontal => {
            horizontal::render_horizontal_cached(canvas, fonts, viewport, cache, &ctx)
        }
    });
    if let Some(t0) = perf_t0 {
        crate::sys_util::perf_record_body_render(t0.elapsed());
    }
}

pub fn render_writer_screen_cached(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    input: &WriterFrameInput<'_>,
) -> Option<CandidateBarLayout> {
    let typography = input.typography;
    let model = input.model;
    let body_input = WriterBodyInput {
        typography,
        buf: input.buf,
        ime: input.ime,
        phantom_gap: input.phantom_gap,
        diff: input.diff,
    };
    let body_rect = RectF::new(
        0.0,
        0.0,
        canvas.width as f32,
        canvas.height as f32 - STATUS_BAR_HEIGHT,
    );
    render_writer_body_cached(canvas, body_rect, fonts, viewport, cache, &body_input);

    render_status_bar(canvas, fonts, viewport, typography.direction, model);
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
        bar_layout
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
