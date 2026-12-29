use super::*;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IndexEntry {
    pub(super) file_size: u64,
    pub(super) mtime_secs: u64,
    pub(super) mtime_nanos: u32,
    pub(super) char_count: usize,
    pub(super) genko_cells: usize,
    pub(super) title_preview: String,
}

impl IndexEntry {
    pub(super) fn matches_metadata(
        &self,
        file_size: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
    ) -> bool {
        mtime_secs > 0
            && self.file_size == file_size
            && self.mtime_secs == mtime_secs
            && self.mtime_nanos == mtime_nanos
    }

    pub(super) fn summary(&self, file_name: &str) -> DraftSummary {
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

pub(super) fn file_index_metadata(metadata: &fs::Metadata) -> (u64, u64, u32) {
    let (mtime_secs, mtime_nanos) = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
        .unwrap_or((0, 0));
    (metadata.len(), mtime_secs, mtime_nanos)
}

pub(super) fn file_mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| file_index_metadata(&metadata).1)
        .unwrap_or(0)
}

pub(super) fn index_header_for_config(config: TextMetricsConfig) -> Cow<'static, str> {
    let cols = config.normalized_genko_cols();
    if config.projection_mode == InlineProjectionMode::ExplicitRuby
        && cols == crate::writer::cjk_rules::GENKO_COLS
    {
        return Cow::Borrowed(INDEX_HEADER);
    }
    let mode_tag = match config.projection_mode {
        InlineProjectionMode::ExplicitRuby => "ruby",
        InlineProjectionMode::Plain => "plain",
    };
    Cow::Owned(format!("{INDEX_HEADER} mode={mode_tag} cols={cols}"))
}

pub(super) fn load_index_entries(
    path: &Path,
    expected_header: &str,
) -> io::Result<HashMap<String, IndexEntry>> {
    let raw = fs::read_to_string(path)?;
    let mut lines = raw.lines();
    if lines.next() != Some(expected_header) {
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

impl DraftRepository {
    pub fn refresh_index(&mut self) {
        let index_path = self.drafts_dir.join(INDEX_FILE_NAME);
        let expected_header = index_header_for_config(self.metrics_config);
        let loaded_index = load_index_entries(&index_path, &expected_header);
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

                let Ok((metrics, title_preview)) =
                    measure_file_summary_with_config(&path, name, self.metrics_config)
                else {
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
        let header = index_header_for_config(self.metrics_config);
        let _ = writeln!(contents, "{}", header);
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

    pub(super) fn update_cached_summary(
        &mut self,
        id: &str,
        content: &str,
        target: &Path,
        metrics: TextMetrics,
    ) -> DraftSummary {
        let title_preview =
            extract_title_preview_with_mode(id, content, self.metrics_config.projection_mode);
        self.update_cached_summary_with_title(id, title_preview, target, metrics)
    }

    pub(super) fn update_cached_summary_with_title(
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
