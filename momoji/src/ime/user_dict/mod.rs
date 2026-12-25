mod learning;
mod tsv;

pub use tsv::{normalize_reading_to_hiragana, DEFAULT_USER_DICT_TEMPLATE};

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(super) const MAX_LEARNING_ENTRIES: usize = 12_000;
pub(super) const MAX_BIGRAM_ENTRIES: usize = 3_000;
pub(super) const MAX_BIGRAM_CONTEXT_CHARS: usize = 32;
pub(super) const BASE_LEARNING_BOOST: i32 = 2600;
pub(super) const PER_HIT_BOOST: i32 = 350;
pub(super) const MAX_HIT_BONUS_STEPS: i32 = 8;
pub(super) const BASE_BIGRAM_BOOST: i32 = 1600;
pub(super) const BIGRAM_PER_HIT_BOOST: i32 = 250;
pub(super) const BIGRAM_MAX_HIT_STEPS: i32 = 6;
pub(super) const BIGRAM_RECENCY_BONUS: i32 = 200;
pub(super) const USER_DICT_DEFAULT_COST: i32 = 2400;
pub(crate) const MOZC_POS_GENERAL_NOUN: usize = 1851;
pub(crate) const LEARNED_OOV_BASE_COST: i32 = 4200;
pub(super) const MOZC_POS_SAHEN_NOUN: usize = 1841;
pub(super) const MOZC_POS_PROPER_NOUN: usize = 1920;
pub(super) const MOZC_POS_PERSON_NAME: usize = 1921;
pub(super) const MOZC_POS_PLACE_NAME: usize = 1924;
pub(super) const MOZC_POS_ORGANIZATION: usize = 1929;
pub(super) const MOZC_POS_NA_ADJECTIVE: usize = 1931;
pub(super) const MOZC_POS_ADVERB: usize = 12;
pub(super) const MOZC_POS_INTERJECTION: usize = 2591;
pub(crate) const MOZC_POS_PERSON_SUFFIX: usize = 1999;
pub(crate) const MOZC_POS_NUMBER_ARABIC: usize = 2044;
pub(crate) const MOZC_POS_NUMBER_KANJI: usize = 2046;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserWordEntry {
    pub yomi: String,
    pub surface: String,
    pub pos_label: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct LearnedEntry {
    pub(super) surface: String,
    pub(super) count: i32,
    pub(super) last_seq: u64,
}

/// Point-in-time snapshot of the learned-frequency state, taken on the
/// main thread and written by the background save worker. `Ready`
/// captures the exact bytes `flush_learning_now` would write plus the
/// [`UserDictionaryStore`] revision they belong to.
#[derive(Debug)]
pub enum LearningSaveSnapshot {
    Clean,
    NoBackingFile,
    Ready {
        revision: u64,
        unigram: Option<(PathBuf, Vec<u8>)>,
        bigram: Option<(PathBuf, Vec<u8>)>,
    },
}

pub struct UserDictionaryStore {
    pub(super) learning_revision: u64,
    pub(super) learning_file: Option<PathBuf>,
    pub(super) bigram_file: Option<PathBuf>,
    pub(super) user_dict_file: Option<PathBuf>,
    pub(super) sequence_counter: u64,
    /// Learned frequencies keyed by normalized reading (`yomi`); each
    /// bucket holds one entry per distinct surface. `learned_count`
    /// tracks the total entry count across buckets (the capacity limit
    /// applies to entries, not buckets).
    pub(super) learned: HashMap<String, Vec<LearnedEntry>>,
    pub(super) learned_count: usize,
    pub(super) max_learned_yomi_chars: usize,
    /// Contextual bigram learning keyed by normalized reading (`norm_yomi`),
    /// storing `(prev_context, stat)` pairs for zero-allocation O(1) lookup.
    pub(super) learned_bigrams: HashMap<String, Vec<(String, LearnedEntry)>>,
    pub(super) bigram_count: usize,
    pub(super) user_words_by_yomi: HashMap<String, Vec<UserWordEntry>>,
    pub(super) total_user_words: usize,
    pub(super) max_user_yomi_chars: usize,
    pub(super) unigram_dirty: bool,
    pub(super) bigram_dirty: bool,
    pub(super) learning_dirty: bool,
    pub(super) learning_dirty_at: Option<Instant>,
}

impl UserDictionaryStore {
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            learning_revision: 0,
            learning_file: None,
            bigram_file: None,
            user_dict_file: None,
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            learned_count: 0,
            max_learned_yomi_chars: 0,
            learned_bigrams: HashMap::with_capacity(128),
            bigram_count: 0,
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
            max_user_yomi_chars: 0,
            unigram_dirty: false,
            bigram_dirty: false,
            learning_dirty: false,
            learning_dirty_at: None,
        }
    }

    pub fn open(dict_dir: &Path) -> Self {
        let _ = fs::create_dir_all(dict_dir);
        let user_dict_file = dict_dir.join("user_dict.tsv");
        if !user_dict_file.exists() {
            let _ = crate::sys_util::write_atomic_with(&user_dict_file, |file| {
                file.write_all(DEFAULT_USER_DICT_TEMPLATE.as_bytes())
            });
        }
        let learning_file = dict_dir.join("learned_freq.tsv");
        let bigram_file = dict_dir.join("learned_bigram.tsv");
        let mut store = Self {
            learning_revision: 0,
            learning_file: Some(learning_file),
            bigram_file: Some(bigram_file),
            user_dict_file: Some(user_dict_file),
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            learned_count: 0,
            max_learned_yomi_chars: 0,
            learned_bigrams: HashMap::with_capacity(128),
            bigram_count: 0,
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
            max_user_yomi_chars: 0,
            unigram_dirty: false,
            bigram_dirty: false,
            learning_dirty: false,
            learning_dirty_at: None,
        };
        store.reload_from_disk();
        store
    }

    pub fn user_word_count(&self) -> usize {
        self.total_user_words
    }

    pub fn learned_count(&self) -> usize {
        self.learned_count
    }

    pub fn bigram_count(&self) -> usize {
        self.bigram_count
    }

    pub fn is_learning_dirty(&self) -> bool {
        self.learning_dirty
    }

    pub fn learning_dirty_since(&self) -> Option<Instant> {
        self.learning_dirty_at
    }

    pub fn learning_revision(&self) -> u64 {
        self.learning_revision
    }

    pub fn reload_user_dict(&mut self) -> usize {
        let Some(path) = self.user_dict_file.clone() else {
            return self.total_user_words;
        };
        if let Ok(content) = fs::read_to_string(&path) {
            self.import_user_tsv(&content, true);
        }
        self.total_user_words
    }

    pub fn reload_from_disk(&mut self) {
        self.learning_revision = self.learning_revision.wrapping_add(1);
        if let Some(ref path) = self.user_dict_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.import_user_tsv(&content, true);
            }
        }
        if let Some(ref path) = self.learning_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.load_learned_tsv(&content);
            }
        }
        if let Some(ref path) = self.bigram_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.load_bigram_tsv(&content);
            }
        }
        if !self.unigram_dirty && !self.bigram_dirty {
            self.clear_learning_dirty();
        }
    }

    pub(super) fn clear_learning_dirty(&mut self) {
        self.unigram_dirty = false;
        self.bigram_dirty = false;
        self.learning_dirty = false;
        self.learning_dirty_at = None;
    }
}

impl Drop for UserDictionaryStore {
    fn drop(&mut self) {
        if self.learning_dirty {
            if let Err(err) = self.flush_learning_now() {
                eprintln!("[user_dict] Failed to flush learning file on drop: {}", err);
            }
        }
    }
}

#[cfg(test)]
mod tests;
