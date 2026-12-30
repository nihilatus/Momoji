//! - **Layer**: Layer 3（離線詞意／同義詞／同音短註引擎）
//! - **唯一職責**: 提供唯讀 `LexiconQuery` 介面、選填 `MMLX` v2 `ByteBacking` mmap 儲存引擎（`store.rs`）與靜態同音短註表（`homophone/`）。
//! - **禁止事項**: 嚴禁依賴 `ime`（即使在測試內）、無 UI、禁止可變全域狀態（僅允許唯讀 `OnceLock<T>`）。
//! - **擴充接縫**: 離線字典查詢 UI 直接經 `CompositeLexicon` 組合 `LexiconStore::open_optional` 與 `StaticHomophoneLexicon`。

pub mod homophone;
pub mod model;
pub mod store;

pub use homophone::{
    lookup_homophone_note, lookup_homophone_note_with_comment, static_homophone_entries,
};
pub use model::{
    CompositeLexicon, LexiconEntry, LexiconQuery, NoopLexicon, StaticHomophoneLexicon,
    SynonymGroup, SynonymMember,
};
pub use store::LexiconStore;
