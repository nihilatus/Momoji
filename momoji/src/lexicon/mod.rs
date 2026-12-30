//! - **Layer**: Layer 3（離線詞意／同義詞／同音短註／注音反查引擎）
//! - **唯一職責**: 提供唯讀 `LexiconQuery` 介面、選填 `MMLX` v2 mmap 辭典（`store.rs`）、選填 `MMZY` v1 注音反查索引（`zhuyin/`）與靜態同音短註表（`homophone/`）。
//! - **禁止事項**: 嚴禁依賴 `ime`（即使在測試內）、無 UI、禁止可變全域狀態（僅允許唯讀 `OnceLock<T>`）。
//! - **擴充接縫**: 離線字典與注音反查 UI 直接經 `CompositeLexicon` 組合 `LexiconStore`、`ZhuyinStore` 與 `StaticHomophoneLexicon`。

pub mod homophone;
pub mod model;
pub mod store;
pub mod zhuyin;

pub use homophone::{
    lookup_homophone_note, lookup_homophone_note_with_comment, static_homophone_entries,
};
pub use model::{
    CompositeLexicon, LexiconEntry, LexiconQuery, NoopLexicon, StaticHomophoneLexicon,
    SynonymGroup, SynonymMember,
};
pub use store::LexiconStore;
pub use zhuyin::ZhuyinStore;
