use super::overlay::{InlineOverlayInput, TransientOverlay, TransientOverlayRequest};
use super::window::{
    pre_materialize_visible_window, resolve_cached_start_unit, virtual_para_start_unit,
    virtual_total_units, virtual_unit_to_para, AutoFollowTarget, VisibleWindowRequest,
};
use super::{BodyGeometry, BodyInsets, LayoutConstraint, WriterTypography, WriterViewport};
use crate::kernel::{RectF, TextMeasurer, WritingDirection};
use crate::writer::buffer::WriterDocumentBuffer;
use crate::writer::cjk_rules::DEFAULT_TYPESET_POLICY;
use crate::writer::inline_text::project_paragraph_with_mode;
use crate::writer::layout::{
    horizontal_stop_at, place_horizontal_projected_with_ruby, place_vertical_projected_with_ruby,
    vertical_stop_at, DynMeasurer, HorizontalLayoutSpec, LayoutParaIdx, PaneLayoutCache,
    ParagraphLayout, ParagraphPlaced, PhantomDeletionGap,
};
use std::ops::{Range, RangeInclusive};

#[derive(Debug, Clone, Copy)]
pub enum PreparedCursor {
    Vertical { col: usize, row: usize },
    Horizontal { line: usize, x: f32 },
}

/// Fully converged, read-only layout window produced before calling `ui/`.
/// Non-overlay paragraph layouts normally reside in `PaneLayoutCache`'s LRU;
/// `overflow_layouts` guarantees read-only rendering can never panic even if
/// a huge visible window exceeds the LRU item cap.
pub struct PreparedWindow {
    pub body_rect: RectF,
    pub bounds: RectF,
    pub typography: WriterTypography,
    pub visible_units: RangeInclusive<usize>,
    pub first_para_idx: LayoutParaIdx,
    pub cursor: PreparedCursor,
    pub overlay: Option<TransientOverlay>,
    overflow_layouts: Vec<(LayoutParaIdx, ParagraphLayout)>,
    pub selection: Option<Range<usize>>,
}

impl PreparedWindow {
    pub fn paragraph_layout<'a>(
        &'a self,
        cache: &'a PaneLayoutCache,
        para_idx: LayoutParaIdx,
    ) -> &'a ParagraphLayout {
        if let Some(layout) = cache.cached_paragraph_layout(para_idx) {
            return layout;
        }
        self.overflow_layouts
            .iter()
            .find(|(idx, _)| *idx == para_idx)
            .map(|(_, layout)| layout)
            .expect("visible paragraph layout must be materialized during window prep")
    }
}

pub struct WindowPrepInput<'a> {
    pub body_rect: RectF,
    pub insets: BodyInsets,
    pub typography: WriterTypography,
    pub buf: &'a WriterDocumentBuffer,
    pub inline: Option<InlineOverlayInput<'a>>,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
}

/// Synchronizes `cache`, builds any transient IME/phantom overlay, converges
/// `viewport` and the visible layout window, and guarantees every visible
/// non-overlay paragraph layout is available for read-only rendering.
pub fn prepare_visible_window<M: TextMeasurer + ?Sized>(
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    measurer: &mut M,
    input: &WindowPrepInput<'_>,
) -> PreparedWindow {
    let typography = input.typography;
    let buf = input.buf;
    let geometry = BodyGeometry::compute(input.body_rect, typography, input.insets);
    cache.sync_and_prepare(buf, geometry.layout_key, measurer);
    match typography.direction {
        WritingDirection::VerticalRl => viewport.last_rows_per_col = geometry.rows_per_col,
        WritingDirection::Horizontal => viewport.last_horizontal_max_width = geometry.max_width,
    }

    let overlay = TransientOverlay::build(
        cache,
        measurer,
        &TransientOverlayRequest {
            buf,
            typography,
            inline: input.inline,
            phantom_gap: input.phantom_gap,
            constraint: geometry.constraint,
            layout_key: geometry.layout_key,
        },
    );

    let safe_cursor = buf.snap_to_editable_position_at(buf.cursor().min(buf.byte_len()));
    let (cursor_para, cursor_para_start) = cache.byte_to_para(safe_cursor);
    let (cursor_sub_start_unit, cursor_local_unit, cursor_cross) =
        if let Some(patch) = overlay.as_ref().and_then(|o| o.patch_for_para(cursor_para)) {
            let (sub, rel_in_sub) = patch.sub_for_rel(patch.cursor_rel_byte);
            match &sub.layout.data {
                ParagraphPlaced::Vertical { stops, .. } => {
                    let stop = vertical_stop_at(stops, rel_in_sub);
                    (
                        sub.sub_start_unit,
                        sub.sub_start_unit + stop.local_col as usize,
                        PreparedCursor::Vertical {
                            col: 0,
                            row: stop.row as usize,
                        },
                    )
                }
                ParagraphPlaced::Horizontal { stops, .. } => {
                    let stop = horizontal_stop_at(stops, rel_in_sub);
                    (
                        sub.sub_start_unit,
                        sub.sub_start_unit + stop.local_line as usize,
                        PreparedCursor::Horizontal { line: 0, x: stop.x },
                    )
                }
            }
        } else {
            let layout = cache.ensure_paragraph_layout_buf(buf, cursor_para, measurer);
            match &layout.data {
                ParagraphPlaced::Vertical { stops, .. } => {
                    let stop = vertical_stop_at(stops, safe_cursor - cursor_para_start);
                    (
                        0,
                        stop.local_col as usize,
                        PreparedCursor::Vertical {
                            col: 0,
                            row: stop.row as usize,
                        },
                    )
                }
                ParagraphPlaced::Horizontal { stops, .. } => {
                    let stop = horizontal_stop_at(stops, safe_cursor - cursor_para_start);
                    (
                        0,
                        stop.local_line as usize,
                        PreparedCursor::Horizontal { line: 0, x: stop.x },
                    )
                }
            }
        };

    let units_per_page = geometry.units_per_page;
    pre_materialize_visible_window(
        viewport,
        cache,
        buf,
        overlay.as_ref(),
        measurer,
        VisibleWindowRequest {
            cursor_para,
            cursor_sub_start_unit,
            cursor_local_unit,
            units_per_page,
        },
    );

    let para_base = virtual_para_start_unit(cache, overlay.as_ref(), cursor_para);
    let cursor_para_start_unit = para_base + cursor_sub_start_unit;
    let cursor_unit = para_base + cursor_local_unit;
    let total_units = virtual_total_units(cache, overlay.as_ref()).max(cursor_unit + 1);
    let cursor_start_unit = cursor_unit.saturating_sub(units_per_page.saturating_sub(1));
    viewport.last_total_units = total_units;
    viewport.last_units_per_page = units_per_page;
    viewport.last_cursor_start_unit = cursor_start_unit;
    let start_unit = resolve_cached_start_unit(
        viewport,
        cache,
        overlay.as_ref(),
        total_units,
        AutoFollowTarget {
            cursor_para_start_unit,
            cursor_unit,
            units_per_page,
        },
    );
    viewport.last_displayed_start_unit = start_unit;
    let end_unit = start_unit + units_per_page - 1;

    // Ensure every visible non-overlay paragraph is materialized in the LRU
    // (preserving evicted-but-exact layouts and `layout_computations()` parity).
    let first = virtual_unit_to_para(cache, overlay.as_ref(), start_unit);
    let mut visible_non_overlay = Vec::new();
    let mut para_idx = first.para_idx;
    while para_idx.get() < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay.as_ref(), para_idx);
        if para_start_unit > end_unit {
            break;
        }
        if !overlay
            .as_ref()
            .is_some_and(|o| o.patch_for_para(para_idx).is_some())
        {
            let _ = cache.ensure_paragraph_layout_buf(buf, para_idx, measurer);
            visible_non_overlay.push(para_idx);
        }
        para_idx = para_idx.next();
    }

    // If the LRU item cap evicted an earlier visible paragraph during the loop
    // above, compute it directly into `overflow_layouts` so read-only view
    // rendering can never panic.
    let mut overflow_layouts = Vec::new();
    for para_idx in visible_non_overlay {
        if cache.cached_paragraph_layout(para_idx).is_none() {
            let info = cache.paragraph_info(para_idx).unwrap();
            let body = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let projected =
                project_paragraph_with_mode(&body, geometry.layout_key.projection_mode());
            let layout = match geometry.constraint {
                LayoutConstraint::Vertical { rows_per_col } => place_vertical_projected_with_ruby(
                    &projected,
                    rows_per_col,
                    &DEFAULT_TYPESET_POLICY,
                    geometry.layout_key.ruby_font_scale(),
                ),
                LayoutConstraint::Horizontal { max_width } => {
                    let mut dyn_measurer = DynMeasurer(measurer);
                    place_horizontal_projected_with_ruby(
                        &projected,
                        HorizontalLayoutSpec {
                            max_width,
                            font_family: typography.family,
                            font_size_px: typography.font_size_px,
                            font_weight: typography.weight_level,
                        },
                        &DEFAULT_TYPESET_POLICY,
                        &mut dyn_measurer,
                        geometry.layout_key.ruby_font_scale(),
                    )
                }
            };
            overflow_layouts.push((para_idx, layout));
        }
    }

    let cursor = match cursor_cross {
        PreparedCursor::Vertical { row, .. } => PreparedCursor::Vertical {
            col: cursor_unit,
            row,
        },
        PreparedCursor::Horizontal { x, .. } => PreparedCursor::Horizontal {
            line: cursor_unit,
            x,
        },
    };
    let selection = if input.inline.is_some() {
        None
    } else {
        buf.selection_range().map(|(start, end)| start..end)
    };

    PreparedWindow {
        body_rect: input.body_rect,
        bounds: geometry.bounds,
        typography,
        visible_units: start_unit..=end_unit,
        first_para_idx: first.para_idx,
        cursor,
        overlay,
        overflow_layouts,
        selection,
    }
}
