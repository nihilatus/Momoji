use super::index::file_mtime_secs;
use super::*;
use crate::writer::wal;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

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
    let mut stream_a = NormalizedUtf8Stream::with_buf_capacity(File::open(path_a)?, 8192);
    let mut stream_b = NormalizedUtf8Stream::with_buf_capacity(File::open(path_b)?, 8192);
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
    let mut stream = NormalizedUtf8Stream::with_buf_capacity(file, 8192);
    loop {
        match stream.next_chunk() {
            Ok(Some(_)) => {}
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

impl DraftRepository {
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
    pub(super) fn reconcile_wal_files(&mut self) {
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
                let _ = wal::remove_wal_file(&self.drafts_dir, &candidate.draft_id);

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
                let _ = wal::remove_wal_file(&self.drafts_dir, &candidate.draft_id);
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
}
