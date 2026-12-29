use super::tsv::normalize_reading_cow;
use super::{
    ImeLearningStore, LearnedEntry, LearningSaveTask, UserDictionaryStore, BASE_BIGRAM_BOOST,
    BASE_LEARNING_BOOST, BIGRAM_MAX_HIT_STEPS, BIGRAM_PER_HIT_BOOST, BIGRAM_RECENCY_BONUS,
    LEARNED_OOV_BASE_COST, MAX_BIGRAM_CONTEXT_CHARS, MAX_BIGRAM_ENTRIES, MAX_HIT_BONUS_STEPS,
    MAX_LEARNING_ENTRIES, MOZC_POS_GENERAL_NOUN, PER_HIT_BOOST,
};
use crate::ime::mozc_dict::{DictToken, PosRole};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

impl UserDictionaryStore {
    pub(super) fn load_learned_tsv(&mut self, content: &str) {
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
            self.max_learned_yomi_chars = self.max_learned_yomi_chars.max(yomi.chars().count());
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

    pub(super) fn load_bigram_tsv(&mut self, content: &str) {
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

    /// Captures dirty unigram and/or bigram learning bytes into an opaque
    /// background write task without touching dirty flags (except when there
    /// is no backing file, in which case dirty flags are cleared immediately).
    pub fn prepare_learning_save(&mut self) -> Option<LearningSaveTask> {
        if !self.learning_dirty || (!self.unigram_dirty && !self.bigram_dirty) {
            return None;
        }
        if self.learning_file.is_none() && self.bigram_file.is_none() {
            self.clear_learning_dirty();
            return None;
        }
        let mut files = Vec::with_capacity(2);
        if self.unigram_dirty {
            if let Some(path) = self.learning_file.clone() {
                let mut buf = Vec::with_capacity(self.learned_count.saturating_mul(36));
                let _ = self.write_learned_entries(&mut buf);
                files.push((path, buf));
            }
        }
        if self.bigram_dirty {
            if let Some(bg_path) = self.bigram_file.clone() {
                let mut bg_bytes = Vec::with_capacity(self.bigram_count.saturating_mul(52));
                let _ = self.write_bigram_entries(&mut bg_bytes);
                files.push((bg_path, bg_bytes));
            }
        }
        if files.is_empty() {
            self.clear_learning_dirty();
            return None;
        }
        let revision = self.learning_revision();
        Some(LearningSaveTask::new(revision, move || {
            write_learning_files(&files)
        }))
    }

    /// Completes a background save produced by
    /// [`Self::prepare_learning_save`]. The dirty flag is cleared only when
    /// no selection was recorded (and no reload happened) while the write
    /// was in flight; otherwise the store stays dirty so the caller restarts
    /// its dirty timer.
    pub fn complete_learning_save(&mut self, saved_revision: u64) {
        if self.learning_revision == saved_revision {
            self.clear_learning_dirty();
        }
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
}

impl ImeLearningStore for UserDictionaryStore {
    fn user_word_count(&self) -> usize {
        self.user_word_count()
    }

    fn learned_count(&self) -> usize {
        self.learned_count()
    }

    fn is_learning_dirty(&self) -> bool {
        self.is_learning_dirty()
    }

    fn learning_revision(&self) -> u64 {
        self.learning_revision()
    }

    fn reload_user_dict(&mut self) -> usize {
        self.reload_user_dict()
    }

    fn flush_learning_now(&mut self) -> Result<(), String> {
        self.flush_learning_now().map_err(|err| err.to_string())
    }

    fn prepare_learning_save(&mut self) -> Option<LearningSaveTask> {
        self.prepare_learning_save()
    }

    fn complete_learning_save(&mut self, saved_revision: u64) {
        self.complete_learning_save(saved_revision);
    }

    fn record_selection(&mut self, reading: &str, surface: &str) {
        self.record_selection(reading, surface);
    }

    fn record_bigram_selection(&mut self, prev_context: &str, reading: &str, surface: &str) {
        self.record_bigram_selection(prev_context, reading, surface);
    }
}

fn write_learning_files(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    for (path, bytes) in files {
        crate::sys_util::write_atomic_bytes(path, bytes)
            .map_err(|err| format!("{}: {}", path.display(), err))?;
    }
    Ok(())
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
