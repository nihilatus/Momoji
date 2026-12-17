use crate::ime::mozc_dict::{DictToken, PosRole};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_LEARNING_ENTRIES: usize = 12_000;
const BASE_LEARNING_BOOST: i32 = 2600;
const PER_HIT_BOOST: i32 = 350;
const MAX_HIT_BONUS_STEPS: i32 = 8;
const USER_DICT_DEFAULT_COST: i32 = 2400;
const MOZC_POS_GENERAL_NOUN: usize = 1851;
const MOZC_POS_PERSON_NAME: usize = 1921;

pub const DEFAULT_USER_DICT_TEMPLATE: &str = "\
# Momoji ユーザー辞書 (Mozc / MS-IME 互換 UTF-8 TSV)
# 形式: 読み<TAB>単語<TAB>品詞(省略可)<TAB>コメント(省略可)
# コメント欄は底欄の選字バー上に用法短註として表示されます。
# 例:
# あおい\t葵\t人名\t主人公・姉
# まどうしょ\t魔導書\t名詞\t禁書目録の原典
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
        path: PathBuf,
        revision: u64,
        bytes: Vec<u8>,
    },
}

pub struct UserDictionaryStore {
    learning_revision: u64,
    learning_file: Option<PathBuf>,
    user_dict_file: Option<PathBuf>,
    sequence_counter: u64,
    /// Learned frequencies keyed by normalized reading (`yomi`); each
    /// bucket holds one entry per distinct surface. `learned_count`
    /// tracks the total entry count across buckets (the capacity limit
    /// applies to entries, not buckets).
    learned: HashMap<String, Vec<LearnedEntry>>,
    learned_count: usize,
    user_words_by_yomi: HashMap<String, Vec<UserWordEntry>>,
    total_user_words: usize,
    learning_dirty: bool,
    learning_dirty_at: Option<Instant>,
}

impl UserDictionaryStore {
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            learning_revision: 0,
            learning_file: None,
            user_dict_file: None,
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            learned_count: 0,
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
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
        let mut store = Self {
            learning_revision: 0,
            learning_file: Some(learning_file),
            user_dict_file: Some(user_dict_file),
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            learned_count: 0,
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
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
                self.clear_learning_dirty();
            }
        }
    }

    pub fn record_selection(&mut self, yomi: &str, surface: &str) {
        let norm_yomi = normalize_reading_cow(yomi);
        if norm_yomi.is_empty() || surface.is_empty() {
            return;
        }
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

    /// 学習データを原子的にディスクへ書き出す（手動保存・原稿切替・終了前用）
    pub fn flush_learning_now(&mut self) -> io::Result<()> {
        if !self.learning_dirty {
            return Ok(());
        }
        let Some(path) = self.learning_file.clone() else {
            self.clear_learning_dirty();
            return Ok(());
        };

        crate::sys_util::write_atomic_with(&path, |file| {
            let mut writer = BufWriter::new(file);
            self.write_learned_entries(&mut writer)?;
            writer.flush()
        })?;

        self.clear_learning_dirty();
        Ok(())
    }

    /// Captures the learned-frequency bytes for a background write
    /// without touching the dirty flags. The format is identical to
    /// [`Self::flush_learning_now`]: `{yomi}\t{surface}\t{count}\t{last_seq}\n`.
    pub fn snapshot_learning_for_save(&self) -> LearningSaveSnapshot {
        if !self.learning_dirty {
            return LearningSaveSnapshot::Clean;
        }
        let Some(path) = self.learning_file.clone() else {
            return LearningSaveSnapshot::NoBackingFile;
        };
        let mut bytes = Vec::with_capacity(self.learned_count.saturating_mul(36));
        let _ = self.write_learned_entries(&mut bytes);
        LearningSaveSnapshot::Ready {
            path,
            revision: self.learning_revision(),
            bytes,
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

    pub fn is_learned(&self, yomi: &str, surface: &str) -> bool {
        if self.learned.is_empty() {
            return false;
        }
        let norm_yomi = normalize_reading_cow(yomi);
        self.learned
            .get(norm_yomi.as_ref())
            .is_some_and(|entries| entries.iter().any(|e| e.surface == surface))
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
        if self.user_words_by_yomi.is_empty()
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
            if count > max_chars {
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

    fn clear_learning_dirty(&mut self) {
        self.learning_dirty = false;
        self.learning_dirty_at = None;
    }
}

impl Drop for UserDictionaryStore {
    fn drop(&mut self) {
        if self.learning_dirty {
            if let Err(err) = self.flush_learning_now() {
                eprintln!(
                    "[user_dict] Failed to flush learned_freq.tsv on drop: {}",
                    err
                );
            }
        }
    }
}

fn to_dict_token(entry: &UserWordEntry) -> DictToken {
    let pos_id = match entry.pos_label.as_str() {
        "人名" => MOZC_POS_PERSON_NAME,
        _ => MOZC_POS_GENERAL_NOUN,
    };
    DictToken {
        yomi: entry.yomi.clone(),
        surface: entry.surface.clone(),
        lid: pos_id,
        rid: pos_id,
        cost: USER_DICT_DEFAULT_COST,
        role: PosRole::Content,
        comment: entry.comment.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::UserDictionaryStore;

    #[test]
    fn learned_lookups_normalize_readings_like_record_selection() {
        let mut store = UserDictionaryStore::in_memory();
        store.record_selection("カタカナ", "語");

        assert!(store.is_learned(" かたかな ", "語"));
        assert!(store.learning_cost_delta("カタカナ", "語") < 0);
    }

    #[test]
    fn empty_learned_store_lookups_return_no_match() {
        let store = UserDictionaryStore::in_memory();
        assert!(!store.is_learned("かたかな", "語"));
        assert!(!store.is_learned("カタカナ", "語"));
        assert_eq!(store.learning_cost_delta("かたかな", "語"), 0);
        assert_eq!(store.learning_cost_delta("カタカナ", "語"), 0);
    }

    #[test]
    fn learning_evicts_oldest_ten_percent_at_capacity() {
        let mut store = UserDictionaryStore::in_memory();
        for i in 0..super::MAX_LEARNING_ENTRIES + 1 {
            store.record_selection(&format!("よみ{i}"), &format!("語{i}"));
        }
        // The 12,001st distinct selection triggers one batch eviction of
        // the oldest 10% (1,200 entries), then inserts itself.
        let evicted = super::MAX_LEARNING_ENTRIES / 10;
        let expected = super::MAX_LEARNING_ENTRIES - evicted + 1;
        assert_eq!(store.learned_count(), expected);
        assert_eq!(store.learned_count, expected);
        // The tracked count must match the actual bucket total.
        assert_eq!(
            store.learned.values().map(Vec::len).sum::<usize>(),
            expected
        );
        // Distinct readings: evicted buckets are gone entirely.
        assert_eq!(store.learned.len(), expected);
        assert!(
            !store.is_learned("よみ0", "語0"),
            "oldest entry must be evicted"
        );
        assert!(!store.is_learned(
            &format!("よみ{}", evicted - 1),
            &format!("語{}", evicted - 1)
        ));
        assert!(store.is_learned(&format!("よみ{evicted}"), &format!("語{evicted}")));
        assert!(store.is_learned(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
            &format!("語{}", super::MAX_LEARNING_ENTRIES)
        ));
    }

    #[test]
    fn learning_capacity_eviction_survives_flush_and_reload() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momoji_user_dict_capacity_reload_test_{}_{}",
            std::process::id(),
            nanos
        ));

        let mut store = UserDictionaryStore::open(&root);
        for i in 0..=super::MAX_LEARNING_ENTRIES {
            store.record_selection(&format!("よみ{i}"), &format!("語{i}"));
        }
        // Bump a retained entry twice so its persisted count is checkable
        // after reload (count 1 + 2 = 3, most recent last_seq).
        store.record_selection(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
            &format!("語{}", super::MAX_LEARNING_ENTRIES),
        );
        store.record_selection(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
            &format!("語{}", super::MAX_LEARNING_ENTRIES),
        );
        store.flush_learning_now().unwrap();

        let expected = super::MAX_LEARNING_ENTRIES - super::MAX_LEARNING_ENTRIES / 10 + 1;
        let on_disk = std::fs::read_to_string(root.join("learned_freq.tsv")).unwrap();
        assert_eq!(on_disk.lines().count(), expected);

        let reloaded = UserDictionaryStore::open(&root);
        assert_eq!(reloaded.learned_count(), expected);
        assert_eq!(
            reloaded.learned.values().map(Vec::len).sum::<usize>(),
            expected
        );
        assert!(!reloaded.is_learned("よみ0", "語0"));
        assert!(!reloaded.is_learned(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES / 10 - 1),
            &format!("語{}", super::MAX_LEARNING_ENTRIES / 10 - 1)
        ));
        assert!(reloaded.is_learned(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES / 10),
            &format!("語{}", super::MAX_LEARNING_ENTRIES / 10)
        ));
        assert!(reloaded.is_learned(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
            &format!("語{}", super::MAX_LEARNING_ENTRIES)
        ));
        // count=3, recency diff 0 after reload: -(2600 + 3*350 + 300).
        assert_eq!(
            reloaded.learning_cost_delta(
                &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
                &format!("語{}", super::MAX_LEARNING_ENTRIES)
            ),
            -3950
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn learned_duplicate_surface_overwrites_count_without_growing_store() {
        let mut store = UserDictionaryStore::in_memory();
        store.record_selection("カタカナ", "語");
        let first_delta = store.learning_cost_delta("かたかな", "語");
        store.record_selection("かたかな", "語");
        assert_eq!(store.learned_count, 1);
        // Second hit: one more bonus step (350) at the same recency.
        assert_eq!(
            store.learning_cost_delta("カタカナ", "語"),
            first_delta - super::PER_HIT_BOOST
        );
        // A different surface under the same reading shares the bucket.
        store.record_selection("かたかな", "言葉");
        assert_eq!(store.learned_count, 2);
        assert_eq!(store.learned.len(), 1);
        assert!(store.is_learned("カタカナ", "語"));
        assert!(store.is_learned("かたかな", "言葉"));
    }

    #[test]
    fn learned_flush_reload_roundtrip_and_duplicate_disk_keys_last_wins() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momoji_user_dict_roundtrip_test_{}_{}",
            std::process::id(),
            nanos
        ));

        let mut store = UserDictionaryStore::open(&root);
        store.record_selection("カタカナ", "片仮名");
        store.record_selection("かたかな", "片仮名");
        store.record_selection("かたかな", "言葉");
        store.flush_learning_now().unwrap();

        // On-disk format is unchanged: `yomi\tsurface\tcount\tlast_seq`.
        let on_disk = std::fs::read_to_string(root.join("learned_freq.tsv")).unwrap();
        assert!(
            on_disk.contains("かたかな\t片仮名\t2\t2"),
            "disk={on_disk:?}"
        );
        assert!(on_disk.contains("かたかな\t言葉\t1\t3"), "disk={on_disk:?}");

        let mut reloaded = UserDictionaryStore::open(&root);
        assert_eq!(reloaded.learned_count, 2);
        assert!(reloaded.is_learned("カタカナ", "片仮名"));
        assert!(reloaded.is_learned("かたかな", "言葉"));
        assert!(reloaded.learning_cost_delta("かたかな", "片仮名") < 0);

        // A repeated `(yomi, surface)` line in the file overwrites the
        // earlier stat (last wins) without inflating the entry count.
        std::fs::write(
            root.join("learned_freq.tsv"),
            "かたかな\t語\t1\t5\nかたかな\t語\t3\t9\n",
        )
        .unwrap();
        reloaded.reload_from_disk();
        assert_eq!(reloaded.learned_count, 1);
        // count=3, recency diff 0: -(2600 + 3*350 + 300) = -3950.
        assert_eq!(reloaded.learning_cost_delta("カタカナ", "語"), -3950);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn user_word_pos_uses_tsv_label_for_supported_categories() {
        let mut store = UserDictionaryStore::in_memory();
        store.import_user_tsv("あおい\t葵\t人名\nまどうしょ\t魔導書\t名詞\n", true);

        let person = store.lookup_user_exact("あおい");
        let noun = store.lookup_user_exact("まどうしょ");
        assert_eq!((person[0].lid, person[0].rid), (1921, 1921));
        assert_eq!((noun[0].lid, noun[0].rid), (1851, 1851));
    }

    #[test]
    fn snapshot_complete_learning_save_keeps_dirty_when_selection_races() {
        use super::LearningSaveSnapshot;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momoji_user_dict_snapshot_test_{}_{}",
            std::process::id(),
            nanos
        ));

        let mut store = UserDictionaryStore::open(&root);
        assert!(matches!(
            store.snapshot_learning_for_save(),
            LearningSaveSnapshot::Clean
        ));

        store.record_selection("かたかな", "片仮名");
        let (path, revision, bytes) = match store.snapshot_learning_for_save() {
            LearningSaveSnapshot::Ready {
                path,
                revision,
                bytes,
            } => (path, revision, bytes),
            other => panic!("expected Ready snapshot, got {other:?}"),
        };
        assert_eq!(path, root.join("learned_freq.tsv"));
        assert!(
            String::from_utf8_lossy(&bytes).contains("かたかな\t片仮名\t1\t"),
            "snapshot bytes={:?}",
            String::from_utf8_lossy(&bytes)
        );

        // A selection recorded after the snapshot must survive completion
        // of the older revision.
        store.record_selection("かたかな", "言葉");
        store.complete_learning_save(revision);
        assert!(store.is_learning_dirty());
        assert!(store.learning_dirty_since().is_some());

        // Completing the newest revision clears the flag.
        let revision2 = match store.snapshot_learning_for_save() {
            LearningSaveSnapshot::Ready { revision, .. } => revision,
            other => panic!("expected Ready snapshot, got {other:?}"),
        };
        assert_ne!(revision2, revision);
        store.complete_learning_save(revision2);
        assert!(!store.is_learning_dirty());
        assert!(store.learning_dirty_since().is_none());

        // Completing with no intervening selection also clears cleanly.
        store.record_selection("かたかな", "片仮名");
        let revision3 = match store.snapshot_learning_for_save() {
            LearningSaveSnapshot::Ready { revision, .. } => revision,
            other => panic!("expected Ready snapshot, got {other:?}"),
        };
        store.complete_learning_save(revision3);
        assert!(!store.is_learning_dirty());

        // In-memory stores report NoBackingFile and clear explicitly.
        let mut memory_store = UserDictionaryStore::in_memory();
        memory_store.record_selection("かたかな", "片仮名");
        assert!(matches!(
            memory_store.snapshot_learning_for_save(),
            LearningSaveSnapshot::NoBackingFile
        ));
        memory_store.clear_learning_dirty_without_file();
        assert!(!memory_store.is_learning_dirty());

        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_record_flush_and_reload_persists_without_tmp() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momoji_user_dict_test_{}_{}",
            std::process::id(),
            nanos
        ));

        let mut store = UserDictionaryStore::open(&root);
        store.record_selection("カタカナ", "片仮名");
        assert!(store.is_learning_dirty());
        store.flush_learning_now().unwrap();
        assert!(!store.is_learning_dirty());

        let learned_path = root.join("learned_freq.tsv");
        let tmp_path = crate::sys_util::append_path_suffix(&learned_path, ".tmp");
        assert!(learned_path.is_file());
        assert!(!tmp_path.exists());

        let reloaded = UserDictionaryStore::open(&root);
        assert!(reloaded.is_learned("かたかな", "片仮名"));
        assert!(reloaded.learning_cost_delta("かたかな", "片仮名") < 0);

        let _ = std::fs::remove_dir_all(&root);
    }
}
