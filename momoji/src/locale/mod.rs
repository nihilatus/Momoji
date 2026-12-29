//! - **Layer**: Layer 1（編譯期靜態 UI 文案表）
//! - **唯一職責**: 集中所有面向使用者的靜態文案常數與純格式化函式；透過 `pub use ja as active;` 提供單一編譯期語系切換點。
//! - **禁止事項**: 零 I/O、零可變全域狀態、零外部 crate、僅依賴 `kernel`。
//! - **擴充接縫**: 新增語言只需新增語系子模組（如 `zh_tw/`）並切換 `pub use` 別名。

pub mod ja;
pub use ja as active;

#[cfg(test)]
mod tests;
