//! Consolidated vertical/horizontal layout core, blocked paragraph index,
//! bounded paragraph-layout LRU, and visual cursor movement.

mod annotation;
mod cache;
mod cursor;
mod horizontal;
mod index;
mod index_edit;
mod model;
mod vertical;

#[cfg(test)]
mod tests;

pub use cache::PaneLayoutCache;
pub(crate) use cursor::{horizontal_stop_at, vertical_stop_at};
pub use cursor::{
    move_cursor_in_projected_horizontal, move_cursor_in_projected_vertical,
    HorizontalCursorMoveArgs,
};
pub(crate) use horizontal::DynMeasurer;
pub use horizontal::{
    measure_horizontal_paragraph_units, measure_horizontal_paragraph_units_with_policy,
    measure_horizontal_projected_units_with_measurer, place_horizontal, place_horizontal_paragraph,
    place_horizontal_paragraph_with_policy, place_horizontal_projected_with_measurer,
    place_horizontal_projected_with_ruby, place_horizontal_with_policy,
};
pub use model::{
    AnnotationTrack, CursorMoveDirection, HorizontalClusterStop, HorizontalLayoutSpec,
    HorizontalPlacement, LayoutKey, LayoutParaIdx, ParagraphInfo, ParagraphLayout, ParagraphPlaced,
    PhantomDeletionGap, PhantomLayoutView, PlacedHorizontalChar, PlacedHorizontalItem,
    PlacedRubyAnnotation, PlacedVerticalChar, PlacedVerticalItem, UnitParaLocation,
    VerticalClusterStop, VerticalPlacement, ViewportAnchor, DEFAULT_RUBY_FONT_SCALE,
    DEFAULT_RUBY_SCALE_PERMILLE,
};
pub use vertical::{
    measure_vertical_paragraph_units, measure_vertical_paragraph_units_with_policy,
    measure_vertical_projected_units_with_policy, place_vertical, place_vertical_paragraph,
    place_vertical_paragraph_with_policy, place_vertical_projected_with_policy,
    place_vertical_projected_with_ruby, place_vertical_with_policy,
};

#[cfg(test)]
pub use tests::{move_cursor_horizontal, move_cursor_vertical_rl};
