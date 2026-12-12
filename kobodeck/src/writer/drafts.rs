use std::fs;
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

/// Local manuscript draft storage under `/mnt/onboard/.adds/kobodeck/drafts/`.
/// Uses atomic `.tmp` rename and rolling `.bak` backups so power loss never corrupts a draft.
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
                let content = fs::read_to_string(&path).unwrap_or_default();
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

    pub fn load_or_create_initial(&mut self, preferred_id: Option<&str>) -> DraftRecord {
        if let Some(id) = preferred_id {
            if let Some(rec) = self.load_draft(id) {
                return rec;
            }
        }
        if let Some(first_id) = self.cached_summaries.first().map(|s| s.id.clone()) {
            if let Some(rec) = self.load_draft(&first_id) {
                return rec;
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
        let mtime = fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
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

    pub fn create_new_draft(&mut self) -> DraftRecord {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut seq = 1u32;
        let file_name = loop {
            let candidate = format!("draft_{}_{:02}.txt", now_secs, seq);
            if !self.drafts_dir.join(&candidate).exists() {
                break candidate;
            }
            seq += 1;
        };
        let summary = self.save_draft(&file_name, "");
        DraftRecord {
            summary,
            content: String::new(),
        }
    }

    pub fn save_draft(&mut self, id: &str, content: &str) -> DraftSummary {
        let _ = fs::create_dir_all(&self.drafts_dir);
        let target = self.drafts_dir.join(id);
        if target.is_file() {
            let backup = self.drafts_dir.join(format!("{}.bak", id));
            let _ = fs::copy(&target, &backup);
        }
        let tmp = self.drafts_dir.join(format!("{}.tmp", id));
        if fs::write(&tmp, content).is_ok() {
            let _ = fs::rename(&tmp, &target);
        }
        let mtime = fs::metadata(&target)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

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
