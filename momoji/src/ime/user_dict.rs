use crate::ime::mozc_dict::{DictToken, PosRole};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_LEARNING_ENTRIES: usize = 2000;
const BASE_LEARNING_BOOST: i32 = 2600;
const PER_HIT_BOOST: i32 = 350;
const MAX_HIT_BONUS_STEPS: i32 = 8;
const USER_DICT_DEFAULT_COST: i32 = 2400;
const MOZC_POS_GENERAL_NOUN: usize = 1851;
const MOZC_POS_PERSON_NAME: usize = 1921;

/// 最後の学習から 5 秒後にまとめて書き出し、複数文節の連続確定を 1 回の I/O に統合する
const LEARNING_FLUSH_DEBOUNCE: Duration = Duration::from_secs(5);
/// 連続入力が続く場合でも最大 30 秒ごとに一度書き出す
const LEARNING_FLUSH_MAX_DELAY: Duration = Duration::from_secs(30);
/// 書き込み失敗時の再試行バックオフ
const LEARNING_RETRY_BACKOFF: Duration = Duration::from_secs(10);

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

#[derive(Debug, Clone, Copy)]
struct LearnedStat {
    count: i32,
    last_seq: u64,
}

pub fn normalize_reading_to_hiragana(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|ch| {
            if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
                char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let d = File::open(dir)?;
        match d.sync_all() {
            Ok(()) => Ok(()),
            Err(e)
                if e.kind() == io::ErrorKind::InvalidInput
                    || e.kind() == io::ErrorKind::Unsupported =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

pub struct UserDictionaryStore {
    learning_file: Option<PathBuf>,
    user_dict_file: Option<PathBuf>,
    sequence_counter: u64,
    learned: HashMap<String, LearnedStat>,
    user_words_by_yomi: HashMap<String, Vec<UserWordEntry>>,
    total_user_words: usize,
    learning_dirty: bool,
    learning_first_dirty_at: Option<Instant>,
    learning_last_dirty_at: Option<Instant>,
    last_flush_attempt_at: Option<Instant>,
}

impl UserDictionaryStore {
    pub fn in_memory() -> Self {
        Self {
            learning_file: None,
            user_dict_file: None,
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
            learning_dirty: false,
            learning_first_dirty_at: None,
            learning_last_dirty_at: None,
            last_flush_attempt_at: None,
        }
    }

    pub fn open(dict_dir: &Path) -> Self {
        let _ = fs::create_dir_all(dict_dir);
        let user_dict_file = dict_dir.join("user_dict.tsv");
        if !user_dict_file.exists() {
            let _ = fs::write(&user_dict_file, DEFAULT_USER_DICT_TEMPLATE);
        }
        let learning_file = dict_dir.join("learned_freq.tsv");
        let mut store = Self {
            learning_file: Some(learning_file),
            user_dict_file: Some(user_dict_file),
            sequence_counter: 0,
            learned: HashMap::with_capacity(256),
            user_words_by_yomi: HashMap::with_capacity(128),
            total_user_words: 0,
            learning_dirty: false,
            learning_first_dirty_at: None,
            learning_last_dirty_at: None,
            last_flush_attempt_at: None,
        };
        store.reload_from_disk();
        store
    }

    pub fn user_word_count(&self) -> usize {
        self.total_user_words
    }

    pub fn learned_entry_count(&self) -> usize {
        self.learned.len()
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
        if let Some(ref path) = self.user_dict_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.import_user_tsv(&content, true);
            }
        }
        if let Some(ref path) = self.learning_file.clone() {
            if let Ok(content) = fs::read_to_string(path) {
                self.learned.clear();
                self.sequence_counter = 0;
                for line in content.lines() {
                    let mut parts = line.split('\t');
                    let Some(yomi) = parts.next() else { continue };
                    let Some(surface) = parts.next() else { continue };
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
                    self.learned.insert(
                        format!("{}\t{}", yomi, surface),
                        LearnedStat {
                            count: count.clamp(1, 9999),
                            last_seq,
                        },
                    );
                }
                self.clear_learning_dirty();
            }
        }
    }

    pub fn record_selection(&mut self, yomi: &str, surface: &str) {
        let norm_yomi = normalize_reading_to_hiragana(yomi);
        if norm_yomi.is_empty() || surface.is_empty() {
            return;
        }
        self.sequence_counter += 1;
        let key = format!("{}\t{}", norm_yomi, surface);
        if let Some(existing) = self.learned.get_mut(&key) {
            existing.count = (existing.count + 1).min(9999);
            existing.last_seq = self.sequence_counter;
        } else {
            if self.learned.len() >= MAX_LEARNING_ENTRIES {
                self.evict_oldest_learned();
            }
            self.learned.insert(
                key,
                LearnedStat {
                    count: 1,
                    last_seq: self.sequence_counter,
                },
            );
        }

        let now = Instant::now();
        self.learning_dirty = true;
        if self.learning_first_dirty_at.is_none() {
            self.learning_first_dirty_at = Some(now);
        }
        self.learning_last_dirty_at = Some(now);
    }

    /// 定期 tick から呼び出し、debounce または最大遅延に達したときのみバッチ書き出しする
    pub fn flush_learning_if_due(&mut self) -> io::Result<bool> {
        if !self.learning_dirty || self.learning_file.is_none() {
            return Ok(false);
        }
        if let Some(last_try) = self.last_flush_attempt_at {
            if last_try.elapsed() < LEARNING_RETRY_BACKOFF {
                return Ok(false);
            }
        }
        let debounced = self
            .learning_last_dirty_at
            .map_or(true, |t| t.elapsed() >= LEARNING_FLUSH_DEBOUNCE);
        let max_aged = self
            .learning_first_dirty_at
            .map_or(false, |t| t.elapsed() >= LEARNING_FLUSH_MAX_DELAY);

        if !debounced && !max_aged {
            return Ok(false);
        }

        self.flush_learning_now()?;
        Ok(true)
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

        self.last_flush_attempt_at = Some(Instant::now());

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let tmp = append_suffix(&path, ".tmp");
        let write_res = (|| -> io::Result<()> {
            let file = File::create(&tmp)?;
            let mut writer = BufWriter::new(file);
            for (k, stat) in &self.learned {
                writeln!(writer, "{}\t{}\t{}", k, stat.count, stat.last_seq)?;
            }
            writer.flush()?;
            writer
                .into_inner()
                .map_err(|e| e.into_error())?
                .sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }

        fs::rename(&tmp, &path)?;
        if let Some(parent) = path.parent() {
            sync_dir(parent)?;
        }

        self.clear_learning_dirty();
        Ok(())
    }

    pub fn learning_cost_delta(&self, yomi: &str, surface: &str) -> i32 {
        let norm_yomi = normalize_reading_to_hiragana(yomi);
        let key = format!("{}\t{}", norm_yomi, surface);
        let Some(stat) = self.learned.get(&key) else {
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
        let norm_yomi = normalize_reading_to_hiragana(yomi);
        self.learned
            .contains_key(&format!("{}\t{}", norm_yomi, surface))
    }

    pub fn lookup_user_exact(&self, yomi: &str) -> Vec<DictToken> {
        self.user_words_by_yomi
            .get(yomi)
            .map(|list| list.iter().map(to_dict_token).collect())
            .unwrap_or_default()
    }

    pub fn lookup_user_prefixes(&self, text: &str, start_byte: usize, max_chars: usize) -> Vec<DictToken> {
        if self.user_words_by_yomi.is_empty() || start_byte >= text.len() || !text.is_char_boundary(start_byte) {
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

    fn evict_oldest_learned(&mut self) {
        if let Some(oldest_key) = self
            .learned
            .iter()
            .min_by_key(|(_, stat)| stat.last_seq)
            .map(|(k, _)| k.clone())
        {
            self.learned.remove(&oldest_key);
        }
    }

    fn clear_learning_dirty(&mut self) {
        self.learning_dirty = false;
        self.learning_first_dirty_at = None;
        self.learning_last_dirty_at = None;
        self.last_flush_attempt_at = None;
    }
}

impl Drop for UserDictionaryStore {
    fn drop(&mut self) {
        if self.learning_dirty {
            let _ = self.flush_learning_now();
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
    fn user_word_pos_uses_tsv_label_for_supported_categories() {
        let mut store = UserDictionaryStore::in_memory();
        store.import_user_tsv("あおい\t葵\t人名\nまどうしょ\t魔導書\t名詞\n", true);

        let person = store.lookup_user_exact("あおい");
        let noun = store.lookup_user_exact("まどうしょ");
        assert_eq!((person[0].lid, person[0].rid), (1921, 1921));
        assert_eq!((noun[0].lid, noun[0].rid), (1851, 1851));
    }
}
