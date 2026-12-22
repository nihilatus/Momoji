use crate::ime::mozc_dict::{DictToken, PosRole};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_LEARNING_ENTRIES: usize = 12_000;
const MAX_BIGRAM_ENTRIES: usize = 3_000;
const MAX_BIGRAM_CONTEXT_CHARS: usize = 32;
const BASE_LEARNING_BOOST: i32 = 2600;
const PER_HIT_BOOST: i32 = 350;
const MAX_HIT_BONUS_STEPS: i32 = 8;
const BASE_BIGRAM_BOOST: i32 = 1600;
const BIGRAM_PER_HIT_BOOST: i32 = 250;
const BIGRAM_MAX_HIT_STEPS: i32 = 6;
const BIGRAM_RECENCY_BONUS: i32 = 200;
const USER_DICT_DEFAULT_COST: i32 = 2400;
pub(crate) const MOZC_POS_GENERAL_NOUN: usize = 1851;
pub(crate) const LEARNED_OOV_BASE_COST: i32 = 4200;
const MOZC_POS_SAHEN_NOUN: usize = 1841;
const MOZC_POS_PROPER_NOUN: usize = 1920;
const MOZC_POS_PERSON_NAME: usize = 1921;
const MOZC_POS_PLACE_NAME: usize = 1924;
const MOZC_POS_ORGANIZATION: usize = 1929;
const MOZC_POS_NA_ADJECTIVE: usize = 1931;
const MOZC_POS_ADVERB: usize = 12;
const MOZC_POS_INTERJECTION: usize = 2591;
pub(crate) const MOZC_POS_PERSON_SUFFIX: usize = 1999;
pub(crate) const MOZC_POS_NUMBER_ARABIC: usize = 2044;
pub(crate) const MOZC_POS_NUMBER_KANJI: usize = 2046;

pub const DEFAULT_USER_DICT_TEMPLATE: &str = "\
# Momoji ユーザー辞書 (Mozc / MS-IME 互換 UTF-8 TSV)
# 形式: 読み<TAB>単語<TAB>品詞(省略可)<TAB>コメント(省略可)
# 対応品詞: 名詞(既定), 人名, サ変名詞, 固有名詞, 地名, 組織, 形容動詞, 副詞, 感動詞, 接尾人名
# コメント欄は底欄の選字バー上に用法短註として表示されます。
# 例:
# あおい\t葵\t人名\t主人公・姉
# まどうしょ\t魔導書\t名詞\t禁書目録の原典
# でんか\t殿下\t接尾人名\t敬称
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserWordEntry {
    pub yomi: String,
    pub surface: String,
    pub pos_label: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone)]
struct LearnedEntry {
    surface: String,
    count: i32,
    last_seq: u64,
}

/// Zero-allocation normalization for the hot lookup paths: trims `raw` and
/// only allocates when it actually contains Katakana needing conversion.
/// Readings that are already Hiragana (the common case) borrow untouched.
fn normalize_reading_cow(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed
        .chars()
        .any(|ch| ('\u{30A1}'..='\u{30F6}').contains(&ch))
    {
        return Cow::Borrowed(trimmed);
    }
    Cow::Owned(
        trimmed
            .chars()
            .map(|ch| {
                if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
                    char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
                } else {
                    ch
                }
            })
            .collect(),
    )
}

pub fn normalize_reading_to_hiragana(raw: &str) -> String {
    normalize_reading_cow(raw).into_owned()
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
    learning_revision: u64,
    learning_file: Option<PathBuf>,
    bigram_file: Option<PathBuf>,
    user_dict_file: Option<PathBuf>,
    sequence_counter: u64,
    /// Learned frequencies keyed by normalized reading (`yomi`); each
    /// bucket holds one entry per distinct surface. `learned_count`
    /// tracks the total entry count across buckets (the capacity limit
    /// applies to entries, not buckets).
    learned: HashMap<String, Vec<LearnedEntry>>,
    learned_count: usize,
    max_learned_yomi_chars: usize,
    /// Contextual bigram learning keyed by normalized reading (`norm_yomi`),
    /// storing `(prev_context, stat)` pairs for zero-allocation O(1) lookup.
    learned_bigrams: HashMap<String, Vec<(String, LearnedEntry)>>,
    bigram_count: usize,
    user_words_by_yomi: HashMap<String, Vec<UserWordEntry>>,
    total_user_words: usize,
    max_user_yomi_chars: usize,
    unigram_dirty: bool,
    bigram_dirty: bool,
    learning_dirty: bool,
    learning_dirty_at: Option<Instant>,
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
                self.learned.clear();
                self.learned_count = 0;
                self.max_learned_yomi_chars = 0;
                self.sequence_counter = 0;
                self.learned
                    .reserve((content.len() / 40).min(MAX_LEARNING_ENTRIES));
                for line in content.lines() {
                    let mut parts = line.split('\t');
                    let Some(yomi) = parts.next() else { continue };
                    let Some(surface) = parts.next() else {
                        continue;
                    };
                    let Ok(count) = parts.next().unwrap_or("1").parse::<i32>() else {
                        continue;
                    };
                    let Ok(last_seq) = parts.next().unwrap_or("0").parse::<u64>() else {
                        continue;
                    };
                    if yomi.is_empty() || surface.is_empty() {
                        continue;
                    }
                    if last_seq > self.sequence_counter {
                        self.sequence_counter = last_seq;
                    }
                    // `yomi` is stored verbatim (the file is written from
                    // already-normalized readings), exactly like the
                    // previous flat `yomi\tsurface` key format. A repeated
                    // `(yomi, surface)` line overwrites the earlier stat,
                    // matching the old `HashMap::insert` semantics.
                    let count = count.clamp(1, 9999);
                    self.max_learned_yomi_chars =
                        self.max_learned_yomi_chars.max(yomi.chars().count());
                    let entries = self.learned.entry(yomi.to_string()).or_default();
                    if let Some(existing) = entries.iter_mut().find(|e| e.surface == surface) {
                        existing.count = count;
                        existing.last_seq = last_seq;
                    } else {
                        entries.push(LearnedEntry {
                            surface: surface.to_string(),
                            count,
                            last_seq,
                        });
                        self.learned_count += 1;
                    }
                }
                self.unigram_dirty = false;
            }
        }
        if let Some(ref path) = self.bigram_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.learned_bigrams.clear();
                self.bigram_count = 0;
                self.learned_bigrams
                    .reserve((content.len() / 56).min(MAX_BIGRAM_ENTRIES));
                for line in content.lines() {
                    let mut parts = line.split('\t');
                    let Some(prev_ctx) = parts.next() else {
                        continue;
                    };
                    let Some(yomi) = parts.next() else { continue };
                    let Some(surface) = parts.next() else {
                        continue;
                    };
                    let Ok(count) = parts.next().unwrap_or("1").parse::<i32>() else {
                        continue;
                    };
                    let Ok(last_seq) = parts.next().unwrap_or("0").parse::<u64>() else {
                        continue;
                    };
                    let prev_ctx = prev_ctx.trim();
                    if prev_ctx.is_empty()
                        || prev_ctx.chars().count() > MAX_BIGRAM_CONTEXT_CHARS
                        || yomi.is_empty()
                        || surface.is_empty()
                    {
                        continue;
                    }
                    if last_seq > self.sequence_counter {
                        self.sequence_counter = last_seq;
                    }
                    let count = count.clamp(1, 9999);
                    let entries = self.learned_bigrams.entry(yomi.to_string()).or_default();
                    if let Some((_, existing)) = entries
                        .iter_mut()
                        .find(|(ctx, e)| ctx == prev_ctx && e.surface == surface)
                    {
                        existing.count = count;
                        existing.last_seq = last_seq;
                    } else {
                        entries.push((
                            prev_ctx.to_string(),
                            LearnedEntry {
                                surface: surface.to_string(),
                                count,
                                last_seq,
                            },
                        ));
                        self.bigram_count += 1;
                    }
                }
                self.bigram_dirty = false;
            }
        }
        if !self.unigram_dirty && !self.bigram_dirty {
            self.clear_learning_dirty();
        }
    }

    pub fn record_selection(&mut self, yomi: &str, surface: &str) {
        let norm_yomi = normalize_reading_cow(yomi);
        if norm_yomi.is_empty() || surface.is_empty() {
            return;
        }
        self.max_learned_yomi_chars = self.max_learned_yomi_chars.max(norm_yomi.chars().count());
        self.sequence_counter += 1;
        let seq = self.sequence_counter;
        let mut updated = false;
        if let Some(entries) = self.learned.get_mut(norm_yomi.as_ref()) {
            if let Some(existing) = entries.iter_mut().find(|e| e.surface == surface) {
                existing.count = (existing.count + 1).min(9999);
                existing.last_seq = seq;
                updated = true;
            }
        }
        if !updated {
            if self.learned_count >= MAX_LEARNING_ENTRIES {
                self.evict_oldest_learned();
            }
            let entries = self.learned.entry(norm_yomi.into_owned()).or_default();
            entries.push(LearnedEntry {
                surface: surface.to_string(),
                count: 1,
                last_seq: seq,
            });
            self.learned_count += 1;
        }

        self.unigram_dirty = true;
        self.learning_dirty = true;
        self.learning_revision = self.learning_revision.wrapping_add(1);
        if self.learning_dirty_at.is_none() {
            self.learning_dirty_at = Some(Instant::now());
        }
    }

    pub fn record_bigram_selection(&mut self, prev_context: &str, yomi: &str, surface: &str) {
        let prev_ctx = prev_context.trim();
        let norm_yomi = normalize_reading_cow(yomi);
        if prev_ctx.is_empty()
            || prev_ctx.chars().count() > MAX_BIGRAM_CONTEXT_CHARS
            || prev_ctx.contains(['\t', '\n', '\r'])
            || norm_yomi.is_empty()
            || norm_yomi.contains(['\t', '\n', '\r'])
            || surface.is_empty()
            || surface.contains(['\t', '\n', '\r'])
        {
            return;
        }
        self.sequence_counter += 1;
        let seq = self.sequence_counter;
        let mut updated = false;
        if let Some(entries) = self.learned_bigrams.get_mut(norm_yomi.as_ref()) {
            if let Some((_, existing)) = entries
                .iter_mut()
                .find(|(ctx, e)| ctx == prev_ctx && e.surface == surface)
            {
                existing.count = (existing.count + 1).min(9999);
                existing.last_seq = seq;
                updated = true;
            }
        }
        if !updated {
            if self.bigram_count >= MAX_BIGRAM_ENTRIES {
                self.evict_oldest_bigrams();
            }
            let entries = self
                .learned_bigrams
                .entry(norm_yomi.into_owned())
                .or_default();
            entries.push((
                prev_ctx.to_string(),
                LearnedEntry {
                    surface: surface.to_string(),
                    count: 1,
                    last_seq: seq,
                },
            ));
            self.bigram_count += 1;
        }

        self.bigram_dirty = true;
        self.learning_dirty = true;
        self.learning_revision = self.learning_revision.wrapping_add(1);
        if self.learning_dirty_at.is_none() {
            self.learning_dirty_at = Some(Instant::now());
        }
    }

    /// Writes every learned entry as `{yomi}\t{surface}\t{count}\t{last_seq}\n`.
    fn write_learned_entries(&self, w: &mut impl Write) -> io::Result<()> {
        for (yomi, entries) in &self.learned {
            for entry in entries {
                writeln!(
                    w,
                    "{}\t{}\t{}\t{}",
                    yomi, entry.surface, entry.count, entry.last_seq
                )?;
            }
        }
        Ok(())
    }

    /// Writes every learned bigram as `{prev_context}\t{yomi}\t{surface}\t{count}\t{last_seq}\n`.
    fn write_bigram_entries(&self, w: &mut impl Write) -> io::Result<()> {
        for (yomi, entries) in &self.learned_bigrams {
            for (prev_ctx, entry) in entries {
                writeln!(
                    w,
                    "{}\t{}\t{}\t{}\t{}",
                    prev_ctx, yomi, entry.surface, entry.count, entry.last_seq
                )?;
            }
        }
        Ok(())
    }

    /// 学習データを原子的にディスクへ書き出す（手動保存・原稿切替・終了前用）
    pub fn flush_learning_now(&mut self) -> io::Result<()> {
        if !self.learning_dirty {
            return Ok(());
        }
        if self.learning_file.is_none() && self.bigram_file.is_none() {
            self.clear_learning_dirty();
            return Ok(());
        }

        if self.unigram_dirty {
            if let Some(path) = self.learning_file.clone() {
                crate::sys_util::write_atomic_with(&path, |file| {
                    let mut writer = BufWriter::new(file);
                    self.write_learned_entries(&mut writer)?;
                    writer.flush()
                })
                .map_err(|err| {
                    io::Error::new(err.kind(), format!("{}: {}", path.display(), err))
                })?;
            }
            self.unigram_dirty = false;
        }
        if self.bigram_dirty {
            if let Some(bg_path) = self.bigram_file.clone() {
                crate::sys_util::write_atomic_with(&bg_path, |file| {
                    let mut writer = BufWriter::new(file);
                    self.write_bigram_entries(&mut writer)?;
                    writer.flush()
                })
                .map_err(|err| {
                    io::Error::new(err.kind(), format!("{}: {}", bg_path.display(), err))
                })?;
            }
            self.bigram_dirty = false;
        }

        self.clear_learning_dirty();
        Ok(())
    }

    /// Captures optional dirty unigram and/or bigram learning bytes
    /// for a background write without touching the dirty flags.
    pub fn snapshot_learning_for_save(&self) -> LearningSaveSnapshot {
        if !self.learning_dirty || (!self.unigram_dirty && !self.bigram_dirty) {
            return LearningSaveSnapshot::Clean;
        }
        if self.learning_file.is_none() && self.bigram_file.is_none() {
            return LearningSaveSnapshot::NoBackingFile;
        }
        let unigram = if self.unigram_dirty {
            self.learning_file.clone().map(|path| {
                let mut buf = Vec::with_capacity(self.learned_count.saturating_mul(36));
                let _ = self.write_learned_entries(&mut buf);
                (path, buf)
            })
        } else {
            None
        };
        let bigram = if self.bigram_dirty {
            self.bigram_file.clone().map(|bg_path| {
                let mut bg_bytes = Vec::with_capacity(self.bigram_count.saturating_mul(52));
                let _ = self.write_bigram_entries(&mut bg_bytes);
                (bg_path, bg_bytes)
            })
        } else {
            None
        };
        if unigram.is_none() && bigram.is_none() {
            return LearningSaveSnapshot::NoBackingFile;
        }
        LearningSaveSnapshot::Ready {
            revision: self.learning_revision(),
            unigram,
            bigram,
        }
    }

    /// Completes a background save taken by
    /// [`Self::snapshot_learning_for_save`]. The dirty flag is cleared
    /// only when no selection was recorded (and no reload happened)
    /// while the write was in flight; otherwise the store stays dirty
    /// and the quiet period restarts from now.
    pub fn complete_learning_save(&mut self, saved_revision: u64) {
        if self.learning_revision == saved_revision {
            self.clear_learning_dirty();
        } else if self.learning_dirty {
            self.learning_dirty_at = Some(Instant::now());
        }
    }

    /// Marks learning clean when there is no backing file to write to
    /// (the [`LearningSaveSnapshot::NoBackingFile`] case).
    pub fn clear_learning_dirty_without_file(&mut self) {
        self.clear_learning_dirty();
    }

    pub fn learning_cost_delta(&self, yomi: &str, surface: &str) -> i32 {
        if self.learned.is_empty() {
            return 0;
        }
        let norm_yomi = normalize_reading_cow(yomi);
        let Some(stat) = self
            .learned
            .get(norm_yomi.as_ref())
            .and_then(|entries| entries.iter().find(|e| e.surface == surface))
        else {
            return 0;
        };
        let bonus_steps = stat.count.min(MAX_HIT_BONUS_STEPS);
        let recency_bonus = if self.sequence_counter.saturating_sub(stat.last_seq) <= 20 {
            300
        } else {
            0
        };
        -(BASE_LEARNING_BOOST + bonus_steps * PER_HIT_BOOST + recency_bonus)
    }

    pub fn bigram_cost_delta(&self, prev_context: &str, yomi: &str, surface: &str) -> i32 {
        if self.learned_bigrams.is_empty() || prev_context.is_empty() {
            return 0;
        }
        let prev_ctx = prev_context.trim();
        let norm_yomi = normalize_reading_cow(yomi);
        let Some((_, stat)) = self
            .learned_bigrams
            .get(norm_yomi.as_ref())
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|(ctx, e)| ctx == prev_ctx && e.surface == surface)
            })
        else {
            return 0;
        };
        let bonus_steps = stat.count.min(BIGRAM_MAX_HIT_STEPS);
        let recency_bonus = if self.sequence_counter.saturating_sub(stat.last_seq) <= 20 {
            BIGRAM_RECENCY_BONUS
        } else {
            0
        };
        -(BASE_BIGRAM_BOOST + bonus_steps * BIGRAM_PER_HIT_BOOST + recency_bonus)
    }

    pub fn is_bigram_learned(&self, prev_context: &str, yomi: &str, surface: &str) -> bool {
        if self.learned_bigrams.is_empty() || prev_context.is_empty() {
            return false;
        }
        let prev_ctx = prev_context.trim();
        let norm_yomi = normalize_reading_cow(yomi);
        self.learned_bigrams
            .get(norm_yomi.as_ref())
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|(ctx, e)| ctx == prev_ctx && e.surface == surface)
            })
    }

    pub fn is_learned(&self, yomi: &str, surface: &str) -> bool {
        if self.learned.is_empty() {
            return false;
        }
        let norm_yomi = normalize_reading_cow(yomi);
        self.learned
            .get(norm_yomi.as_ref())
            .is_some_and(|entries| entries.iter().any(|e| e.surface == surface))
    }

    pub(crate) fn learning_last_seq(&self, yomi: &str, surface: &str) -> u64 {
        if self.learned.is_empty() {
            return 0;
        }
        let norm_yomi = normalize_reading_cow(yomi);
        self.learned
            .get(norm_yomi.as_ref())
            .and_then(|entries| entries.iter().find(|e| e.surface == surface))
            .map(|e| e.last_seq)
            .unwrap_or(0)
    }

    pub fn lookup_user_exact(&self, yomi: &str) -> Vec<DictToken> {
        self.user_words_by_yomi
            .get(yomi)
            .map(|list| list.iter().map(to_dict_token).collect())
            .unwrap_or_default()
    }

    pub fn lookup_user_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
    ) -> Vec<DictToken> {
        let limit = max_chars.min(self.max_user_yomi_chars);
        if self.user_words_by_yomi.is_empty()
            || limit == 0
            || start_byte >= text.len()
            || !text.is_char_boundary(start_byte)
        {
            return Vec::new();
        }
        let tail = &text[start_byte..];
        let mut out = Vec::new();
        let mut count = 0usize;
        for (rel_idx, ch) in tail.char_indices() {
            count += 1;
            if count > limit {
                break;
            }
            let sub = &tail[..rel_idx + ch.len_utf8()];
            if let Some(entries) = self.user_words_by_yomi.get(sub) {
                for e in entries {
                    out.push(to_dict_token(e));
                }
            }
        }
        out
    }

    pub(crate) fn lookup_learned_exact(&self, yomi: &str) -> Vec<DictToken> {
        if self.learned.is_empty() || yomi.is_empty() {
            return Vec::new();
        }
        let norm_yomi = normalize_reading_cow(yomi);
        self.learned
            .get(norm_yomi.as_ref())
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| learned_entry_to_dict_token(norm_yomi.as_ref(), &e.surface))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn lookup_learned_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
    ) -> Vec<DictToken> {
        let limit = max_chars.min(self.max_learned_yomi_chars);
        if self.learned.is_empty()
            || limit == 0
            || start_byte >= text.len()
            || !text.is_char_boundary(start_byte)
        {
            return Vec::new();
        }
        let tail = &text[start_byte..];
        let mut out = Vec::new();
        let mut count = 0usize;
        for (rel_idx, ch) in tail.char_indices() {
            count += 1;
            if count > limit {
                break;
            }
            let sub = &tail[..rel_idx + ch.len_utf8()];
            let norm = normalize_reading_cow(sub);
            if let Some(entries) = self.learned.get(norm.as_ref()) {
                for e in entries {
                    if is_injectable_learned_oov_surface(&e.surface) {
                        out.push(learned_entry_to_dict_token(sub, &e.surface));
                    }
                }
            }
        }
        out
    }

    pub fn custom_comment_for(&self, yomi: &str, surface: &str) -> Option<String> {
        self.user_words_by_yomi.get(yomi).and_then(|entries| {
            entries.iter().find_map(|e| {
                if e.surface == surface {
                    e.comment.clone().filter(|c| !c.trim().is_empty())
                } else {
                    None
                }
            })
        })
    }

    pub fn import_user_tsv(&mut self, tsv_content: &str, replace_existing: bool) -> usize {
        if replace_existing {
            self.user_words_by_yomi.clear();
            self.total_user_words = 0;
            self.max_user_yomi_chars = 0;
        }
        let mut imported = 0usize;
        for raw_line in tsv_content.lines() {
            let line = raw_line.trim().trim_start_matches('\u{FEFF}');
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 2 {
                continue;
            }
            let yomi = normalize_reading_to_hiragana(cols[0]);
            let surface = cols[1].trim().to_string();
            if yomi.is_empty() || surface.is_empty() {
                continue;
            }
            self.max_user_yomi_chars = self.max_user_yomi_chars.max(yomi.chars().count());
            let pos_label = cols
                .get(2)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("名詞")
                .to_string();
            let comment = cols
                .get(3)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());

            let list = self.user_words_by_yomi.entry(yomi.clone()).or_default();
            if let Some(existing) = list.iter_mut().find(|e| e.surface == surface) {
                existing.pos_label = pos_label;
                if comment.is_some() {
                    existing.comment = comment;
                }
            } else {
                list.push(UserWordEntry {
                    yomi,
                    surface,
                    pos_label,
                    comment,
                });
                self.total_user_words += 1;
                imported += 1;
            }
        }
        imported
    }

    /// High-water batch eviction: at capacity, drop the oldest 10% by
    /// `last_seq` in one partition pass instead of rescanning the whole
    /// table for every new selection.
    fn evict_oldest_learned(&mut self) {
        if self.learned_count == 0 {
            return;
        }
        let target = MAX_LEARNING_ENTRIES - MAX_LEARNING_ENTRIES / 10;
        let n = self
            .learned_count
            .saturating_sub(target)
            .max(1)
            .min(self.learned_count);
        let mut refs: Vec<(u64, &str, &str)> = Vec::with_capacity(self.learned_count);
        for (yomi, entries) in &self.learned {
            for entry in entries {
                refs.push((entry.last_seq, yomi.as_str(), entry.surface.as_str()));
            }
        }
        if refs.is_empty() {
            return;
        }
        let n = n.min(refs.len());
        refs.select_nth_unstable_by_key(n - 1, |(last_seq, _, _)| *last_seq);
        let evict: Vec<(String, String)> = refs[..n]
            .iter()
            .map(|(_, yomi, surface)| (yomi.to_string(), surface.to_string()))
            .collect();
        for (yomi, surface) in &evict {
            self.remove_learned_entry(yomi, surface);
        }
    }

    fn remove_learned_entry(&mut self, yomi: &str, surface: &str) -> bool {
        let bucket_now_empty = match self.learned.get_mut(yomi) {
            Some(entries) => {
                let Some(pos) = entries.iter().position(|e| e.surface == surface) else {
                    return false;
                };
                entries.remove(pos);
                self.learned_count = self.learned_count.saturating_sub(1);
                entries.is_empty()
            }
            None => return false,
        };
        if bucket_now_empty {
            self.learned.remove(yomi);
        }
        true
    }

    fn evict_oldest_bigrams(&mut self) {
        if self.bigram_count == 0 {
            return;
        }
        let target = MAX_BIGRAM_ENTRIES - MAX_BIGRAM_ENTRIES / 10;
        let n = self
            .bigram_count
            .saturating_sub(target)
            .max(1)
            .min(self.bigram_count);
        let mut refs: Vec<(u64, &str, &str, &str)> = Vec::with_capacity(self.bigram_count);
        for (yomi, entries) in &self.learned_bigrams {
            for (ctx, entry) in entries {
                refs.push((
                    entry.last_seq,
                    ctx.as_str(),
                    yomi.as_str(),
                    entry.surface.as_str(),
                ));
            }
        }
        if refs.is_empty() {
            return;
        }
        let n = n.min(refs.len());
        refs.select_nth_unstable_by_key(n - 1, |(last_seq, _, _, _)| *last_seq);
        let evict: Vec<(String, String, String)> = refs[..n]
            .iter()
            .map(|(_, ctx, yomi, surface)| (ctx.to_string(), yomi.to_string(), surface.to_string()))
            .collect();
        for (ctx, yomi, surface) in evict {
            let bucket_now_empty = match self.learned_bigrams.get_mut(&yomi) {
                Some(entries) => {
                    let Some(pos) = entries
                        .iter()
                        .position(|(c, e)| c == &ctx && e.surface == surface)
                    else {
                        continue;
                    };
                    entries.remove(pos);
                    self.bigram_count = self.bigram_count.saturating_sub(1);
                    entries.is_empty()
                }
                None => continue,
            };
            if bucket_now_empty {
                self.learned_bigrams.remove(&yomi);
            }
        }
    }

    fn clear_learning_dirty(&mut self) {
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

fn is_japanese_boundary_punct(ch: char) -> bool {
    matches!(
        ch,
        '。' | '、' | '！' | '？' | '…' | '―' | '「' | '」' | '『' | '』' | '（' | '）'
    )
}

fn is_injectable_learned_oov_surface(surface: &str) -> bool {
    let Some(last) = surface.chars().next_back() else {
        return false;
    };
    if ('\u{3041}'..='\u{3096}').contains(&last) || is_japanese_boundary_punct(last) {
        return false;
    }
    surface.chars().any(|ch| !is_japanese_boundary_punct(ch))
}

fn learned_entry_to_dict_token(yomi: &str, surface: &str) -> DictToken {
    DictToken {
        yomi: yomi.to_string(),
        surface: surface.to_string(),
        lid: MOZC_POS_GENERAL_NOUN,
        rid: MOZC_POS_GENERAL_NOUN,
        cost: LEARNED_OOV_BASE_COST,
        role: PosRole::Content,
        comment: None,
    }
}

fn to_dict_token(entry: &UserWordEntry) -> DictToken {
    let (pos_id, role) = match entry.pos_label.as_str() {
        "人名" => (MOZC_POS_PERSON_NAME, PosRole::Content),
        "サ変名詞" => (MOZC_POS_SAHEN_NOUN, PosRole::Content),
        "固有名詞" => (MOZC_POS_PROPER_NOUN, PosRole::Content),
        "地名" => (MOZC_POS_PLACE_NAME, PosRole::Content),
        "組織" => (MOZC_POS_ORGANIZATION, PosRole::Content),
        "形容動詞" => (MOZC_POS_NA_ADJECTIVE, PosRole::Content),
        "副詞" => (MOZC_POS_ADVERB, PosRole::Content),
        "感動詞" => (MOZC_POS_INTERJECTION, PosRole::Content),
        "接尾人名" => (MOZC_POS_PERSON_SUFFIX, PosRole::Functional),
        _ => (MOZC_POS_GENERAL_NOUN, PosRole::Content),
    };
    DictToken {
        yomi: entry.yomi.clone(),
        surface: entry.surface.clone(),
        lid: pos_id,
        rid: pos_id,
        cost: USER_DICT_DEFAULT_COST,
        role,
        comment: entry.comment.clone(),
    }
}

#[cfg(test)]
mod tests;
