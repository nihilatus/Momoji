pub mod canvas;
pub mod dirty_rect;
pub mod font;

pub use canvas::{logical_to_native_touch, native_touch_to_logical, GrayCanvas, RectF};
pub use dirty_rect::plan_dirty_rects;
pub use font::SwashFontEngine;

#[cfg(test)]
mod tests;
