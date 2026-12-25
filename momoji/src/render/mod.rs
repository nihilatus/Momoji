pub mod canvas;
pub mod dirty_rect;
pub mod font;

pub use canvas::{logical_to_native_touch, native_touch_to_logical, AlphaBitmapBlit, GrayCanvas};
pub use dirty_rect::plan_dirty_rects;
pub use font::{SwashFontEngine, TextStyle, VerticalGlyphSpec};

#[cfg(test)]
mod tests;
