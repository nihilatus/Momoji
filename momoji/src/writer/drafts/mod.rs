mod index;
mod recovery;

#[cfg(test)]
mod tests;

use crate::sys_util::{sync_dir, write_atomic_with};
use crate::writer::cjk_rules::{measure_single_paragraph, TextMetrics};
use crate::writer::paragraph_tree::stream::NormalizedUtf8Stream;
use crate::writer::paragraph_tree::{
    hash_normalized_reader, stream_normalized_paragraphs, DocHash, DocumentSnapshot, ParagraphTree,
};
use crate::writer::wal;
use index::{file_index_metadata, file_mtime_secs, IndexEntry};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_TITLE_CHARS: usize = 15;
const BACKUP_REFRESH_INTERVAL: Duration = Duration::from_secs(2 * 3600);
const INDEX_FILE_NAME: &str = ".index.tsv";
const INDEX_HEADER: &str = "# momoji-draft-index-v1";

pub(crate) fn normalize_line_endings(s: &str) -> Cow<'_, str> {
    if !s.contains('\r') {
        return Cow::Borrowed(s);
    }
    Cow::Owned(normalize_line_endings_impl(s))
}

pub(crate) fn normalize_line_endings_owned(s: String) -> String {
    if !s.contains('\r') {
        return s;
    }
    normalize_line_endings_impl(&s)
}

fn normalize_line_endings_impl(s: &str) -> String {
    let mut normalized = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(ch);
        }
    }
    normalized
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSummary {
    pub id: String,
    pub file_name: String,
    pub title_preview: String,
    pub char_count: usize,
    pub genko_cells: usize,
    pub last_modified_secs: u64,
}

#[derive(Debug, Clone)]
pub struct DraftRecord {
    pub summary: DraftSummary,
    pub content: String,
}

/// Streaming-load counterpart of [`DraftRecord`]: the summary is derived
/// from the tree's O(1) metrics, and `tree` replaces the fully
/// materialized `content: String`.
#[derive(Debug, Clone)]
pub struct DraftTreeRecord {
    pub summary: DraftSummary,
    pub tree: ParagraphTree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    /// 正式ファイルが存在しない（または読込不能／異常に空）が、有効な .bak バックアップが存在する
    BackupForMissingMain,
    /// 正式ファイルと内容が異なる（または正式ファイルが無い）.tmp 暫定ファイルが残っている
    TempFile,
}

/// Outcome of startup WAL reconciliation for one draft (Phase 2),
/// drained once via [`DraftRepository::take_wal_reconcile_events`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalReconcileEvent {
    Recovered {
        draft_id: String,
        frames_replayed: usize,
    },
    RecoveredFromBackup {
        draft_id: String,
        frames_replayed: usize,
    },
    CleanedStale {
        draft_id: String,
    },
    QuarantinedConflict {
        draft_id: String,
    },
    QuarantinedCorrupt {
        draft_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCandidate {
    pub draft_id: String,
    pub kind: RecoveryKind,
    pub recovery_path: PathBuf,
    pub recovery_summary: DraftSummary,
    /// 正式ファイルが存在して読める場合、比較用の要約を保持する
    pub main_summary: Option<DraftSummary>,
}

pub fn is_draft_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !lower.ends_with(".tmp")
        && !lower.ends_with(".bak")
        && (lower.ends_with(".txt") || lower.ends_with(".md"))
}

pub fn extract_title_preview(file_name: &str, content: &str) -> String {
    let first_line = content
        .lines()
        .map(|l| l.trim_start_matches(['#', ' ', '\t', '\u{3000}']).trim())
        .find(|l| !l.is_empty());

    let base = match first_line {
        Some(l) => l,
        None => file_name
            .strip_suffix(".md")
            .or_else(|| file_name.strip_suffix(".txt"))
            .unwrap_or(file_name),
    };

    let chars: Vec<char> = base.chars().collect();
    if chars.len() <= MAX_TITLE_CHARS {
        base.to_string()
    } else {
        let mut s: String = chars[..MAX_TITLE_CHARS - 1].iter().collect();
        s.push('…');
        s
    }
}

fn truncate_title_preview_text(s: &str) -> String {
    let mut chars = s.chars();
    let mut head = String::new();
    for _ in 0..MAX_TITLE_CHARS {
        match chars.next() {
            Some(ch) => head.push(ch),
            None => return head,
        }
    }
    if chars.next().is_some() {
        let truncated: String = head.chars().take(MAX_TITLE_CHARS - 1).collect();
        format!("{truncated}…")
    } else {
        head
    }
}

/// Streaming `(metrics, title_preview)` for one draft file in O(1)
/// memory beyond a single paragraph. The results match
/// `measure_text(&normalize_line_endings(content))` and
/// `extract_title_preview(file_name, &normalized)` exactly.
pub(crate) fn measure_file_summary(
    path: &Path,
    file_name: &str,
) -> io::Result<(TextMetrics, String)> {
    let file = File::open(path)?;
    let mut metrics = TextMetrics::default();
    let mut title_preview: Option<String> = None;
    stream_normalized_paragraphs(file, |raw, nl_len| {
        metrics.utf8_bytes = metrics
            .utf8_bytes
            .checked_add(raw.len())
            .filter(|&total| total <= isize::MAX as usize)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "draft byte length exceeds platform limits",
                )
            })?;
        let single = measure_single_paragraph(raw, nl_len);
        metrics.grapheme_count = metrics.grapheme_count.saturating_add(single.grapheme_count);
        metrics.visible_grapheme_count = metrics
            .visible_grapheme_count
            .saturating_add(single.visible_grapheme_count);
        metrics.genko_cells = metrics.genko_cells.saturating_add(single.genko_cells);
        metrics.genko_lines = metrics.genko_lines.saturating_add(single.genko_lines);
        if title_preview.is_none() {
            let body_len = raw.len() - nl_len as usize;
            let candidate = raw[..body_len]
                .trim_start_matches(['#', ' ', '\t', '\u{3000}'])
                .trim();
            if !candidate.is_empty() {
                title_preview = Some(truncate_title_preview_text(candidate));
            }
        }
        Ok(())
    })?;
    let title_preview = title_preview.unwrap_or_else(|| extract_title_preview(file_name, ""));
    Ok((metrics, title_preview))
}

/// .bak バックアップを原子的に更新する（失敗してもメイン保存自体は止めない）
/// Streams the source file through buffered copy so a multi-megabyte draft
/// is never fully resident in RAM just to refresh its backup.
fn write_backup_best_effort(target: &Path, backup: &Path) -> bool {
    let source = match File::open(target) {
        Ok(file) => file,
        Err(err) => {
            eprintln!(
                "[draft] Failed to read source for backup {}: {}",
                target.display(),
                err
            );
            return false;
        }
    };
    let source_len = source.metadata().map(|m| m.len()).unwrap_or(0);
    if source_len == 0
        && fs::metadata(backup)
            .map(|metadata| metadata.len() > 0)
            .unwrap_or(false)
    {
        eprintln!(
            "[draft] Skipping empty backup update to preserve {}",
            backup.display()
        );
        return false;
    }

    let result = write_atomic_with(backup, |file| {
        let mut reader = BufReader::new(source);
        let mut writer = BufWriter::new(file);
        io::copy(&mut reader, &mut writer)?;
        writer.flush()
    });
    if let Err(err) = result {
        eprintln!(
            "[draft] Failed to update backup {}: {}",
            backup.display(),
            err
        );
        false
    } else {
        true
    }
}

/// Pure-disk streaming write request shared by synchronous saves and the
/// background save worker. Carries only an O(1) snapshot, never a full String.
pub(crate) struct StreamingWriteRequest {
    pub drafts_dir: PathBuf,
    pub draft_id: String,
    pub snapshot: DocumentSnapshot,
    pub create_backup: bool,
    pub deferred_temp: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamingWriteOutcome {
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
    pub file_size: u64,
    pub backup_updated: bool,
}

/// Writes `req.snapshot` to disk with the exact legacy atomic protocol:
/// `.tmp.save` staging + `sync_all`, best-effort streaming `.bak` refresh,
/// then rename (directly onto the target when a recovery `.tmp` is deferred,
/// otherwise via `.tmp`), and finally a directory sync.
pub(crate) fn write_snapshot_to_disk(
    req: &StreamingWriteRequest,
) -> io::Result<StreamingWriteOutcome> {
    fs::create_dir_all(&req.drafts_dir)?;
    let target = req.drafts_dir.join(&req.draft_id);
    let staging = req.drafts_dir.join(format!("{}.tmp.save", req.draft_id));
    let _ = fs::remove_file(&staging);

    let write_res = (|| -> io::Result<()> {
        let file = File::create(&staging)?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        req.snapshot.write_to(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&staging);
        return Err(e);
    }

    let mut backup_updated = false;
    if req.create_backup && target.is_file() {
        let backup = req.drafts_dir.join(format!("{}.bak", req.draft_id));
        backup_updated = write_backup_best_effort(&target, &backup);
    }

    if req.deferred_temp {
        if let Err(e) = fs::rename(&staging, &target) {
            let _ = fs::remove_file(&staging);
            return Err(e);
        }
    } else {
        let tmp = req.drafts_dir.join(format!("{}.tmp", req.draft_id));
        if let Err(e) = fs::rename(&staging, &tmp) {
            let _ = fs::remove_file(&staging);
            return Err(e);
        }
        fs::rename(&tmp, &target)?;
    }

    sync_dir(&req.drafts_dir)?;
    let (file_size, mtime_secs, mtime_nanos) = fs::metadata(&target)
        .map(|metadata| file_index_metadata(&metadata))
        .unwrap_or((0, 0, 0));
    Ok(StreamingWriteOutcome {
        mtime_secs,
        mtime_nanos,
        file_size,
        backup_updated,
    })
}

/// Local manuscript draft storage under `/mnt/onboard/.adds/momoji/drafts/`.
/// Uses atomic replacement and periodically refreshes backups while the device is awake.
pub struct DraftRepository {
    drafts_dir: PathBuf,
    wal_reconcile_events: Vec<WalReconcileEvent>,
    cached_summaries: Vec<DraftSummary>,
    index_entries: HashMap<String, IndexEntry>,
    index_dirty: bool,
    last_backup_at: BTreeMap<String, Instant>,
    deferred_temp_ids: BTreeSet<String>,
}

impl DraftRepository {
    pub fn open(drafts_dir: impl AsRef<Path>) -> Self {
        let dir = drafts_dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        let mut repo = Self {
            drafts_dir: dir,
            wal_reconcile_events: Vec::new(),
            cached_summaries: Vec::new(),
            index_entries: HashMap::new(),
            index_dirty: false,
            last_backup_at: BTreeMap::new(),
            deferred_temp_ids: BTreeSet::new(),
        };
        // WAL reconciliation must run before the index is built so a
        // recovered/compaction-rewritten main file is indexed as-is.
        repo.reconcile_wal_files();
        repo.refresh_index();
        repo
    }

    /// Drains the startup WAL reconciliation events recorded by
    /// [`Self::open`] (empty when no WAL files were present).
    pub fn take_wal_reconcile_events(&mut self) -> Vec<WalReconcileEvent> {
        std::mem::take(&mut self.wal_reconcile_events)
    }

    /// Marks a draft whose startup `.tmp` recovery was deferred so subsequent saves
    /// replace the main file directly from `.tmp.save` without overwriting `<id>.tmp`.
    pub fn mark_temp_recovery_deferred(&mut self, draft_id: &str) {
        self.deferred_temp_ids.insert(draft_id.to_string());
    }

    pub fn summaries(&self) -> &[DraftSummary] {
        &self.cached_summaries
    }

    pub fn load_or_create_initial(
        &mut self,
        preferred_id: Option<&str>,
    ) -> io::Result<DraftRecord> {
        if let Some(id) = preferred_id {
            if let Some(rec) = self.load_draft(id) {
                return Ok(rec);
            }
        }
        if let Some(first_id) = self.cached_summaries.first().map(|s| s.id.clone()) {
            if let Some(rec) = self.load_draft(&first_id) {
                return Ok(rec);
            }
        }
        self.create_new_draft()
    }

    /// Path of the `.bak` backup belonging to `id`
    /// (`<drafts_dir>/<id>.bak`); the backup naming rule is unchanged.
    pub fn backup_path(&self, id: &str) -> PathBuf {
        self.drafts_dir.join(format!("{id}.bak"))
    }

    /// Whether a readable `.bak` backup exists for `id` (Phase 4C
    /// `Ctrl+B` comparison entry).
    pub fn has_backup(&self, id: &str) -> bool {
        self.backup_path(id).is_file()
    }

    /// Loads the `.bak` backup of `id` as a standalone record whose
    /// summary id is `<id>.bak`. The content is line-ending normalized
    /// exactly like [`Self::load_draft`]; nothing is written back.
    pub fn load_backup(&self, id: &str) -> Option<DraftRecord> {
        let bak_id = format!("{id}.bak");
        let path = self.backup_path(id);
        if !path.is_file() {
            return None;
        }
        let content = normalize_line_endings_owned(fs::read_to_string(&path).ok()?);
        let mtime = file_mtime_secs(&path);
        let metrics = crate::writer::cjk_rules::measure_text(&content);
        Some(DraftRecord {
            summary: DraftSummary {
                id: bak_id.clone(),
                file_name: bak_id.clone(),
                title_preview: extract_title_preview(&bak_id, &content),
                char_count: metrics.visible_grapheme_count,
                genko_cells: metrics.genko_cells,
                last_modified_secs: mtime,
            },
            content,
        })
    }

    pub fn load_draft(&self, id: &str) -> Option<DraftRecord> {
        let path = self.drafts_dir.join(id);
        if !path.is_file() {
            return None;
        }
        let content = normalize_line_endings_owned(fs::read_to_string(&path).ok()?);
        let mtime = file_mtime_secs(&path);
        let metrics = crate::writer::cjk_rules::measure_text(&content);
        Some(DraftRecord {
            summary: DraftSummary {
                id: id.to_string(),
                file_name: id.to_string(),
                title_preview: extract_title_preview(id, &content),
                char_count: metrics.visible_grapheme_count,
                genko_cells: metrics.genko_cells,
                last_modified_secs: mtime,
            },
            content,
        })
    }

    fn load_tree_from_path(&self, path: &Path, summary_id: &str) -> Option<DraftTreeRecord> {
        if !path.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let tree = ParagraphTree::from_reader_normalized(file).ok()?;
        let metrics = tree.text_metrics();
        let title_preview = tree.snapshot().first_title_preview(summary_id);
        Some(DraftTreeRecord {
            summary: DraftSummary {
                id: summary_id.to_string(),
                file_name: summary_id.to_string(),
                title_preview,
                char_count: metrics.visible_grapheme_count,
                genko_cells: metrics.genko_cells,
                last_modified_secs: file_mtime_secs(path),
            },
            tree,
        })
    }

    /// Streaming counterpart of [`Self::load_draft`]: identical summary,
    /// `tree.to_string_full()` equals the legacy normalized `content`.
    pub fn load_draft_tree(&self, id: &str) -> Option<DraftTreeRecord> {
        let path = self.drafts_dir.join(id);
        self.load_tree_from_path(&path, id)
    }

    /// Streaming counterpart of [`Self::load_backup`]; the summary id is
    /// `<id>.bak` exactly like the legacy record.
    pub fn load_backup_tree(&self, id: &str) -> Option<DraftTreeRecord> {
        let bak_id = format!("{id}.bak");
        let path = self.backup_path(id);
        self.load_tree_from_path(&path, &bak_id)
    }

    /// Streaming counterpart of [`Self::load_or_create_initial`].
    pub fn load_or_create_initial_tree(
        &mut self,
        preferred_id: Option<&str>,
    ) -> io::Result<DraftTreeRecord> {
        if let Some(id) = preferred_id {
            if let Some(rec) = self.load_draft_tree(id) {
                return Ok(rec);
            }
        }
        if let Some(first_id) = self.cached_summaries.first().map(|s| s.id.clone()) {
            if let Some(rec) = self.load_draft_tree(&first_id) {
                return Ok(rec);
            }
        }
        let rec = self.create_new_draft()?;
        Ok(DraftTreeRecord {
            summary: rec.summary,
            tree: ParagraphTree::from_reader_normalized(io::Cursor::new(rec.content.as_bytes()))?,
        })
    }

    pub fn create_new_draft(&mut self) -> io::Result<DraftRecord> {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut seq = 1u32;
        let file_name = loop {
            let candidate = format!("draft_{}_{:02}.txt", now_secs, seq);
            let exists = self.drafts_dir.join(&candidate).exists()
                || self.drafts_dir.join(format!("{}.bak", candidate)).exists()
                || self.drafts_dir.join(format!("{}.tmp", candidate)).exists();
            if !exists {
                break candidate;
            }
            seq += 1;
        };
        let summary = self.save_draft(&file_name, "")?;
        Ok(DraftRecord {
            summary,
            content: String::new(),
        })
    }

    /// 原子保存:
    /// 1. `.tmp` へ書き込む
    /// 2. `sync_all()` で暫定ファイルの内容をストレージへ同期する
    /// 3. 2時間以上経過していれば既存ファイルから `.bak` を原子更新する
    /// 4. `rename` で正式ファイルを置き換える
    /// 5. 親ディレクトリを同期し、すべて成功してからキャッシュを更新して `Ok` を返す
    pub fn save_draft(&mut self, id: &str, content: &str) -> io::Result<DraftSummary> {
        let metrics = crate::writer::cjk_rules::measure_text(content);
        self.save_draft_with_metrics(id, content, metrics)
    }

    pub fn save_draft_with_metrics(
        &mut self,
        id: &str,
        content: &str,
        metrics: TextMetrics,
    ) -> io::Result<DraftSummary> {
        self.write_and_replace_target(id, content, true, metrics)
    }

    /// Prepares a streaming write: folds the backup-interval decision and the
    /// deferred-temp protection into a self-contained request.
    pub(crate) fn prepare_streaming_write(
        &self,
        id: &str,
        snapshot: DocumentSnapshot,
        create_backup: bool,
    ) -> StreamingWriteRequest {
        let now = Instant::now();
        let backup_due = self
            .last_backup_at
            .get(id)
            .map(|previous| now.duration_since(*previous) >= BACKUP_REFRESH_INTERVAL)
            .unwrap_or(true);
        StreamingWriteRequest {
            drafts_dir: self.drafts_dir.clone(),
            draft_id: id.to_string(),
            snapshot,
            create_backup: create_backup && backup_due,
            deferred_temp: self.deferred_temp_ids.contains(id),
        }
    }

    /// Applies a finished streaming write to the in-memory caches.
    pub(crate) fn commit_streaming_write_result(
        &mut self,
        id: &str,
        metrics: TextMetrics,
        title_preview: String,
        outcome: &StreamingWriteOutcome,
    ) -> DraftSummary {
        if outcome.backup_updated {
            self.last_backup_at.insert(id.to_string(), Instant::now());
        }
        let index_entry = IndexEntry {
            file_size: outcome.file_size,
            mtime_secs: outcome.mtime_secs,
            mtime_nanos: outcome.mtime_nanos,
            char_count: metrics.visible_grapheme_count,
            genko_cells: metrics.genko_cells,
            title_preview,
        };
        let summary = index_entry.summary(id);
        self.cached_summaries.retain(|s| s.id != id);
        self.cached_summaries.insert(0, summary.clone());
        self.index_entries.insert(id.to_string(), index_entry);
        self.index_dirty = true;
        summary
    }

    /// Zero-copy streaming save of an O(1) snapshot (synchronous convenience
    /// wrapper over prepare -> write -> commit).
    pub fn save_snapshot(
        &mut self,
        id: &str,
        snapshot: &DocumentSnapshot,
        metrics: TextMetrics,
    ) -> io::Result<DraftSummary> {
        let title_preview = snapshot.first_title_preview(id);
        let req = self.prepare_streaming_write(id, snapshot.clone(), true);
        let outcome = write_snapshot_to_disk(&req)?;
        // The main file now holds this snapshot; any WAL is obsolete.
        let _ = wal::remove_wal_file(&self.drafts_dir, id);
        Ok(self.commit_streaming_write_result(id, metrics, title_preview, &outcome))
    }

    pub fn reset_backup_cycle(&mut self) {
        self.last_backup_at.clear();
    }

    fn write_and_replace_target(
        &mut self,
        id: &str,
        content: &str,
        create_backup: bool,
        metrics: TextMetrics,
    ) -> io::Result<DraftSummary> {
        fs::create_dir_all(&self.drafts_dir)?;
        let target = self.drafts_dir.join(id);

        if target.is_file() && fs::read_to_string(&target).ok().as_deref() == Some(content) {
            sync_dir(&self.drafts_dir)?;
            let _ = wal::remove_wal_file(&self.drafts_dir, id);
            return Ok(self.update_cached_summary(id, content, &target, metrics));
        }

        // 1. .tmp へ書き込み、2. sync_all() で内容をストレージへ同期
        let staging = self.drafts_dir.join(format!("{}.tmp.save", id));
        let _ = fs::remove_file(&staging);
        let write_res = (|| -> io::Result<()> {
            let mut f = File::create(&staging)?;
            f.write_all(content.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_res {
            let _ = fs::remove_file(&staging);
            return Err(e);
        }

        let now = Instant::now();
        let backup_due = self
            .last_backup_at
            .get(id)
            .map(|previous| now.duration_since(*previous) >= BACKUP_REFRESH_INTERVAL)
            .unwrap_or(true);
        if create_backup && target.is_file() && backup_due {
            let backup = self.drafts_dir.join(format!("{}.bak", id));
            if write_backup_best_effort(&target, &backup) {
                self.last_backup_at.insert(id.to_string(), now);
            }
        }

        if self.deferred_temp_ids.contains(id) {
            // 保留中の復旧候補 .tmp を保護するため、staging から正式ファイルへ直接置換する。
            // rename 失敗時も staging のみ削除し、既存の .tmp は一切触らない。
            if let Err(e) = fs::rename(&staging, &target) {
                let _ = fs::remove_file(&staging);
                return Err(e);
            }
        } else {
            // staging を .tmp に昇格してから正式ファイルへ置換する。
            // 書き込み失敗時は既存 .tmp を残し、失敗した staging のみ削除する。
            let tmp = self.drafts_dir.join(format!("{}.tmp", id));
            if let Err(e) = fs::rename(&staging, &tmp) {
                let _ = fs::remove_file(&staging);
                return Err(e);
            }
            fs::rename(&tmp, &target)?;
        }

        // 4. 親ディレクトリを同期して rename の永続性を確保
        sync_dir(&self.drafts_dir)?;
        let _ = wal::remove_wal_file(&self.drafts_dir, id);

        // 5. 成功した場合のみキャッシュを更新
        let summary = self.update_cached_summary(id, content, &target, metrics);
        Ok(summary)
    }
}

impl Drop for DraftRepository {
    fn drop(&mut self) {
        self.flush_index_best_effort();
    }
}
