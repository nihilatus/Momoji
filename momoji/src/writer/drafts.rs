use crate::sys_util::{sync_dir, write_atomic_with};
use crate::writer::cjk_rules::{measure_single_paragraph, TextMetrics};
use crate::writer::paragraph_tree::{
    hash_normalized_reader, stream_normalized_paragraphs, DocHash, DocumentSnapshot, ParagraphTree,
};
use crate::writer::wal;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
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

/// Streaming UTF-8 validation + line-ending normalization reader in
/// O(chunk) memory. Yields the normalized byte stream (`\r\n` and lone
/// `\r` become `\n`); illegal UTF-8 or a truncated trailing sequence is
/// reported as [`io::ErrorKind::InvalidData`].
pub(crate) struct NormalizedUtf8Stream<R: Read> {
    reader: R,
    read_buf: Vec<u8>,
    out_buf: Vec<u8>,
    out_pos: usize,
    carry: Vec<u8>,
    skip_leading_lf: bool,
    underlying_eof: bool,
}

impl<R: Read> NormalizedUtf8Stream<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            read_buf: vec![0u8; 8192],
            out_buf: Vec::new(),
            out_pos: 0,
            carry: Vec::new(),
            skip_leading_lf: false,
            underlying_eof: false,
        }
    }

    fn normalize_segment(&mut self, segment: &[u8]) {
        self.out_buf.clear();
        self.out_pos = 0;
        for &byte in segment {
            if self.skip_leading_lf {
                self.skip_leading_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if byte == b'\r' {
                self.out_buf.push(b'\n');
                self.skip_leading_lf = true;
            } else {
                self.out_buf.push(byte);
            }
        }
    }

    /// Refills `out_buf`; returns `false` only at true end-of-stream.
    /// A chunk that normalizes to nothing (e.g. a lone skipped `\n`, or
    /// bytes that are only the start of a multi-byte sequence) keeps the
    /// loop reading instead of being mistaken for EOF.
    fn fill(&mut self) -> io::Result<bool> {
        loop {
            if self.out_pos < self.out_buf.len() {
                return Ok(true);
            }
            if self.underlying_eof {
                return Ok(false);
            }
            let n = match self.reader.read(&mut self.read_buf) {
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            if n == 0 {
                if !self.carry.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "truncated UTF-8 sequence at end of draft",
                    ));
                }
                self.underlying_eof = true;
                return Ok(false);
            }
            if self.carry.is_empty() {
                match std::str::from_utf8(&self.read_buf[..n]) {
                    Ok(_) => {
                        let segment: Vec<u8> = self.read_buf[..n].to_vec();
                        self.normalize_segment(&segment);
                    }
                    Err(err) => {
                        if err.error_len().is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid UTF-8 in draft",
                            ));
                        }
                        let valid_up_to = err.valid_up_to();
                        let segment: Vec<u8> = self.read_buf[..valid_up_to].to_vec();
                        self.carry.extend_from_slice(&self.read_buf[valid_up_to..n]);
                        self.normalize_segment(&segment);
                    }
                }
            } else {
                let mut combined = Vec::with_capacity(self.carry.len() + n);
                combined.extend_from_slice(&self.carry);
                self.carry.clear();
                combined.extend_from_slice(&self.read_buf[..n]);
                match std::str::from_utf8(&combined) {
                    Ok(_) => self.normalize_segment(&combined),
                    Err(err) => {
                        if err.error_len().is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid UTF-8 in draft",
                            ));
                        }
                        let valid_up_to = err.valid_up_to();
                        let mut remainder = [0u8; 4];
                        let remainder_len = combined.len() - valid_up_to;
                        remainder[..remainder_len].copy_from_slice(&combined[valid_up_to..]);
                        self.normalize_segment(&combined[..valid_up_to]);
                        self.carry.extend_from_slice(&remainder[..remainder_len]);
                    }
                }
            }
            if !self.out_buf.is_empty() {
                return Ok(true);
            }
            // Normalized to nothing (skipped LF / incomplete sequence):
            // keep reading the next chunk.
        }
    }
}

impl<R: Read> Read for NormalizedUtf8Stream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.fill()? {
            return Ok(0);
        }
        let available = &self.out_buf[self.out_pos..];
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.out_pos += n;
        if self.out_pos >= self.out_buf.len() {
            self.out_buf.clear();
            self.out_pos = 0;
        }
        Ok(n)
    }
}

fn read_filled<R: Read>(stream: &mut NormalizedUtf8Stream<R>, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

/// Whether two files have identical normalized (`\r\n`/`\r` → `\n`,
/// UTF-8 validated) contents, compared in O(chunk) memory.
pub(crate) fn normalized_files_equal(path_a: &Path, path_b: &Path) -> io::Result<bool> {
    let mut stream_a = NormalizedUtf8Stream::new(File::open(path_a)?);
    let mut stream_b = NormalizedUtf8Stream::new(File::open(path_b)?);
    let mut buf_a = [0u8; 8192];
    let mut buf_b = [0u8; 8192];
    loop {
        let n_a = read_filled(&mut stream_a, &mut buf_a)?;
        let n_b = read_filled(&mut stream_b, &mut buf_b)?;
        if n_a != n_b || buf_a[..n_a] != buf_b[..n_b] {
            return Ok(false);
        }
        if n_a == 0 {
            return Ok(true);
        }
    }
}

/// Whether `path` exists and is strictly valid UTF-8.
pub(crate) fn validate_utf8_file(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut stream = NormalizedUtf8Stream::new(file);
    let mut sink = [0u8; 8192];
    loop {
        match stream.read(&mut sink) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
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

    fn wal_file_fingerprint(path: &Path) -> Option<(u64, DocHash)> {
        if !path.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        hash_normalized_reader(file).ok()
    }

    /// Atomically compacts `tree` onto the main file for `id` without
    /// creating a backup and without ever overwriting an existing
    /// `<id>.tmp` recovery candidate, then updates the index cache.
    fn wal_compact_tree(&mut self, id: &str, tree: &ParagraphTree) -> io::Result<DraftSummary> {
        let snapshot = tree.snapshot();
        let metrics = tree.text_metrics();
        let title_preview = snapshot.first_title_preview(id);
        let tmp_exists = self.drafts_dir.join(format!("{id}.tmp")).exists();
        let req = StreamingWriteRequest {
            drafts_dir: self.drafts_dir.clone(),
            draft_id: id.to_string(),
            snapshot,
            create_backup: false,
            deferred_temp: tmp_exists,
        };
        let outcome = write_snapshot_to_disk(&req)?;
        Ok(self.commit_streaming_write_result(id, metrics, title_preview, &outcome))
    }

    fn load_and_apply_wal(path: &Path, frames: &[wal::WalFrame]) -> io::Result<ParagraphTree> {
        let file = File::open(path)?;
        let mut tree = ParagraphTree::from_reader_normalized(file)?;
        wal::apply_wal_frames(&mut tree, frames)?;
        Ok(tree)
    }

    /// Startup reconciliation of `<drafts_dir>/.wal/*.wal` files
    /// against main-file / `.bak` fingerprints (see `WalReconcileEvent`).
    fn reconcile_wal_files(&mut self) {
        let wal_dir = wal::wal_dir_path(&self.drafts_dir);
        let Ok(entries) = fs::read_dir(&wal_dir) else {
            return;
        };
        let mut wal_ids = BTreeSet::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(base) = name.strip_suffix(".wal") {
                if is_draft_file_name(base) {
                    wal_ids.insert(base.to_string());
                }
            }
        }

        for draft_id in wal_ids {
            let wal_path = wal::wal_file_path(&self.drafts_dir, &draft_id);
            let parsed = match wal::read_wal_file(&wal_path) {
                Ok(parsed) => parsed,
                Err(err) => {
                    let size = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
                    if size > 52 {
                        eprintln!(
                            "[wal] Quarantining corrupt WAL {} ({}): {}",
                            wal_path.display(),
                            draft_id,
                            err
                        );
                        let _ = wal::quarantine_wal_file(&self.drafts_dir, &draft_id, ".corrupt");
                        self.wal_reconcile_events
                            .push(WalReconcileEvent::QuarantinedCorrupt { draft_id });
                    } else {
                        eprintln!(
                            "[wal] Removing invalid WAL {} ({}): {}",
                            wal_path.display(),
                            draft_id,
                            err
                        );
                        let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                    }
                    continue;
                }
            };
            if parsed.uninitialized_slab {
                // Slab zero-fill interrupted by power loss: nothing was
                // ever committed into it, discard silently (not corrupt).
                let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                continue;
            }
            if parsed.frames.is_empty() {
                let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                continue;
            }
            let header = parsed.header.clone();
            let frames = parsed.frames.clone();
            let last = frames.last().expect("frames checked non-empty").clone();
            let main_path = self.drafts_dir.join(&draft_id);
            let main_fingerprint = Self::wal_file_fingerprint(&main_path);

            if let Some((main_len, main_hash)) = main_fingerprint {
                if main_len == last.after_byte_len && main_hash == last.after_doc_hash {
                    // Scenario A: compaction already landed; WAL is stale.
                    let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                    self.wal_reconcile_events
                        .push(WalReconcileEvent::CleanedStale { draft_id });
                } else if main_len == header.base_byte_len && main_hash == header.base_doc_hash {
                    // Scenario B: power loss with uncompacted WAL.
                    match Self::load_and_apply_wal(&main_path, &frames) {
                        Ok(tree) => match self.wal_compact_tree(&draft_id, &tree) {
                            Ok(_) => {
                                let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                                self.wal_reconcile_events
                                    .push(WalReconcileEvent::Recovered {
                                        draft_id,
                                        frames_replayed: frames.len(),
                                    });
                            }
                            Err(err) => {
                                eprintln!(
                                    "[wal] Failed to compact recovered {} ({}): {}; keeping WAL for next startup",
                                    main_path.display(),
                                    draft_id,
                                    err
                                );
                            }
                        },
                        Err(err) => {
                            eprintln!(
                                "[wal] WAL replay failed for {} ({}): {}; quarantining",
                                main_path.display(),
                                draft_id,
                                err
                            );
                            let _ =
                                wal::quarantine_wal_file(&self.drafts_dir, &draft_id, ".corrupt");
                            self.wal_reconcile_events
                                .push(WalReconcileEvent::QuarantinedCorrupt { draft_id });
                        }
                    }
                } else {
                    // Scenario C: main file changed externally since the WAL.
                    let _ = wal::quarantine_wal_file(&self.drafts_dir, &draft_id, ".conflict");
                    self.wal_reconcile_events
                        .push(WalReconcileEvent::QuarantinedConflict { draft_id });
                }
            } else {
                // Main missing/corrupt: only a .bak matching the WAL base
                // can serve as the replay foundation.
                let bak_path = self.backup_path(&draft_id);
                let bak_fingerprint = Self::wal_file_fingerprint(&bak_path);
                if bak_fingerprint == Some((header.base_byte_len, header.base_doc_hash)) {
                    match Self::load_and_apply_wal(&bak_path, &frames) {
                        Ok(tree) => match self.wal_compact_tree(&draft_id, &tree) {
                            Ok(_) => {
                                let _ = wal::remove_wal_file(&self.drafts_dir, &draft_id);
                                self.wal_reconcile_events.push(
                                    WalReconcileEvent::RecoveredFromBackup {
                                        draft_id,
                                        frames_replayed: frames.len(),
                                    },
                                );
                            }
                            Err(err) => {
                                eprintln!(
                                    "[wal] Failed to compact backup-recovered {} ({}): {}; keeping WAL for next startup",
                                    main_path.display(),
                                    draft_id,
                                    err
                                );
                            }
                        },
                        Err(err) => {
                            eprintln!(
                                "[wal] WAL replay from backup failed for {} ({}): {}; quarantining",
                                bak_path.display(),
                                draft_id,
                                err
                            );
                            let _ =
                                wal::quarantine_wal_file(&self.drafts_dir, &draft_id, ".corrupt");
                            self.wal_reconcile_events
                                .push(WalReconcileEvent::QuarantinedCorrupt { draft_id });
                        }
                    }
                } else {
                    let _ = wal::quarantine_wal_file(&self.drafts_dir, &draft_id, ".conflict");
                    self.wal_reconcile_events
                        .push(WalReconcileEvent::QuarantinedConflict { draft_id });
                }
            }
        }
    }

    pub(crate) fn remove_wal_file_for(&self, id: &str) -> io::Result<()> {
        wal::remove_wal_file(&self.drafts_dir, id)
    }

    /// Best-effort emergency slab append used when a synchronous
    /// compaction fails (e.g. disk full): builds ops (including any
    /// pending whole-section swaps) from the last persisted snapshot
    /// to `snapshot` and writes one frame into the pre-allocated
    /// slab. Returns `(active_epoch, new_write_offset, slab_capacity)`
    /// used, or `None` when the content is already exactly the last
    /// persisted state. `wal_epoch == 0` initializes a new slab.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_snapshot_to_wal(
        &self,
        id: &str,
        prev_snapshot: &DocumentSnapshot,
        snapshot: &DocumentSnapshot,
        base_byte_len: u64,
        base_doc_hash: DocHash,
        lsn: u64,
        metrics: TextMetrics,
        wal_epoch: u64,
        write_offset: u64,
        slab_capacity: u64,
        pending_swaps: &[crate::writer::buffer::PendingBlockSwap],
    ) -> io::Result<Option<(u64, u64, u64)>> {
        let initialize_slab = wal_epoch == 0;
        let active_epoch = if initialize_slab { 1 } else { wal_epoch };
        let slab_capacity_used = if slab_capacity > 0 {
            slab_capacity
        } else {
            wal::wal_slab_capacity_for_base(base_byte_len)
        };
        let max_inserted =
            usize::try_from(slab_capacity_used.saturating_sub(write_offset)).unwrap_or(usize::MAX);
        let ops = match crate::writer::save_worker::build_ops_with_swaps(
            prev_snapshot,
            snapshot,
            pending_swaps,
            max_inserted,
        ) {
            crate::writer::save_worker::BuildOpsResult::Identical => return Ok(None),
            crate::writer::save_worker::BuildOpsResult::TooLarge => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "snapshot diff too large for emergency WAL append",
                ));
            }
            crate::writer::save_worker::BuildOpsResult::Ops(ops) => ops,
        };
        let encoded = wal::encode_wal_frame(
            active_epoch,
            lsn,
            &ops,
            snapshot.byte_len() as u64,
            snapshot.doc_hash(),
            u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX),
            u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX),
        )?;
        if !write_offset
            .checked_add(encoded.len() as u64)
            .is_some_and(|end| end <= slab_capacity_used)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "emergency WAL frame does not fit in slab",
            ));
        }
        let new_write_offset = wal::write_slab_frame(
            &self.drafts_dir,
            id,
            active_epoch,
            slab_capacity_used,
            base_byte_len,
            base_doc_hash,
            &encoded,
            write_offset,
            initialize_slab,
        )?;
        Ok(Some((active_epoch, new_write_offset, slab_capacity_used)))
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

                let Ok((metrics, title_preview)) = measure_file_summary(&path, name) else {
                    index_changed = true;
                    continue;
                };
                let index_entry = IndexEntry {
                    file_size,
                    mtime_secs,
                    mtime_nanos,
                    char_count: metrics.visible_grapheme_count,
                    genko_cells: metrics.genko_cells,
                    title_preview,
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

        // 1. 残留した .tmp 暫定ファイルを検査 (streaming, O(1) RAM)
        for id in tmp_ids {
            let tmp_path = self.drafts_dir.join(format!("{}.tmp", id));
            let Ok((tmp_metrics, tmp_title)) = measure_file_summary(&tmp_path, &id) else {
                continue;
            };
            let main_path = self.drafts_dir.join(&id);
            // A main file that is missing or not valid UTF-8 has no summary.
            let main_summary = if main_path.is_file() {
                measure_file_summary(&main_path, &id)
                    .ok()
                    .map(|(metrics, title_preview)| DraftSummary {
                        id: id.clone(),
                        file_name: id.clone(),
                        title_preview,
                        char_count: metrics.visible_grapheme_count,
                        genko_cells: metrics.genko_cells,
                        last_modified_secs: file_mtime_secs(&main_path),
                    })
            } else {
                None
            };
            if main_summary.is_some()
                && matches!(normalized_files_equal(&main_path, &tmp_path), Ok(true))
            {
                // 正式ファイルと完全一致する残留 .tmp は静かに削除する
                let _ = fs::remove_file(&tmp_path);
                continue;
            }

            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: tmp_title,
                char_count: tmp_metrics.visible_grapheme_count,
                genko_cells: tmp_metrics.genko_cells,
                last_modified_secs: file_mtime_secs(&tmp_path),
            };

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
            let main_path = self.drafts_dir.join(&id);
            // Check the main file first: only when it is missing or
            // corrupt is the .bak opened at all (in the normal healthy
            // main case the .bak is never read).
            let main_broken = !main_path.is_file() || !validate_utf8_file(&main_path);
            if !main_broken {
                continue;
            }
            let bak_path = self.drafts_dir.join(format!("{}.bak", id));
            let Ok((bak_metrics, bak_title)) = measure_file_summary(&bak_path, &id) else {
                continue;
            };

            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: bak_title,
                char_count: bak_metrics.visible_grapheme_count,
                genko_cells: bak_metrics.genko_cells,
                last_modified_secs: file_mtime_secs(&bak_path),
            };

            candidates.push(RecoveryCandidate {
                draft_id: id,
                kind: RecoveryKind::BackupForMissingMain,
                recovery_path: bak_path,
                recovery_summary,
                main_summary: None,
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

    /// Streaming counterpart of [`Self::apply_recovery`]: the recovery
    /// file is loaded as a [`ParagraphTree`] without materializing its
    /// full text, then persisted with the same atomic protocol.
    pub fn apply_recovery_tree(
        &mut self,
        candidate: &RecoveryCandidate,
    ) -> io::Result<DraftTreeRecord> {
        fs::create_dir_all(&self.drafts_dir)?;
        let tree = ParagraphTree::from_reader_normalized(File::open(&candidate.recovery_path)?)?;
        let target = self.drafts_dir.join(&candidate.draft_id);

        match candidate.kind {
            RecoveryKind::TempFile => {
                if target.is_file() && validate_utf8_file(&target) {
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

                let metrics = tree.text_metrics();
                let title_preview = tree.snapshot().first_title_preview(&candidate.draft_id);
                let summary = self.update_cached_summary_with_title(
                    &candidate.draft_id,
                    title_preview,
                    &target,
                    metrics,
                );
                Ok(DraftTreeRecord { summary, tree })
            }
            RecoveryKind::BackupForMissingMain => {
                // 唯一の有効バックアップである .bak を壊れた正式ファイルで上書きしない
                let snapshot = tree.snapshot();
                let metrics = tree.text_metrics();
                let title_preview = snapshot.first_title_preview(&candidate.draft_id);
                let req = self.prepare_streaming_write(&candidate.draft_id, snapshot, false);
                let outcome = write_snapshot_to_disk(&req)?;
                let summary = self.commit_streaming_write_result(
                    &candidate.draft_id,
                    metrics,
                    title_preview,
                    &outcome,
                );
                Ok(DraftTreeRecord { summary, tree })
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

    fn update_cached_summary(
        &mut self,
        id: &str,
        content: &str,
        target: &Path,
        metrics: TextMetrics,
    ) -> DraftSummary {
        let title_preview = extract_title_preview(id, content);
        self.update_cached_summary_with_title(id, title_preview, target, metrics)
    }

    fn update_cached_summary_with_title(
        &mut self,
        id: &str,
        title_preview: String,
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
            title_preview,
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
    fn load_draft_tree_and_streaming_refresh_match_legacy_load() {
        let sandbox = TestSandbox::new("drafts_tree_load");
        let dir = sandbox.root();
        fs::write(dir.join("note.txt"), "標題行\r\n本文か\u{3099}\r第三行").unwrap();

        let repo = DraftRepository::open(dir);
        let legacy = repo.load_draft("note.txt").unwrap();
        let streamed = repo.load_draft_tree("note.txt").unwrap();
        assert_eq!(streamed.summary, legacy.summary);
        assert_eq!(streamed.tree.to_string_full(), legacy.content);
        assert_eq!(
            streamed.tree.text_metrics(),
            crate::writer::cjk_rules::measure_text(&legacy.content)
        );

        // Streaming refresh_index rebuilt the same summary from disk.
        let indexed = repo
            .summaries()
            .iter()
            .find(|summary| summary.id == "note.txt")
            .unwrap();
        assert_eq!(indexed.title_preview, legacy.summary.title_preview);
        assert_eq!(indexed.char_count, legacy.summary.char_count);
        assert_eq!(indexed.genko_cells, legacy.summary.genko_cells);
        assert_eq!(
            indexed.last_modified_secs,
            legacy.summary.last_modified_secs
        );

        // Backup streaming load keeps the `<id>.bak` summary identity.
        fs::write(dir.join("note.txt.bak"), "備份標題\r\n備份本文").unwrap();
        let legacy_bak = repo.load_backup("note.txt").unwrap();
        let streamed_bak = repo.load_backup_tree("note.txt").unwrap();
        assert_eq!(streamed_bak.summary, legacy_bak.summary);
        assert_eq!(streamed_bak.tree.to_string_full(), legacy_bak.content);

        // Initial-tree load prefers the requested draft, like the legacy API.
        let mut repo = repo;
        let initial = repo.load_or_create_initial_tree(Some("note.txt")).unwrap();
        assert_eq!(initial.summary.id, "note.txt");
        assert_eq!(initial.tree.to_string_full(), legacy.content);
    }

    #[test]
    fn streaming_scan_removes_equal_tmp_and_reports_differing_tmp() {
        let sandbox = TestSandbox::new("drafts_streaming_tmp_scan");
        let dir = sandbox.root();
        // Main is LF, .tmp is CRLF with identical normalized content.
        fs::write(dir.join("same.txt"), "甲\n乙\n丙").unwrap();
        fs::write(dir.join("same.txt.tmp"), "甲\r\n乙\r丙").unwrap();
        // Differing by one character.
        fs::write(dir.join("diff.txt"), "正式版原稿").unwrap();
        fs::write(dir.join("diff.txt.tmp"), "正式版原稿X").unwrap();
        // Invalid UTF-8 .tmp must be ignored safely.
        fs::write(dir.join("bad.txt"), "正常原稿").unwrap();
        fs::write(dir.join("bad.txt.tmp"), [0xE6, 0xAD, 0xFF]).unwrap();

        let mut repo = DraftRepository::open(dir);
        // Invalid main/tmp handling in refresh must not break indexing.
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1, "candidates={candidates:?}");
        let candidate = &candidates[0];
        assert_eq!(candidate.draft_id, "diff.txt");
        assert_eq!(candidate.kind, RecoveryKind::TempFile);
        let main_expected = crate::writer::cjk_rules::measure_text("正式版原稿");
        let tmp_expected = crate::writer::cjk_rules::measure_text("正式版原稿X");
        let main_summary = candidate.main_summary.as_ref().unwrap();
        assert_eq!(
            main_summary.char_count,
            main_expected.visible_grapheme_count
        );
        assert_eq!(main_summary.genko_cells, main_expected.genko_cells);
        assert_eq!(
            candidate.recovery_summary.char_count,
            tmp_expected.visible_grapheme_count
        );
        assert_eq!(
            candidate.recovery_summary.genko_cells,
            tmp_expected.genko_cells
        );
        assert!(!dir.join("same.txt.tmp").exists(), "equal .tmp removed");
        assert!(
            dir.join("bad.txt.tmp").exists(),
            "invalid .tmp ignored, kept"
        );

        // Streaming recovery applies the .tmp and backs up the old main.
        let recovered = repo.apply_recovery_tree(candidate).unwrap();
        assert_eq!(recovered.tree.to_string_full(), "正式版原稿X");
        assert_eq!(
            fs::read_to_string(dir.join("diff.txt")).unwrap(),
            "正式版原稿X"
        );
        assert_eq!(
            fs::read_to_string(dir.join("diff.txt.bak")).unwrap(),
            "正式版原稿"
        );
        assert!(!dir.join("diff.txt.tmp").exists());
    }

    #[test]
    fn streaming_scan_recovers_corrupt_main_from_backup_without_touching_bak() {
        let sandbox = TestSandbox::new("drafts_streaming_bak_scan");
        let dir = sandbox.root();
        fs::write(dir.join("lost.txt"), [0xFF, 0xFE, 0x41]).unwrap();
        fs::write(dir.join("lost.txt.bak"), "失われた原稿\r\nバックアップ").unwrap();
        let bak_before = fs::read(dir.join("lost.txt.bak")).unwrap();

        let mut repo = DraftRepository::open(dir);
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1, "candidates={candidates:?}");
        assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
        assert!(candidates[0].main_summary.is_none());
        let expected = crate::writer::cjk_rules::measure_text("失われた原稿\nバックアップ");
        assert_eq!(
            candidates[0].recovery_summary.char_count,
            expected.visible_grapheme_count
        );
        assert_eq!(
            candidates[0].recovery_summary.genko_cells,
            expected.genko_cells
        );

        let recovered = repo.apply_recovery_tree(&candidates[0]).unwrap();
        assert_eq!(
            recovered.tree.to_string_full(),
            "失われた原稿\nバックアップ"
        );
        assert_eq!(
            recovered.summary.char_count,
            expected.visible_grapheme_count
        );
        assert_eq!(
            fs::read_to_string(dir.join("lost.txt")).unwrap(),
            "失われた原稿\nバックアップ"
        );
        assert_eq!(
            fs::read(dir.join("lost.txt.bak")).unwrap(),
            bak_before,
            ".bak must never be overwritten by backup recovery"
        );
        assert!(repo.scan_recovery_candidates().is_empty());
    }

    fn write_append_wal(dir: &Path, id: &str, base: &str, inserted: &str) {
        use crate::writer::paragraph_tree::ByteReplaceOp;
        let base_tree = ParagraphTree::from_str(base);
        let mut after_tree = base_tree.clone();
        after_tree.replace_byte_range(after_tree.byte_len(), after_tree.byte_len(), inserted);
        let ops = vec![ByteReplaceOp {
            start_byte: base_tree.byte_len() as u64,
            old_len: 0,
            inserted: inserted.as_bytes().to_vec(),
        }];
        let metrics = after_tree.text_metrics();
        let wal_ops: Vec<wal::WalOp> = ops.into_iter().map(wal::WalOp::Replace).collect();
        wal::append_wal_frame(
            dir,
            id,
            wal::WAL_EPOCH,
            base_tree.byte_len() as u64,
            base_tree.doc_hash(),
            1,
            &wal_ops,
            after_tree.byte_len() as u64,
            after_tree.doc_hash(),
            u32::try_from(metrics.visible_grapheme_count).unwrap_or(u32::MAX),
            u32::try_from(metrics.genko_cells).unwrap_or(u32::MAX),
        )
        .unwrap();
    }

    #[test]
    fn wal_reconcile_scenario_a_cleans_stale_wal() {
        let sandbox = TestSandbox::new("wal_reconcile_a");
        let dir = sandbox.root();
        let base = "旧基準です\n";
        let inserted = "圧實済み追加\n";
        let after = format!("{base}{inserted}");
        fs::write(dir.join("note.txt"), &after).unwrap();
        write_append_wal(dir, "note.txt", base, inserted);

        let mut repo = DraftRepository::open(dir);
        assert_eq!(
            repo.take_wal_reconcile_events(),
            vec![WalReconcileEvent::CleanedStale {
                draft_id: "note.txt".to_string()
            }]
        );
        assert!(!wal::wal_file_path(dir, "note.txt").exists());
        assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
    }

    #[test]
    fn wal_reconcile_scenario_b_recovers_and_preserves_tmp() {
        let sandbox = TestSandbox::new("wal_reconcile_b");
        let dir = sandbox.root();
        let base = "基準原稿です\n";
        let inserted = "復元追加です\n";
        let after = format!("{base}{inserted}");
        fs::write(dir.join("note.txt"), base).unwrap();
        fs::write(dir.join("note.txt.tmp"), "保留中の暫定原稿").unwrap();
        write_append_wal(dir, "note.txt", base, inserted);

        let mut repo = DraftRepository::open(dir);
        assert_eq!(
            repo.take_wal_reconcile_events(),
            vec![WalReconcileEvent::Recovered {
                draft_id: "note.txt".to_string(),
                frames_replayed: 1
            }]
        );
        assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
        assert!(!wal::wal_file_path(dir, "note.txt").exists());
        assert_eq!(
            fs::read_to_string(dir.join("note.txt.tmp")).unwrap(),
            "保留中の暫定原稿",
            "existing .tmp recovery candidate must be preserved verbatim"
        );
    }

    #[test]
    fn wal_reconcile_scenario_c_quarantines_external_edit() {
        let sandbox = TestSandbox::new("wal_reconcile_c");
        let dir = sandbox.root();
        let base = "基準原稿です\n";
        let external = "PCで外部編集した原稿\n";
        fs::write(dir.join("note.txt"), external).unwrap();
        write_append_wal(dir, "note.txt", base, "WAL側の追加\n");
        let wal_before = fs::read(wal::wal_file_path(dir, "note.txt")).unwrap();

        let mut repo = DraftRepository::open(dir);
        assert_eq!(
            repo.take_wal_reconcile_events(),
            vec![WalReconcileEvent::QuarantinedConflict {
                draft_id: "note.txt".to_string()
            }]
        );
        assert_eq!(
            fs::read_to_string(dir.join("note.txt")).unwrap(),
            external,
            "externally edited main file must never be overwritten"
        );
        assert!(!wal::wal_file_path(dir, "note.txt").exists());
        let conflict_path = wal::wal_dir_path(dir).join("note.txt.wal.conflict");
        assert_eq!(fs::read(&conflict_path).unwrap(), wal_before);
    }

    #[test]
    fn wal_reconcile_scenario_d_recovers_from_matching_backup() {
        let sandbox = TestSandbox::new("wal_reconcile_d");
        let dir = sandbox.root();
        let base = "備份基準です\n";
        let inserted = "備份から復元追加\n";
        let after = format!("{base}{inserted}");
        fs::write(dir.join("note.txt"), [0xFF, 0xFE, 0x41]).unwrap();
        fs::write(dir.join("note.txt.bak"), base).unwrap();
        write_append_wal(dir, "note.txt", base, inserted);

        let mut repo = DraftRepository::open(dir);
        assert_eq!(
            repo.take_wal_reconcile_events(),
            vec![WalReconcileEvent::RecoveredFromBackup {
                draft_id: "note.txt".to_string(),
                frames_replayed: 1
            }]
        );
        assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), after);
        assert_eq!(
            fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
            base,
            ".bak must be preserved byte-for-byte"
        );
        assert!(!wal::wal_file_path(dir, "note.txt").exists());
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
