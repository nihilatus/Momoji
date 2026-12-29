mod overlay;
mod prepare;
mod window;

use crate::kernel::{RectF, WriterFontFamily, WritingDirection};
use crate::writer::cjk_rules::{
    page_step_next, page_step_prev, TypesetMetrics, TypesetProfile, DEFAULT_TYPESET_METRICS,
    HORIZONTAL_FIRST_LINE_BASELINE_RATIO, TYPESET_PROFILE_JA, VERTICAL_FIRST_COL_RIGHT_INSET_RATIO,
};
use crate::writer::layout::{
    LayoutKey, PaneLayoutCache, ViewportAnchor, DEFAULT_RUBY_SCALE_PERMILLE,
};

pub use overlay::{
    InlineOverlayInput, ParagraphPatch, SubParagraph, TransientOverlay, TransientOverlayRequest,
};
pub use prepare::{prepare_visible_window, PreparedCursor, PreparedWindow, WindowPrepInput};
use window::{has_manual_mode, resolve_manual_start_unit};
pub use window::{
    resolve_cached_start_unit, virtual_para_start_unit, virtual_total_units, virtual_unit_to_para,
    AutoFollowTarget,
};

/// Shared page margins around a writer body rect so layout preparation
/// (`writer/viewport`) and view rendering (`ui/writer_view`) derive
/// identical `rows_per_col` / `max_width` constraints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyInsets {
    pub horizontal: f32,
    pub top: f32,
    pub bottom: f32,
}

impl BodyInsets {
    pub const DEFAULT: Self = Self {
        horizontal: 72.0,
        top: 64.0,
        bottom: 48.0,
    };

    pub fn text_bounds(self, body_rect: RectF) -> RectF {
        RectF::new(
            body_rect.left + self.horizontal,
            body_rect.top + self.top,
            body_rect.right - self.horizontal,
            body_rect.bottom - self.bottom,
        )
    }

    /// Rows per column for vertical layout under the default metrics.
    pub fn vertical_rows_per_col(self, bounds_height: f32, font_size_px: f32) -> usize {
        self.vertical_rows_per_col_with_metrics(
            bounds_height,
            font_size_px,
            &DEFAULT_TYPESET_METRICS,
        )
    }

    /// Rows per column for vertical layout under `metrics`.
    /// At large font sizes, when the geometric slack below the last
    /// in-bounds row plus the bottom margin cannot fit one more cell,
    /// one row is reserved so a hanging punctuation mark (placed one
    /// row past the last in-bounds row) stays inside the body bounds
    /// instead of being clipped. Font sizes up to 48px always keep the
    /// unadjusted geometric row count (`floor(bounds_height / cell_step_y).max(1)`).
    pub fn vertical_rows_per_col_with_metrics(
        self,
        bounds_height: f32,
        font_size_px: f32,
        metrics: &TypesetMetrics,
    ) -> usize {
        let cell_step_y = font_size_px * metrics.vertical_cell_step_ratio;
        let rows = ((bounds_height / cell_step_y).floor().max(1.0)) as usize;
        let bottom_slack = (bounds_height - rows as f32 * cell_step_y) + self.bottom;
        if font_size_px > 48.0 && bottom_slack < cell_step_y {
            rows.saturating_sub(1).max(1)
        } else {
            rows
        }
    }
}

/// Shared vertical column center X coordinate inside `bounds` under default metrics, keeping
/// column 0's right-side ruby track (`[+0.56*S, +1.01*S]`) strictly inside `body_rect`.
pub fn vertical_col_center_x(bounds_right: f32, vis_col: usize, font_size_px: f32) -> f32 {
    vertical_col_center_x_with_metrics(
        bounds_right,
        vis_col,
        font_size_px,
        &DEFAULT_TYPESET_METRICS,
    )
}

/// Shared vertical column center X coordinate inside `bounds` under `metrics`.
pub fn vertical_col_center_x_with_metrics(
    bounds_right: f32,
    vis_col: usize,
    font_size_px: f32,
    metrics: &TypesetMetrics,
) -> f32 {
    let col_step_x = font_size_px * metrics.vertical_col_step_ratio;
    bounds_right
        - (vis_col as f32) * col_step_x
        - font_size_px * VERTICAL_FIRST_COL_RIGHT_INSET_RATIO
}

/// Shared horizontal line baseline Y coordinate inside `bounds` under default metrics, keeping
/// line 0's top-side ruby headroom (`[-1.43*S, -0.98*S]`) strictly inside `body_rect`.
pub fn horizontal_line_baseline_y(bounds_top: f32, vis_line: usize, font_size_px: f32) -> f32 {
    horizontal_line_baseline_y_with_metrics(
        bounds_top,
        vis_line,
        font_size_px,
        &DEFAULT_TYPESET_METRICS,
    )
}

/// Shared horizontal line baseline Y coordinate inside `bounds` under `metrics`.
pub fn horizontal_line_baseline_y_with_metrics(
    bounds_top: f32,
    vis_line: usize,
    font_size_px: f32,
    metrics: &TypesetMetrics,
) -> f32 {
    let line_step_y = font_size_px * metrics.horizontal_line_step_ratio;
    bounds_top
        + (vis_line as f32) * line_step_y
        + font_size_px * HORIZONTAL_FIRST_LINE_BASELINE_RATIO
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WriterTypography {
    pub direction: WritingDirection,
    pub family: WriterFontFamily,
    pub font_size_px: f32,
    pub weight_level: i8,
    pub ruby_scale_permille: u16,
    pub profile: TypesetProfile,
}

impl WriterTypography {
    pub const fn new(
        direction: WritingDirection,
        family: WriterFontFamily,
        font_size_px: f32,
        weight_level: i8,
    ) -> Self {
        Self {
            direction,
            family,
            font_size_px,
            weight_level,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: TYPESET_PROFILE_JA,
        }
    }

    pub const fn with_profile(mut self, profile: TypesetProfile) -> Self {
        self.profile = profile;
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub enum LayoutConstraint {
    Vertical { rows_per_col: usize },
    Horizontal { max_width: f32 },
}

#[derive(Debug, Clone, Copy)]
pub struct BodyGeometry {
    pub bounds: RectF,
    pub rows_per_col: usize,
    pub max_width: f32,
    pub units_per_page: usize,
    pub layout_key: LayoutKey,
    pub constraint: LayoutConstraint,
}

impl BodyGeometry {
    pub fn compute(body_rect: RectF, typography: WriterTypography, insets: BodyInsets) -> Self {
        let metrics = &typography.profile.metrics;
        let bounds = insets.text_bounds(body_rect);
        let rows_per_col = insets.vertical_rows_per_col_with_metrics(
            bounds.bottom - bounds.top,
            typography.font_size_px,
            metrics,
        );
        let max_width = (bounds.right - bounds.left).max(typography.font_size_px);
        let (units_per_page, layout_key, constraint) = match typography.direction {
            WritingDirection::VerticalRl => {
                let col_step_x = typography.font_size_px * metrics.vertical_col_step_ratio;
                let cols = ((bounds.right - bounds.left) / col_step_x).floor().max(1.0) as usize;
                (
                    cols,
                    LayoutKey::vertical(rows_per_col)
                        .with_ruby_scale_permille(typography.ruby_scale_permille)
                        .with_policy(typography.profile.policy),
                    LayoutConstraint::Vertical { rows_per_col },
                )
            }
            WritingDirection::Horizontal => {
                let line_step_y = typography.font_size_px * metrics.horizontal_line_step_ratio;
                let lines = ((bounds.bottom - bounds.top) / line_step_y)
                    .floor()
                    .max(1.0) as usize;
                (
                    lines,
                    LayoutKey::horizontal(
                        max_width,
                        typography.family,
                        typography.font_size_px,
                        typography.weight_level,
                    )
                    .with_ruby_scale_permille(typography.ruby_scale_permille)
                    .with_policy(typography.profile.policy),
                    LayoutConstraint::Horizontal { max_width },
                )
            }
        };
        Self {
            bounds,
            rows_per_col,
            max_width,
            units_per_page,
            layout_key,
            constraint,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowAnchor {
    pub index_epoch: u64,
    pub layout_key: Option<LayoutKey>,
    pub units_per_page: usize,
    pub anchor: ViewportAnchor,
}

pub fn max_carry_units_for_page(units_per_page: usize) -> usize {
    units_per_page / 5
}

pub struct WriterViewport {
    manual_start_unit: Option<usize>,
    last_total_units: usize,
    last_units_per_page: usize,
    last_cursor_start_unit: usize,
    last_displayed_start_unit: usize,
    last_rows_per_col: usize,
    last_horizontal_max_width: f32,
    manual_anchor: Option<ViewportAnchor>,
    pending_manual_unit: Option<usize>,
    follow_anchor: Option<FollowAnchor>,
}

impl Default for WriterViewport {
    fn default() -> Self {
        Self {
            manual_start_unit: None,
            last_total_units: 1,
            last_units_per_page: 1,
            last_cursor_start_unit: 0,
            last_displayed_start_unit: 0,
            last_rows_per_col: 18,
            last_horizontal_max_width: 900.0,
            manual_anchor: None,
            pending_manual_unit: None,
            follow_anchor: None,
        }
    }
}

impl WriterViewport {
    pub fn manual_start_unit(&self) -> Option<usize> {
        self.manual_start_unit
    }

    pub fn displayed_start_unit(&self) -> usize {
        self.last_displayed_start_unit
    }

    pub fn units_per_page(&self) -> usize {
        self.last_units_per_page
    }

    pub fn total_units(&self) -> usize {
        self.last_total_units
    }

    /// `(displayed_start_unit, units_per_page, total_units)` for pagination display/comparison.
    pub fn page_window(&self) -> (usize, usize, usize) {
        (
            self.last_displayed_start_unit,
            self.last_units_per_page,
            self.last_total_units,
        )
    }

    pub fn last_rows_per_col(&self) -> usize {
        self.last_rows_per_col
    }

    pub fn last_horizontal_max_width(&self) -> f32 {
        self.last_horizontal_max_width
    }

    #[cfg(test)]
    pub fn manual_anchor(&self) -> Option<ViewportAnchor> {
        self.manual_anchor
    }

    #[cfg(test)]
    pub fn follow_anchor(&self) -> Option<FollowAnchor> {
        self.follow_anchor
    }

    #[cfg(test)]
    pub fn seed_window_for_test(
        &mut self,
        units_per_page: usize,
        cursor_start_unit: usize,
        displayed_start_unit: usize,
        total_units: usize,
    ) {
        self.last_units_per_page = units_per_page;
        self.last_cursor_start_unit = cursor_start_unit;
        self.last_displayed_start_unit = displayed_start_unit;
        self.last_total_units = total_units;
    }

    pub fn is_browsing(&self) -> bool {
        self.manual_start_unit.is_some()
    }

    pub fn apply_layout_refinement(&mut self, cursor_start_unit: usize, cache: &PaneLayoutCache) {
        self.last_cursor_start_unit = cursor_start_unit;
        self.refresh_after_layout_refinement(cache);
    }

    pub fn page_prev(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_displayed_start_unit);
        let next = page_step_prev(cur, self.last_units_per_page);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        self.pending_manual_unit = Some(next);
        true
    }

    pub fn page_next(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_displayed_start_unit);
        let max_start = self
            .last_total_units
            .saturating_sub(self.last_units_per_page);
        if cur > max_start {
            return false;
        }
        let next = page_step_next(cur, self.last_units_per_page, self.last_total_units);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        self.pending_manual_unit = Some(next);
        true
    }

    pub fn reset_to_cursor(&mut self) -> bool {
        self.manual_anchor = None;
        self.pending_manual_unit = None;
        self.manual_start_unit.take().is_some()
    }

    pub fn clear_follow_anchor(&mut self) {
        self.follow_anchor = None;
    }

    pub fn set_manual_start_unit(&mut self, unit: usize) {
        self.manual_start_unit = Some(unit);
        self.pending_manual_unit = Some(unit);
        self.manual_anchor = None;
    }

    pub fn refresh_after_layout_refinement(&mut self, cache: &PaneLayoutCache) {
        let total_units = cache.total_units();
        self.last_total_units = total_units;
        let max_start = total_units.saturating_sub(self.last_units_per_page.max(1));
        if has_manual_mode(self) {
            if let Some(start) =
                resolve_manual_start_unit(self, cache, None, total_units, self.last_units_per_page)
            {
                self.last_displayed_start_unit = start;
                return;
            }
        }
        if let Some(mut saved) = self.follow_anchor {
            if saved.index_epoch == cache.index_epoch() {
                if let Some((start, resolved_anchor)) = cache.resolve_anchor(saved.anchor) {
                    saved.anchor = resolved_anchor;
                    self.follow_anchor = Some(saved);
                    self.last_displayed_start_unit = start.min(total_units.saturating_sub(1));
                    return;
                }
            }
            self.follow_anchor = None;
        }
        self.last_displayed_start_unit = self.last_cursor_start_unit.min(max_start);
    }
}
