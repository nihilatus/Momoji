//! - **Layer**: Layer 3（邏輯畫布與字型描畫引擎）
//! - **唯一職責**: 提供 `GrayCanvas`、嚴格互逆之邏輯↔原生座標變換、髒矩形規劃與 `SwashFontEngine`（實作 `kernel::TextMeasurer`）。
//! - **禁止事項**: 禁止文件排版、禁止 widget 版面定義、禁止 ioctl、禁止依賴 `config`／`writer` 與可變全域狀態。
//! - **擴充接縫**: 未來振假名縮放字級／小字描畫直接透過 `TextStyle` 呼叫 `SwashFontEngine`。

pub mod canvas;
pub mod dirty_rect;
pub mod font;

pub use canvas::{logical_to_native_touch, native_touch_to_logical, AlphaBitmapBlit, GrayCanvas};
pub use dirty_rect::plan_dirty_rects;
pub use font::{SwashFontEngine, TextStyle, VerticalGlyphSpec};

#[cfg(test)]
mod tests;
