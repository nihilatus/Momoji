use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TITLE_CHARS: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSummary {
    pub id: String,
    pub file_name: String,
    pub title_preview: String,
    pub char_count: usize,
    pub last_modified_secs: u64,
}

#[derive(Debug, Clone)]
pub struct DraftRecord {
    pub summary: DraftSummary,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    /// 正式文件不存在（或無法讀取／異常為空），但存在可用 .bak 備份
    BackupForMissingMain,
    /// 存在殘留的 .tmp 暫存檔（且與正式檔內容不同，或正式檔不存在）
    TempFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCandidate {
    pub draft_id: String,
    pub kind: RecoveryKind,
    pub recovery_path: PathBuf,
    pub recovery_summary: DraftSummary,
    /// 若正式文件存在且可讀，提供其摘要供 UI 比較字數與修改時間
    pub main_summary: Option<DraftSummary>,
    /// 恢復來源時間戳是否不早於正式文件（若無正式文件則為 true）
    pub is_recovery_newer: bool,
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

fn file_mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// 同步父目錄，盡可能確保 rename / remove 目錄項已持久化
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let d = File::open(dir)?;
        match d.sync_all() {
            Ok(()) => Ok(()),
            // 部分嵌入式檔案系統（例如特定 FAT32 / FUSE 掛載）不支援對目錄執行 fsync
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

/// 以原子方式更新 .bak 備份；失敗不阻斷已完成的 .tmp 主存檔，避免磁碟緊繃時救不回新內容
fn write_backup_best_effort(target: &Path, backup: &Path) {
    let backup_tmp = append_suffix(backup, ".tmp");
    let res = (|| -> io::Result<()> {
        let bytes = fs::read(target)?;
        {
            let mut f = File::create(&backup_tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        fs::rename(&backup_tmp, backup)?;
        Ok(())
    })();

    if res.is_err() {
        let _ = fs::remove_file(&backup_tmp);
    }
}

/// Local manuscript draft storage under `/mnt/onboard/.adds/kobodeck/drafts/`.
/// Uses atomic `.tmp` + `sync_all` + rename + dir sync and rolling `.bak` backups.
pub struct DraftRepository {
    drafts_dir: PathBuf,
    cached_summaries: Vec<DraftSummary>,
}

impl DraftRepository {
    pub fn open(drafts_dir: impl AsRef<Path>) -> Self {
        let dir = drafts_dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        let mut repo = Self {
            drafts_dir: dir,
            cached_summaries: Vec::new(),
        };
        repo.refresh_index();
        repo
    }

    pub fn summaries(&self) -> &[DraftSummary] {
        &self.cached_summaries
    }

    pub fn refresh_index(&mut self) {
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
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                list.push(DraftSummary {
                    id: name.to_string(),
                    file_name: name.to_string(),
                    title_preview: extract_title_preview(name, &content),
                    char_count: content.chars().count(),
                    last_modified_secs: mtime,
                });
            }
        }
        list.sort_by(|a, b| {
            b.last_modified_secs
                .cmp(&a.last_modified_secs)
                .then_with(|| b.file_name.cmp(&a.file_name))
        });
        self.cached_summaries = list;
    }

    pub fn load_or_create_initial(&mut self, preferred_id: Option<&str>) -> io::Result<DraftRecord> {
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

    pub fn load_draft(&self, id: &str) -> Option<DraftRecord> {
        let path = self.drafts_dir.join(id);
        if !path.is_file() {
            return None;
        }
        let content = fs::read_to_string(&path).ok()?;
        let mtime = file_mtime_secs(&path);
        Some(DraftRecord {
            summary: DraftSummary {
                id: id.to_string(),
                file_name: id.to_string(),
                title_preview: extract_title_preview(id, &content),
                char_count: content.chars().count(),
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

    /// 原子存檔：
    /// 1. 寫入 `.tmp`
    /// 2. `sync_all()` 確保暫存檔寫入儲存裝置
    /// 3. （若有舊檔）更新 `.bak` 備份
    /// 4. `rename` 替換正式文件
    /// 5. 同步父目錄，全部成功後才更新快取並回傳 `Ok(DraftSummary)`
    pub fn save_draft(&mut self, id: &str, content: &str) -> io::Result<DraftSummary> {
        self.write_and_replace_target(id, content, true)
    }

    /// 啟動時掃描需要提示使用者恢復的檔案：
    /// - 正式文件正常且無相異 `.tmp`：不會回傳候選
    /// - 正式文件不存在（或損毀／異常為空）但 `.bak` 存在：回傳 `BackupForMissingMain`
    /// - `.tmp` 存在且內容與正式檔不同（或正式檔不存在）：回傳 `TempFile`（含雙方版本與時間比較）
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

        // 1. 檢查殘留的 .tmp 暫存檔
        for id in tmp_ids {
            let tmp_path = self.drafts_dir.join(format!("{}.tmp", id));
            let Ok(tmp_content) = fs::read_to_string(&tmp_path) else {
                continue;
            };
            let main_record = self.load_draft(&id);
            if let Some(ref main) = main_record {
                if main.content == tmp_content {
                    // 與正式檔完全一致的殘留 .tmp 直接靜默清理，不干擾使用者
                    let _ = fs::remove_file(&tmp_path);
                    continue;
                }
            }

            let tmp_mtime = file_mtime_secs(&tmp_path);
            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: extract_title_preview(&id, &tmp_content),
                char_count: tmp_content.chars().count(),
                last_modified_secs: tmp_mtime,
            };
            let main_summary = main_record.map(|r| r.summary);
            let is_recovery_newer = main_summary
                .as_ref()
                .map_or(true, |m| tmp_mtime >= m.last_modified_secs);

            candidates.push(RecoveryCandidate {
                draft_id: id,
                kind: RecoveryKind::TempFile,
                recovery_path: tmp_path,
                recovery_summary,
                main_summary,
                is_recovery_newer,
            });
        }

        // 2. 檢查正式檔遺失／異常但 .bak 存在的情況
        for id in bak_ids {
            let bak_path = self.drafts_dir.join(format!("{}.bak", id));
            let Ok(bak_content) = fs::read_to_string(&bak_path) else {
                continue;
            };
            let main_path = self.drafts_dir.join(&id);
            let (main_broken, main_summary) = if !main_path.is_file() {
                (true, None)
            } else {
                match fs::read_to_string(&main_path) {
                    Ok(main_content) => {
                        if main_content.is_empty() && !bak_content.is_empty() {
                            let summary = DraftSummary {
                                id: id.clone(),
                                file_name: id.clone(),
                                title_preview: extract_title_preview(&id, &main_content),
                                char_count: 0,
                                last_modified_secs: file_mtime_secs(&main_path),
                            };
                            (true, Some(summary))
                        } else {
                            (false, None)
                        }
                    }
                    Err(_) => (true, None),
                }
            };

            if !main_broken {
                continue;
            }

            let bak_mtime = file_mtime_secs(&bak_path);
            let recovery_summary = DraftSummary {
                id: id.clone(),
                file_name: id.clone(),
                title_preview: extract_title_preview(&id, &bak_content),
                char_count: bak_content.chars().count(),
                last_modified_secs: bak_mtime,
            };
            let is_recovery_newer = main_summary
                .as_ref()
                .map_or(true, |m| bak_mtime >= m.last_modified_secs);

            candidates.push(RecoveryCandidate {
                draft_id: id,
                kind: RecoveryKind::BackupForMissingMain,
                recovery_path: bak_path,
                recovery_summary,
                main_summary,
                is_recovery_newer,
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

    /// 執行使用者確認後的恢復動作，並更新索引快取
    pub fn apply_recovery(&mut self, candidate: &RecoveryCandidate) -> io::Result<DraftRecord> {
        fs::create_dir_all(&self.drafts_dir)?;
        let content = fs::read_to_string(&candidate.recovery_path)?;
        let target = self.drafts_dir.join(&candidate.draft_id);

        match candidate.kind {
            RecoveryKind::TempFile => {
                if target.is_file() && fs::read_to_string(&target).is_ok() {
                    let backup = self.drafts_dir.join(format!("{}.bak", candidate.draft_id));
                    write_backup_best_effort(&target, &backup);
                }
                // 直接同步並原子 rename 該 .tmp，避免重新覆寫時若空間不足反而毀掉暫存檔
                {
                    let f = OpenOptions::new()
                        .write(true)
                        .open(&candidate.recovery_path)?;
                    f.sync_all()?;
                }
                fs::rename(&candidate.recovery_path, &target)?;
                sync_dir(&self.drafts_dir)?;

                let summary = self.update_cached_summary(&candidate.draft_id, &content, &target);
                Ok(DraftRecord { summary, content })
            }
            RecoveryKind::BackupForMissingMain => {
                // 不覆蓋現有 .bak，避免把損毀／空白的正式檔覆寫進唯一備份
                let summary =
                    self.write_and_replace_target(&candidate.draft_id, &content, false)?;
                Ok(DraftRecord { summary, content })
            }
        }
    }

    /// 使用者選擇放棄恢復時，清理該恢復來源檔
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
    ) -> io::Result<DraftSummary> {
        fs::create_dir_all(&self.drafts_dir)?;
        let target = self.drafts_dir.join(id);
        let tmp = self.drafts_dir.join(format!("{}.tmp", id));

        // 1. 寫入 .tmp 並 2. sync_all() 確保暫存檔刷入磁碟
        let write_res = (|| -> io::Result<()> {
            let mut f = File::create(&tmp)?;
            f.write_all(content.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }

        if create_backup && target.is_file() {
            let backup = self.drafts_dir.join(format!("{}.bak", id));
            write_backup_best_effort(&target, &backup);
        }

        // 3. 原子 rename 替換正式文件
        fs::rename(&tmp, &target)?;

        // 4. 同步父目錄確保 rename 持久性
        sync_dir(&self.drafts_dir)?;

        // 5. 全部成功才更新快取狀態
        let summary = self.update_cached_summary(id, content, &target);
        Ok(summary)
    }

    fn update_cached_summary(&mut self, id: &str, content: &str, target: &Path) -> DraftSummary {
        let mtime = file_mtime_secs(target);
        let summary = DraftSummary {
            id: id.to_string(),
            file_name: id.to_string(),
            title_preview: extract_title_preview(id, content),
            char_count: content.chars().count(),
            last_modified_secs: mtime,
        };

        self.cached_summaries.retain(|s| s.id != id);
        self.cached_summaries.insert(0, summary.clone());
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kobodeck_drafts_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_draft_persists_and_rotates_backup() {
        let dir = temp_test_dir("save");
        let mut repo = DraftRepository::open(&dir);

        let s1 = repo.save_draft("note.txt", "第一版").unwrap();
        assert_eq!(s1.char_count, 3);
        assert!(!dir.join("note.txt.tmp").exists());
        assert!(!dir.join("note.txt.bak").exists());

        let s2 = repo.save_draft("note.txt", "第二版內容").unwrap();
        assert_eq!(s2.char_count, 5);
        assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), "第二版內容");
        assert_eq!(fs::read_to_string(dir.join("note.txt.bak")).unwrap(), "第一版");
        assert!(repo.scan_recovery_candidates().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_detects_missing_main_with_backup() {
        let dir = temp_test_dir("bak");
        fs::write(dir.join("lost.txt.bak"), "遺失草稿的備份").unwrap();

        let mut repo = DraftRepository::open(&dir);
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].kind, RecoveryKind::BackupForMissingMain);
        assert!(candidates[0].main_summary.is_none());

        let rec = repo.apply_recovery(&candidates[0]).unwrap();
        assert_eq!(rec.content, "遺失草稿的備份");
        assert_eq!(
            fs::read_to_string(dir.join("lost.txt")).unwrap(),
            "遺失草稿的備份"
        );
        assert!(repo.scan_recovery_candidates().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_detects_temp_conflict_and_ignores_identical_tmp() {
        let dir = temp_test_dir("tmp");
        fs::write(dir.join("doc.txt"), "正式版本").unwrap();
        fs::write(dir.join("doc.txt.tmp"), "未完成的暫存版本").unwrap();
        fs::write(dir.join("same.txt"), "相同內容").unwrap();
        fs::write(dir.join("same.txt.tmp"), "相同內容").unwrap();

        let mut repo = DraftRepository::open(&dir);
        let candidates = repo.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].draft_id, "doc.txt");
        assert_eq!(candidates[0].kind, RecoveryKind::TempFile);
        assert!(candidates[0].main_summary.is_some());
        assert!(!dir.join("same.txt.tmp").exists());

        let rec = repo.apply_recovery(&candidates[0]).unwrap();
        assert_eq!(rec.content, "未完成的暫存版本");
        assert!(!dir.join("doc.txt.tmp").exists());
        assert_eq!(fs::read_to_string(dir.join("doc.txt.bak")).unwrap(), "正式版本");

        let _ = fs::remove_dir_all(&dir);
    }
}
