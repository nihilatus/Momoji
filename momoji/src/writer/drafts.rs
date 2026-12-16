use crate::sys_util::{sync_dir, write_atomic_with};
use crate::writer::cjk_rules::TextMetrics;
use crate::writer::paragraph_tree::DocumentSnapshot;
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct IndexEntry {
    file_size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    char_count: usize,
    genko_cells: usize,
    title_preview: String,
}

impl IndexEntry {
    fn matches_metadata(&self, file_size: u64, mtime_secs: u64, mtime_nanos: u32) -> bool {
        mtime_secs > 0
            && self.file_size == file_size
            && self.mtime_secs == mtime_secs
            && self.mtime_nanos == mtime_nanos
    }

    fn summary(&self, file_name: &str) -> DraftSummary {
        DraftSummary {
            id: file_name.to_string(),
            file_name: file_name.to_string(),
            title_preview: self.title_preview.clone(),
            char_count: self.char_count,
            genko_cells: self.genko_cells,
            last_modified_secs: self.mtime_secs,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DraftRecord {
    pub summary: DraftSummary,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    /// 正式ファイルが存在しない（または読込不能／異常に空）が、有効な .bak バックアップが存在する
    BackupForMissingMain,
    /// 正式ファイルと内容が異なる（または正式ファイルが無い）.tmp 暫定ファイルが残っている
    TempFile,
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

fn file_index_metadata(metadata: &fs::Metadata) -> (u64, u64, u32) {
    let (mtime_secs, mtime_nanos) = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
        .unwrap_or((0, 0));
    (metadata.len(), mtime_secs, mtime_nanos)
}

fn file_mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| file_index_metadata(&metadata).1)
        .unwrap_or(0)
}

fn load_index_entries(path: &Path) -> io::Result<HashMap<String, IndexEntry>> {
    let raw = fs::read_to_string(path)?;
    let mut lines = raw.lines();
    if lines.next() != Some(INDEX_HEADER) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid draft index header",
        ));
    }

    let mut entries = HashMap::new();
    for line in lines {
        let mut fields = line.splitn(7, '\t');
        let (
            Some(file_name),
            Some(file_size),
            Some(mtime_secs),
            Some(mtime_nanos),
            Some(char_count),
            Some(genko_cells),
            Some(title_preview),
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            continue;
        };
        if file_name.is_empty() || file_name.chars().any(|ch| matches!(ch, '\t' | '\r' | '\n')) {
            continue;
        }
        let (Ok(file_size), Ok(mtime_secs), Ok(mtime_nanos), Ok(char_count), Ok(genko_cells)) = (
            file_size.parse::<u64>(),
            mtime_secs.parse::<u64>(),
            mtime_nanos.parse::<u32>(),
            char_count.parse::<usize>(),
            genko_cells.parse::<usize>(),
        ) else {
            continue;
        };
        entries.insert(
            file_name.to_string(),
            IndexEntry {
                file_size,
                mtime_secs,
                mtime_nanos,
                char_count,
                genko_cells,
                title_preview: title_preview.to_string(),
            },
        );
    }
    Ok(entries)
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
            cached_summaries: Vec::new(),
            index_entries: HashMap::new(),
            index_dirty: false,
            last_backup_at: BTreeMap::new(),
            deferred_temp_ids: BTreeSet::new(),
        };
        repo.refresh_index();
        repo
    }

    /// Marks a draft whose startup `.tmp` recovery was deferred so subsequent saves
    /// replace the main file directly from `.tmp.save` without overwriting `<id>.tmp`.
    pub fn mark_temp_recovery_deferred(&mut self, draft_id: &str) {
        self.deferred_temp_ids.insert(draft_id.to_string());
    }

    pub fn summaries(&self) -> &[DraftSummary] {
        &self.cached_summaries
    }

    pub fn refresh_index(&mut self) {
        let index_path = self.drafts_dir.join(INDEX_FILE_NAME);
        let loaded_index = load_index_entries(&index_path);
        let mut index_changed = loaded_index.is_err() && index_path.exists();
        let mut previous_entries = loaded_index.unwrap_or_default();
        if self.index_dirty {
            for (name, entry) in &self.index_entries {
                previous_entries.insert(name.clone(), entry.clone());
            }
        }
        let mut next_entries = HashMap::new();
        let mut list = Vec::new();

        if let Ok(entries) = fs::read_dir(&self.drafts_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !is_draft_file_name(name) {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    index_changed = true;
                    continue;
                };
                let (file_size, mtime_secs, mtime_nanos) = file_index_metadata(&metadata);
                if let Some(cached) = previous_entries
                    .get(name)
                    .filter(|cached| cached.matches_metadata(file_size, mtime_secs, mtime_nanos))
                {
                    list.push(cached.summary(name));
                    next_entries.insert(name.to_string(), cached.clone());
                    continue;
                }

                let Ok(raw_content) = fs::read_to_string(&path) else {
                    index_changed = true;
                    continue;
                };
                let content = normalize_line_endings(&raw_content);
                let metrics = crate::writer::cjk_rules::measure_text(&content);
                let index_entry = IndexEntry {
                    file_size,
                    mtime_secs,
                    mtime_nanos,
                    char_count: metrics.visible_grapheme_count,
                    genko_cells: metrics.genko_cells,
                    title_preview: extract_title_preview(name, &content),
                };
                list.push(index_entry.summary(name));
                next_entries.insert(name.to_string(), index_entry);
                index_changed = true;
            }
        }

        if previous_entries
            .keys()
            .any(|name| !next_entries.contains_key(name))
        {
            index_changed = true;
        }
        list.sort_by(|a, b| {
            b.last_modified_secs
                .cmp(&a.last_modified_secs)
                .then_with(|| b.file_name.cmp(&a.file_name))
        });
        self.cached_summaries = list;
        self.index_entries = next_entries;
        self.index_dirty |= index_changed;
        if index_changed {
            self.flush_index_best_effort();
        }
    }

    pub fn flush_index_best_effort(&mut self) {
        if !self.index_dirty {
            return;
        }

        let mut contents = String::new();
        let _ = writeln!(contents, "{}", INDEX_HEADER);
        let mut file_names: Vec<&String> = self.index_entries.keys().collect();
        file_names.sort_unstable();
        for file_name in file_names {
            if file_name.chars().any(|ch| matches!(ch, '\t' | '\r' | '\n')) {
                continue;
            }
            let entry = &self.index_entries[file_name];
            let title_preview: String = entry
                .title_preview
                .chars()
                .filter(|ch| !matches!(ch, '\r' | '\n'))
                .collect();
            let _ = writeln!(
                contents,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                file_name,
                entry.file_size,
                entry.mtime_secs,
                entry.mtime_nanos,
                entry.char_count,
                entry.genko_cells,
                title_preview
            );
        }

        let path = self.drafts_dir.join(INDEX_FILE_NAME);
        match write_atomic_with(&path, |file| file.write_all(contents.as_bytes())) {
            Ok(()) => self.index_dirty = false,
            Err(err) => eprintln!(
                "[draft] Failed to update index sidecar {}: {}",
                path.display(),
                err
            ),
        }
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
        Ok(self.commit_streaming_write_result(id, metrics, title_preview, &outcome))
    }

    pub fn reset_backup_cycle(&mut self) {
        self.last_backup_at.clear();
    }

    /// 起動時に復旧確認が必要な候補を走査する:
    /// - 正式ファイルが正常で差分 .tmp も無い場合: 候補なし
    /// - 正式ファイルが存在しない（または読込不能／異常に空）かつ .bak が存在する場合: `BackupForMissingMain`
    /// - .tmp が存在し、正式ファイルと内容が異なる（または正式ファイルが無い）場合: `TempFile`
    pub fn scan_recovery_candidates(&self) -> Vec<RecoveryCandidate> {
        let mut tmp_ids = BTreeSet::new();
        let mut bak_ids = BTreeSet::new();

        if let Ok(entries) = fs::read_dir(&self.drafts_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if let Some(base) = name.strip_suffix(".tmp") {
                    if is_draft_file_name(base) {
                        tmp_ids.insert(base.to_string());
                    }
                } else if let Some(base) = name.strip_suffix(".bak") {
                    if is_draft_file_name(base) {
                        bak_ids.insert(base.to_string());
                    }
                }
            }
        }

        let mut candidates = Vec::new();

        // 1. 残留した .tmp 暫定ファイルを検査
        for id in tmp_ids {
            let tmp_path = self.drafts_dir.join(format!("{}.tmp", id));
            let Ok(raw_tmp_content) = fs::read_to_string(&tmp_path) else {
                continue;
            };
            let tmp_content = normalize_line_endings(&raw_tmp_content);
            let main_record = self.load_draft(&id);
            if let Some(ref main) = main_record {
                if main.content == tmp_content {
                    // 正式ファイルと完全一致する残留 .tmp は静かに削除する
                    let _ = fs::remove_file(&tmp_path);
                    continue;
                }
            }

            let tmp_mtime = file_mtime_secs(&tmp_path);
            let metrics = crate::writer::cjk_rules::measure_text(&tmp_content);
            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: extract_title_preview(&id, &tmp_content),
                char_count: metrics.visible_grapheme_count,
                genko_cells: metrics.genko_cells,
                last_modified_secs: tmp_mtime,
            };
            let main_summary = main_record.map(|r| r.summary);

            candidates.push(RecoveryCandidate {
                draft_id: id,
                kind: RecoveryKind::TempFile,
                recovery_path: tmp_path,
                recovery_summary,
                main_summary,
            });
        }

        // 2. 正式ファイル欠損、または読込不能かつ .bak が存在するケースを検査。
        // 空の正式ファイルは、ユーザーが意図的に原稿を空にした有効な保存状態として扱う。
        for id in bak_ids {
            let bak_path = self.drafts_dir.join(format!("{}.bak", id));
            let Ok(raw_bak_content) = fs::read_to_string(&bak_path) else {
                continue;
            };
            let bak_content = normalize_line_endings(&raw_bak_content);
            let main_path = self.drafts_dir.join(&id);
            let (main_broken, main_summary) = if !main_path.is_file() {
                (true, None)
            } else {
                match fs::read_to_string(&main_path) {
                    Ok(_) => (false, None),
                    Err(_) => (true, None),
                }
            };

            if !main_broken {
                continue;
            }

            let bak_mtime = file_mtime_secs(&bak_path);
            let metrics = crate::writer::cjk_rules::measure_text(&bak_content);
            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: extract_title_preview(&id, &bak_content),
                char_count: metrics.visible_grapheme_count,
                genko_cells: metrics.genko_cells,
                last_modified_secs: bak_mtime,
            };

            candidates.push(RecoveryCandidate {
                draft_id: id,
                kind: RecoveryKind::BackupForMissingMain,
                recovery_path: bak_path,
                recovery_summary,
                main_summary,
            });
        }

        candidates.sort_by(|a, b| {
            b.recovery_summary
                .last_modified_secs
                .cmp(&a.recovery_summary.last_modified_secs)
                .then_with(|| a.draft_id.cmp(&b.draft_id))
        });

        candidates
    }

    /// ユーザーの承認後に復旧を適用し、キャッシュを更新する
    pub fn apply_recovery(&mut self, candidate: &RecoveryCandidate) -> io::Result<DraftRecord> {
        fs::create_dir_all(&self.drafts_dir)?;
        let content = normalize_line_endings_owned(fs::read_to_string(&candidate.recovery_path)?);
        let target = self.drafts_dir.join(&candidate.draft_id);

        match candidate.kind {
            RecoveryKind::TempFile => {
                if target.is_file() && fs::read_to_string(&target).is_ok() {
                    let backup = self.drafts_dir.join(format!("{}.bak", candidate.draft_id));
                    if write_backup_best_effort(&target, &backup) {
                        self.last_backup_at
                            .insert(candidate.draft_id.clone(), Instant::now());
                    }
                }
                {
                    let f = OpenOptions::new()
                        .write(true)
                        .open(&candidate.recovery_path)?;
                    f.sync_all()?;
                }
                fs::rename(&candidate.recovery_path, &target)?;
                self.deferred_temp_ids.remove(&candidate.draft_id);
                sync_dir(&self.drafts_dir)?;

                let metrics = crate::writer::cjk_rules::measure_text(&content);
                let summary =
                    self.update_cached_summary(&candidate.draft_id, &content, &target, metrics);
                Ok(DraftRecord { summary, content })
            }
            RecoveryKind::BackupForMissingMain => {
                // 唯一の有効バックアップである .bak を壊れた正式ファイルで上書きしない
                let metrics = crate::writer::cjk_rules::measure_text(&content);
                let summary =
                    self.write_and_replace_target(&candidate.draft_id, &content, false, metrics)?;
                Ok(DraftRecord { summary, content })
            }
        }
    }

    /// ユーザーが破棄を選んだ場合、復旧候補ファイルを削除する
    pub fn discard_recovery(&self, candidate: &RecoveryCandidate) -> io::Result<()> {
        if candidate.recovery_path.exists() {
            fs::remove_file(&candidate.recovery_path)?;
            sync_dir(&self.drafts_dir)?;
        }
        Ok(())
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

        // 5. 成功した場合のみキャッシュを更新
        let summary = self.update_cached_summary(id, content, &target, metrics);
        Ok(summary)
    }

    fn update_cached_summary(
        &mut self,
        id: &str,
        content: &str,
        target: &Path,
        metrics: TextMetrics,
    ) -> DraftSummary {
        let (file_size, mtime_secs, mtime_nanos) = fs::metadata(target)
            .map(|metadata| file_index_metadata(&metadata))
            .unwrap_or((0, 0, 0));
        let index_entry = IndexEntry {
            file_size,
            mtime_secs,
            mtime_nanos,
            char_count: metrics.visible_grapheme_count,
            genko_cells: metrics.genko_cells,
            title_preview: extract_title_preview(id, content),
        };
        let summary = index_entry.summary(id);

        self.cached_summaries.retain(|s| s.id != id);
        self.cached_summaries.insert(0, summary.clone());
        self.index_entries.insert(id.to_string(), index_entry);
        self.index_dirty = true;
        summary
    }
}

impl Drop for DraftRepository {
    fn drop(&mut self) {
        self.flush_index_best_effort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use momoji_test_support::TestSandbox;

    #[test]
    fn line_ending_normalization_borrows_or_reuses_input_when_possible() {
        let borrowed_input = String::from("甲\n乙");
        let borrowed = normalize_line_endings(&borrowed_input);
        assert!(matches!(borrowed, Cow::Borrowed(_)));
        assert_eq!(borrowed.as_ptr(), borrowed_input.as_ptr());

        let owned_input = String::from("甲\n乙");
        let owned_ptr = owned_input.as_ptr();
        let owned = normalize_line_endings_owned(owned_input);
        assert_eq!(owned, "甲\n乙");
        assert_eq!(owned.as_ptr(), owned_ptr);

        assert_eq!(normalize_line_endings("甲\r\n乙\r丙"), "甲\n乙\n丙");
        assert_eq!(
            normalize_line_endings_owned(String::from("甲\r\n乙\r丙")),
            "甲\n乙\n丙"
        );
    }

    #[test]
    fn index_sidecar_hits_cache_without_rereading_and_invalidates_on_change() {
        let sandbox = TestSandbox::new("drafts_index_cache");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "原本標題\n本文").unwrap();
        repo.flush_index_best_effort();

        let index_path = dir.join(INDEX_FILE_NAME);
        assert!(index_path.is_file());
        fs::write(dir.join(".index.tsv.tmp"), "ignored").unwrap();
        assert_eq!(repo.summaries().len(), 1);
        assert!(repo.scan_recovery_candidates().is_empty());

        let raw = fs::read_to_string(&index_path).unwrap();
        let cached_line = raw.lines().nth(1).unwrap();
        let fields: Vec<&str> = cached_line.splitn(7, '\t').collect();
        assert_eq!(fields.len(), 7);
        let sentinel = format!(
            "{}\t{}\t{}\t{}\t424242\t{}\t快取哨兵標題",
            fields[0], fields[1], fields[2], fields[3], fields[5]
        );
        fs::write(&index_path, format!("{}\n{}\n", INDEX_HEADER, sentinel)).unwrap();

        let mut reopened = DraftRepository::open(dir);
        assert_eq!(reopened.summaries().len(), 1);
        assert_eq!(reopened.summaries()[0].title_preview, "快取哨兵標題");
        assert_eq!(reopened.summaries()[0].char_count, 424242);
        assert!(reopened.scan_recovery_candidates().is_empty());

        let updated_content = "更新後真實標題\n新的本文內容";
        fs::write(dir.join("note.txt"), updated_content).unwrap();
        reopened.refresh_index();
        let expected = crate::writer::cjk_rules::measure_text(updated_content);
        assert_eq!(reopened.summaries()[0].title_preview, "更新後真實標題");
        assert_eq!(
            reopened.summaries()[0].char_count,
            expected.visible_grapheme_count
        );
        assert_eq!(reopened.summaries()[0].genko_cells, expected.genko_cells);
        assert!(load_index_entries(&index_path).unwrap()["note.txt"]
            .title_preview
            .contains("更新後"));
    }

    #[test]
    fn corrupt_index_sidecar_falls_back_gracefully_and_rebuilds() {
        let sandbox = TestSandbox::new("drafts_index_corrupt");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "正確標題\n正確本文").unwrap();
        repo.flush_index_best_effort();

        fs::write(
            dir.join(INDEX_FILE_NAME),
            "# wrong-version\nnote.txt\tbroken\n",
        )
        .unwrap();
        let reopened = DraftRepository::open(dir);
        let expected = crate::writer::cjk_rules::measure_text("正確標題\n正確本文");
        assert_eq!(reopened.summaries()[0].title_preview, "正確標題");
        assert_eq!(
            reopened.summaries()[0].char_count,
            expected.visible_grapheme_count
        );
        let rebuilt = fs::read_to_string(dir.join(INDEX_FILE_NAME)).unwrap();
        assert!(rebuilt.starts_with(&format!("{}\n", INDEX_HEADER)));
        assert!(load_index_entries(&dir.join(INDEX_FILE_NAME))
            .unwrap()
            .contains_key("note.txt"));
    }

    #[test]
    fn refresh_index_prefers_unflushed_memory_entries_over_stale_sidecar() {
        let sandbox = TestSandbox::new("drafts_index_unflushed_refresh");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "原本標題\n本文").unwrap();
        repo.flush_index_best_effort();

        // Simulate saving an equal-byte-length title update without flushing `.index.tsv`,
        // while the on-disk `.index.tsv` still has the same (size, mtime) with a stale sentinel
        // (matching FAT32's 2-second mtime resolution).
        let updated_content = "更新標題\n本文";
        repo.save_draft("note.txt", updated_content).unwrap();
        let (file_size, mtime_secs, mtime_nanos) =
            file_index_metadata(&fs::metadata(dir.join("note.txt")).unwrap());
        let index_path = dir.join(INDEX_FILE_NAME);
        let sentinel = format!(
            "note.txt\t{}\t{}\t{}\t424242\t999\t哨兵標題",
            file_size, mtime_secs, mtime_nanos
        );
        fs::write(&index_path, format!("{}\n{}\n", INDEX_HEADER, sentinel)).unwrap();

        repo.refresh_index();

        let expected = crate::writer::cjk_rules::measure_text(updated_content);
        assert_eq!(repo.summaries().len(), 1);
        assert_eq!(repo.summaries()[0].title_preview, "更新標題");
        assert_eq!(
            repo.summaries()[0].char_count,
            expected.visible_grapheme_count
        );
        assert_eq!(repo.summaries()[0].genko_cells, expected.genko_cells);
        assert!(repo.index_dirty);

        repo.flush_index_best_effort();
        assert!(!repo.index_dirty);
        assert_eq!(
            load_index_entries(&index_path).unwrap()["note.txt"].title_preview,
            "更新標題"
        );
    }

    #[test]
    fn save_draft_persists_and_creates_one_backup_per_session() {
        let sandbox = TestSandbox::new("drafts_save");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);

        let s1 = repo.save_draft("note.txt", "第一版").unwrap();
        assert_eq!(s1.char_count, 3);
        assert!(!dir.join("note.txt.tmp").exists());
        assert!(!dir.join("note.txt.bak").exists());

        let s2 = repo.save_draft("note.txt", "第二版内容").unwrap();
        assert_eq!(s2.char_count, 5);
        assert_eq!(
            fs::read_to_string(dir.join("note.txt")).unwrap(),
            "第二版内容"
        );
        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            "第一版"
        );
        repo.save_draft("note.txt", "第三版").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            "第一版"
        );
        assert!(repo.scan_recovery_candidates().is_empty());
    }

    #[test]
    fn resetting_backup_cycle_refreshes_backup_on_next_change() {
        let sandbox = TestSandbox::new("drafts_backup_cycle");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "第一版").unwrap();
        repo.save_draft("note.txt", "第二版").unwrap();
        repo.reset_backup_cycle();
        repo.save_draft("note.txt", "第三版").unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            "第二版"
        );
    }

    #[test]
    fn backup_refreshes_after_the_interval() {
        let sandbox = TestSandbox::new("drafts_backup_interval");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "第一版").unwrap();
        repo.save_draft("note.txt", "第二版").unwrap();
        repo.last_backup_at.insert(
            "note.txt".to_string(),
            Instant::now() - BACKUP_REFRESH_INTERVAL,
        );
        repo.save_draft("note.txt", "第三版").unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            "第二版"
        );
    }

    #[test]
    fn empty_main_does_not_replace_nonempty_backup() {
        let sandbox = TestSandbox::new("drafts_preserve_backup");
        let dir = sandbox.root();
        fs::write(dir.join("note.txt"), "").unwrap();
        fs::write(dir.join("note.txt.bak"), "有效備份").unwrap();
        let mut repo = DraftRepository::open(dir);

        repo.save_draft("note.txt", "新原稿").unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            "有效備份"
        );
    }

    #[test]
    fn loading_and_recovering_normalizes_crlf_and_lone_cr() {
        let sandbox = TestSandbox::new("drafts_line_endings");
        let dir = sandbox.root();
        fs::write(dir.join("note.txt"), "甲\r\n乙\r丙").unwrap();
        let mut repo = DraftRepository::open(dir);

        let loaded = repo.load_draft("note.txt").unwrap();
        assert_eq!(loaded.content, "甲\n乙\n丙");
        let expected = crate::writer::cjk_rules::measure_text(&loaded.content);
        assert_eq!(loaded.summary.char_count, expected.visible_grapheme_count);
        assert_eq!(loaded.summary.genko_cells, expected.genko_cells);

        fs::write(dir.join("note.txt.tmp"), "丁\r\n戊\r己").unwrap();
        let candidate = repo
            .scan_recovery_candidates()
            .into_iter()
            .find(|candidate| candidate.kind == RecoveryKind::TempFile)
            .unwrap();
        let recovered = repo.apply_recovery(&candidate).unwrap();
        assert_eq!(recovered.content, "丁\n戊\n己");
    }

    #[test]
    fn summary_counts_match_text_metrics() {
        let sandbox = TestSandbox::new("drafts_summary_metrics");
        let dir = sandbox.root();
        let content = "か\u{3099}🇯🇵\n2026";
        let expected = crate::writer::cjk_rules::measure_text(content);
        let mut repo = DraftRepository::open(dir);

        let summary = repo.save_draft("note.txt", content).unwrap();

        assert_eq!(summary.char_count, expected.visible_grapheme_count);
        assert_eq!(summary.genko_cells, expected.genko_cells);
    }

    #[test]
    fn saving_unchanged_content_does_not_rewrite_the_draft() {
        let sandbox = TestSandbox::new("drafts_unchanged");
        let dir = sandbox.root();
        let mut repo = DraftRepository::open(dir);
        repo.save_draft("note.txt", "同じ内容").unwrap();
        let target = dir.join("note.txt");
        let modified = fs::metadata(&target).unwrap().modified().unwrap();

        std::thread::sleep(std::time::Duration::from_millis(20));
        repo.save_draft("note.txt", "同じ内容").unwrap();

        assert_eq!(fs::metadata(&target).unwrap().modified().unwrap(), modified);
        assert!(!dir.join("note.txt.bak").exists());
    }

    #[test]
    fn recovery_detects_missing_main_with_backup() {
        let sandbox = TestSandbox::new("drafts_bak");
        let dir = sandbox.root();
        fs::write(dir.join("lost.txt.bak"), "失われた原稿のバックアップ").unwrap();

        let mut repo = DraftRepository::open(dir);
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
        assert!(candidates[0].main_summary.is_none());

        let rec = repo.apply_recovery(&candidates[0]).unwrap();
        assert_eq!(rec.content, "失われた原稿のバックアップ");
        assert_eq!(
            fs::read_to_string(dir.join("lost.txt")).unwrap(),
            "失われた原稿のバックアップ"
        );
        assert!(repo.scan_recovery_candidates().is_empty());
    }

    #[test]
    fn intentional_empty_main_is_not_recovered_from_older_backup() {
        let sandbox = TestSandbox::new("drafts_intentional_empty");
        let dir = sandbox.root();
        fs::write(dir.join("empty.txt"), "").unwrap();
        fs::write(dir.join("empty.txt.bak"), "以前の長い原稿").unwrap();

        let repo = DraftRepository::open(dir);
        let candidates = repo.scan_recovery_candidates();
        assert!(candidates.is_empty());
    }

    #[test]
    fn existing_nonempty_main_with_backup_is_not_corrupted() {
        let sandbox = TestSandbox::new("drafts_valid_main_backup");
        let dir = sandbox.root();
        fs::write(dir.join("doc.txt"), "現在の原稿").unwrap();
        fs::write(dir.join("doc.txt.bak"), "古い原稿").unwrap();

        let repo = DraftRepository::open(dir);
        assert!(repo.scan_recovery_candidates().is_empty());
    }

    #[test]
    fn staging_write_failure_preserves_existing_tmp() {
        let sandbox = TestSandbox::new("drafts_staging_write_failure");
        let dir = sandbox.root();
        fs::write(dir.join("doc.txt"), "正式版").unwrap();
        fs::write(dir.join("doc.txt.tmp"), "復旧可能な暫定版").unwrap();
        fs::create_dir(dir.join("doc.txt.tmp.save")).unwrap();

        let mut repo = DraftRepository::open(dir);
        assert!(repo.save_draft("doc.txt", "新しい版").is_err());
        assert_eq!(
            fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
            "復旧可能な暫定版"
        );
    }

    #[test]
    fn failed_rename_preserves_recoverable_tmp() {
        let sandbox = TestSandbox::new("drafts_rename_failure");
        let dir = sandbox.root();
        fs::create_dir(dir.join("doc.txt")).unwrap();

        let mut repo = DraftRepository::open(dir);
        assert!(repo.save_draft("doc.txt", "新しい版").is_err());
        assert_eq!(
            fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
            "新しい版"
        );
    }

    #[test]
    fn recovery_detects_temp_conflict_and_ignores_identical_tmp() {
        let sandbox = TestSandbox::new("drafts_tmp");
        let dir = sandbox.root();
        fs::write(dir.join("doc.txt"), "正式版").unwrap();
        fs::write(dir.join("doc.txt.tmp"), "未完了の暫定版").unwrap();
        fs::write(dir.join("same.txt"), "同一内容").unwrap();
        fs::write(dir.join("same.txt.tmp"), "同一内容").unwrap();

        let mut repo = DraftRepository::open(dir);
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].draft_id, "doc.txt");
        assert_eq!(candidates[0].kind, RecoveryKind::TempFile);
        assert!(candidates[0].main_summary.is_some());
        assert!(!dir.join("same.txt.tmp").exists());

        let rec = repo.apply_recovery(&candidates[0]).unwrap();
        assert_eq!(rec.content, "未完了の暫定版");
        assert!(!dir.join("doc.txt.tmp").exists());
        assert_eq!(
            fs::read_to_string(dir.join("doc.txt.bak")).unwrap(),
            "正式版"
        );
    }

    #[test]
    fn deferred_temp_recovery_preserves_existing_tmp_across_saves() {
        let sandbox = TestSandbox::new("drafts_deferred_tmp_preserve");
        let dir = sandbox.root();
        fs::write(dir.join("doc.txt"), "正式版").unwrap();
        fs::write(dir.join("doc.txt.tmp"), "保留すべき暫定版").unwrap();

        let mut repo = DraftRepository::open(dir);
        repo.mark_temp_recovery_deferred("doc.txt");

        repo.save_draft("doc.txt", "編集版1").unwrap();
        repo.save_draft("doc.txt", "編集版2").unwrap();

        assert_eq!(fs::read_to_string(dir.join("doc.txt")).unwrap(), "編集版2");
        assert_eq!(
            fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
            "保留すべき暫定版"
        );
        assert!(!dir.join("doc.txt.tmp.save").exists());

        let reopened = DraftRepository::open(dir);
        let candidates = reopened.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].draft_id, "doc.txt");
        assert_eq!(candidates[0].kind, RecoveryKind::TempFile);
    }

    #[test]
    fn deferred_temp_recovery_rename_failure_preserves_existing_tmp() {
        let sandbox = TestSandbox::new("drafts_deferred_tmp_rename_failure");
        let dir = sandbox.root();
        fs::create_dir(dir.join("doc.txt")).unwrap();
        fs::write(dir.join("doc.txt.tmp"), "保留すべき暫定版").unwrap();

        let mut repo = DraftRepository::open(dir);
        repo.mark_temp_recovery_deferred("doc.txt");

        assert!(repo.save_draft("doc.txt", "新しい版").is_err());
        assert_eq!(
            fs::read_to_string(dir.join("doc.txt.tmp")).unwrap(),
            "保留すべき暫定版"
        );
        assert!(!dir.join("doc.txt.tmp.save").exists());
    }
}
