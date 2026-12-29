//! - **Layer**: Layer 3（日文轉換核心）
//! - **唯一職責**: 提供無 UI 的 Romaji 狀態機、Mozc mmap 辭典（`KDMD`／`KDCN`）、Viterbi／A* 轉換與使用者辭典／學習字頻。
//! - **禁止事項**: 禁止依賴 `lexicon`／`writer`／`ui`、禁止快取 `ImePrefs`、禁止直接編輯原稿或排程存檔、禁止可變全域狀態（僅允許唯讀 `OnceLock<T>`）。
//! - **擴充接縫**: 候選詞附註經 `notes::CandidateNoteProvider` 由 `app/lexicon_adapter.rs` 注入。

pub(crate) mod controller;
pub(crate) mod key_layout;
pub mod mozc_dict;
pub(crate) mod notes;
pub(crate) mod number_rewriter;
pub(crate) mod romaji;
pub(crate) mod single_kanji;
pub(crate) mod suffix_supp;
pub mod user_dict;
pub(crate) mod viterbi;

pub use crate::kernel::{
    CommittedClause, CommittedConversion, CommittedMorpheme, ImeCandidate, ImeEngine,
    ImeKeyOutcome, ImeLearningStore, ImePhase, ImeRenderState, LearningSaveTask,
};
pub use controller::JapaneseImeController;
pub use mozc_dict::{
    load_dictionary, validate_required_assets, EmptyKkcDictionary, KkcDictionary,
    MozcMmapDictionary,
};
pub use notes::{CandidateNoteProvider, NoopNoteProvider};
pub use user_dict::UserDictionaryStore;
pub use viterbi::{KkcCandidate, ViterbiKkcEngine};

#[cfg(test)]
mod tests;
