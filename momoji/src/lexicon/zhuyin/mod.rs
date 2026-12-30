//! Offline Mandarin Zhuyin (Bopomofo) reverse-lookup engine (`MMZY` v1).
//!
//! Maps Taiwanese Daqian keystrokes (with tones) through a compact `mmap`
//! index to Japanese kanji-skeleton word hits, including okurigana words.

mod daqian;
mod store;
mod syllable;

pub use daqian::{map_daqian_key, DaqianComposer, DaqianKeyKind, MAX_COMPOSER_SYLLABLES};
pub use store::{ZhuyinHit, ZhuyinStore, ZHUYIN_FLAG_HAS_OKURIGANA, ZHUYIN_FLAG_IN_LEXICON};
pub use syllable::{
    format_zhuyin, is_cjk_ideograph, is_valid_base_syllable, kanji_skeleton, pack_base_syllable,
    pack_syllable_key, parse_zhuyin_str, unpack_base_syllable, ZhuyinSyllable,
};

#[cfg(test)]
mod tests;
