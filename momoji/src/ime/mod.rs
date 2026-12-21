pub mod controller;
pub mod homophone_notes;
pub mod key_layout;
pub mod mozc_dict;
pub mod number_rewriter;
pub mod romaji;
pub mod single_kanji;
pub mod suffix_supp;
pub mod user_dict;
pub mod viterbi;

pub use controller::{
    ImeKeyOutcome, ImePhase, ImePrefs, ImeRenderState, JapaneseImeController, WritingDirection,
};
pub use key_layout::{
    HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
};
pub use mozc_dict::{EmptyKkcDictionary, KkcDictionary, MozcMmapDictionary};
pub use user_dict::{LearningSaveSnapshot, UserDictionaryStore};
pub use viterbi::{KkcCandidate, ViterbiKkcEngine};

#[cfg(test)]
mod tests;
