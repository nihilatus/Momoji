use crate::kernel::{RectF, WriterFontFamily, WritingDirection};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::writer_view::STATUS_BAR_HEIGHT;

/// Phase 4A split-screen constants: title bar height and divider thickness.
pub const SPLIT_TITLE_HEIGHT: f32 = 34.0;
pub const SPLIT_DIVIDER_THICKNESS: f32 = 3.0;

/// Geometry of the two split panes in logical coordinates. Pane rects
/// exclude the global status bar strip at the bottom of the screen and
/// exclude the 3px divider between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitGeometry {
    pub primary: RectF,
    pub secondary: RectF,
    pub divider: RectF,
    /// True when panes sit side by side (vertical divider).
    pub vertical_divider: bool,
}

impl SplitGeometry {
    pub fn pane_rect(self, primary: bool) -> RectF {
        if primary {
            self.primary
        } else {
            self.secondary
        }
    }

    pub fn title_rect(self, primary: bool) -> RectF {
        let r = self.pane_rect(primary);
        RectF::new(r.left, r.top, r.right, r.top + SPLIT_TITLE_HEIGHT)
    }
}

/// Computes split geometry per Phase 4A rules:
/// - Landscape logical screen (`w >= h`) or vertical-RL writing: side-by-side
///   panes. Vertical-RL places Primary on the right / Secondary on the left
///   (right-to-left reading flow); horizontal places Primary left.
/// - Portrait logical screen with horizontal writing: stacked panes,
///   Primary on top, Secondary below.
pub fn compute_split_geometry(
    logical_w: usize,
    logical_h: usize,
    direction: WritingDirection,
) -> SplitGeometry {
    let w = logical_w as f32;
    let avail_h = (logical_h as f32 - STATUS_BAR_HEIGHT).max(0.0);
    let side_by_side = logical_w >= logical_h || direction == WritingDirection::VerticalRl;
    if side_by_side {
        let first_w = ((logical_w as f32 - SPLIT_DIVIDER_THICKNESS) * 0.5)
            .floor()
            .max(0.0);
        let divider = RectF::new(first_w, 0.0, first_w + SPLIT_DIVIDER_THICKNESS, avail_h);
        let left = RectF::new(0.0, 0.0, first_w, avail_h);
        let right = RectF::new(first_w + SPLIT_DIVIDER_THICKNESS, 0.0, w, avail_h);
        let (primary, secondary) = if direction == WritingDirection::VerticalRl {
            (right, left)
        } else {
            (left, right)
        };
        SplitGeometry {
            primary,
            secondary,
            divider,
            vertical_divider: true,
        }
    } else {
        let first_h = ((avail_h - SPLIT_DIVIDER_THICKNESS) * 0.5).floor().max(0.0);
        let divider = RectF::new(0.0, first_h, w, first_h + SPLIT_DIVIDER_THICKNESS);
        let top = RectF::new(0.0, 0.0, w, first_h);
        let bottom = RectF::new(0.0, first_h + SPLIT_DIVIDER_THICKNESS, w, avail_h);
        SplitGeometry {
            primary: top,
            secondary: bottom,
            divider,
            vertical_divider: false,
        }
    }
}

/// Draws a pane title bar: active = solid black with white text, inactive =
/// white with a black frame and black text. Pure black/white only, per the
/// Phase 4A high-contrast e-ink rules.
pub fn render_split_title_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    active: bool,
    label: &str,
) {
    let title = RectF::new(
        rect.left,
        rect.top,
        rect.right,
        rect.top + SPLIT_TITLE_HEIGHT,
    );
    if active {
        canvas.fill_rect(title, 0x00);
        canvas.stroke_rect(title, 3.0, 0x00);
    } else {
        canvas.fill_rect(title, 0xFF);
        canvas.stroke_rect(title, 3.0, 0x00);
    }
    let fg = if active { 0xFF } else { 0x00 };
    let clip = RectF::new(
        title.left + 10.0,
        title.top,
        title.right - 10.0,
        title.bottom,
    );
    let baseline_y = title.center_y() + 7.0;
    fonts.draw_text(
        canvas,
        label,
        clip.left,
        baseline_y,
        TextStyle::new(
            WriterFontFamily::Gothic,
            20.0,
            if active { 2 } else { 0 },
            fg,
        ),
        Some(clip),
    );
}
