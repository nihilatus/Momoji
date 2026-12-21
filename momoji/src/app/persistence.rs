use super::{DocumentId, DocumentState, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::config::AppConfig;
use crate::ime::LearningSaveSnapshot;
use crate::ui::MenuTab;
use crate::writer::save_worker::{
    BackgroundSaveWorker, ConfigSaveDone, ConfigSavePart, DraftSaveDone, DraftSavePart,
    DraftWriteMode, DraftWriteOutcome, LearningSaveDone, LearningSavePart, SaveJob, SaveJobDone,
};
use crate::writer::wal::{wal_slab_capacity_for_base, WAL_COMPACT_MAX_FRAMES, WAL_MIN_FILE_BYTES};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FLUSH_RETRY_BACKOFF: Duration = Duration::from_secs(10);
/// Above this many learned-frequency entries, the background autosave
/// stretches learning-only writes to a 5-minute period so long novels
/// do not rewrite a large `learned_freq.tsv` on FAT32 every 30 seconds.
/// Forced flushes (`flush_all_dirty_detailed`) ignore this period.
const LARGE_LEARNING_THRESHOLD: usize = 2_000;
const LARGE_LEARNING_AUTOSAVE_INTERVAL: Duration = Duration::from_secs(300);

#[derive(Clone, Copy)]
pub(super) struct FlushOptions {
    pub commit_ime: bool,
    pub show_notice: bool,
    pub respect_backoff: bool,
}

impl FlushOptions {
    pub fn forced(show_notice: bool) -> Self {
        Self {
            commit_ime: true,
            show_notice,
            respect_backoff: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceOutcome {
    Saved,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlushResult {
    pub manuscript: PersistenceOutcome,
    pub configuration: PersistenceOutcome,
    pub ime_learning: PersistenceOutcome,
}

impl FlushResult {
    pub fn manuscript_saved(&self) -> bool {
        matches!(self.manuscript, PersistenceOutcome::Saved)
    }

    pub fn all_saved(&self) -> bool {
        self.manuscript_saved()
            && matches!(self.configuration, PersistenceOutcome::Saved)
            && matches!(self.ime_learning, PersistenceOutcome::Saved)
    }

    pub fn auxiliary_failure_label(&self) -> Option<&'static str> {
        let config_failed = !matches!(self.configuration, PersistenceOutcome::Saved);
        let learning_failed = !matches!(self.ime_learning, PersistenceOutcome::Saved);
        match (config_failed, learning_failed) {
            (true, true) => Some("設定・学習の保存失敗"),
            (true, false) => Some("設定の保存失敗"),
            (false, true) => Some("学習辞書の保存失敗"),
            (false, false) => None,
        }
    }
}

/// Adaptive autosave ceiling by manuscript size: larger files wait
/// longer between whole-file background writes (their rewrite cost on
/// FAT32 grows with size), capped at 120 seconds.
pub(super) fn autosave_ceiling_for_bytes(byte_len: usize) -> Duration {
    const KIB: usize = 1024;
    if byte_len <= 256 * KIB {
        Duration::from_secs(30)
    } else if byte_len <= 1024 * KIB {
        Duration::from_secs(60)
    } else if byte_len <= 4 * 1024 * KIB {
        Duration::from_secs(90)
    } else {
        Duration::from_secs(120)
    }
}

/// Whether `doc` is due for a background autosave at `now`: the shared
/// 30-second quiet period must have elapsed since the first dirty
/// marking, and then either the document is WAL-eligible (plain 30s
/// trigger), the size-adaptive ceiling is reached, or — for large
/// files (> 256 KiB) — the user has been idle for 10 seconds since
/// the last edit.
pub(super) fn is_doc_autosave_due(doc: &DocumentState, now: Instant) -> bool {
    let Some(dirty_since) = doc.dirty_since() else {
        return false;
    };
    if now.duration_since(dirty_since) < AUTOSAVE_INTERVAL {
        return false;
    }
    let byte_len = doc.buffer.byte_len();
    // WAL-eligible large files only append a few KB per save, so they
    // keep the plain 30-second trigger instead of the Phase 1
    // size-adaptive ceiling backoff.
    if byte_len > WAL_MIN_FILE_BYTES
        && doc.last_persisted_snapshot().is_some()
        && doc.base_disk_fingerprint().is_some()
    {
        return true;
    }
    if now.duration_since(dirty_since) >= autosave_ceiling_for_bytes(byte_len) {
        return true;
    }
    byte_len > 256 * 1024
        && doc
            .last_edit_at()
            .is_some_and(|last_edit| now.duration_since(last_edit) >= Duration::from_secs(10))
}

/// Persistence-side state: config dirty tracking, the background
/// save worker, and the shared 30-second silent-flush bookkeeping
/// (per-document dirty-since lives on `DocumentState`; the learning
/// dirty-since is frozen here for virtual-time advances).
pub(super) struct PersistenceState {
    config_path: PathBuf,
    config_dirty: bool,
    config_dirty_since: Option<Instant>,
    last_saved_config: AppConfig,
    /// Config snapshot handed to the in-flight background job; moved into
    /// `last_saved_config` only when that job's config part completes
    /// successfully (the worker itself carries no config copy).
    in_flight_saved_config: Option<AppConfig>,
    async_autosave: bool,
    save_worker: Option<BackgroundSaveWorker>,
    last_background_save_doc: Option<DocumentId>,
    /// A Draft-tab visit deferred its index refresh because a
    /// background save was in flight; honored on save completion.
    draft_index_refresh_pending: bool,
    flush_retry_after: Option<Instant>,
    /// Frozen `(user-store learning instant, offset-adjusted instant)` so
    /// virtual-time advances preserve the original shared-flush semantics.
    learning_dirty_cache: Option<(Instant, Instant)>,
}

impl PersistenceState {
    pub(super) fn new(config_path: PathBuf, last_saved_config: AppConfig) -> Self {
        Self {
            config_path,
            config_dirty: false,
            config_dirty_since: None,
            last_saved_config,
            in_flight_saved_config: None,
            async_autosave: false,
            save_worker: None,
            last_background_save_doc: None,
            draft_index_refresh_pending: false,
            flush_retry_after: None,
            learning_dirty_cache: None,
        }
    }

    pub(super) fn mark_config_dirty(&mut self, now: Instant) {
        self.config_dirty = true;
        if self.config_dirty_since.is_none() {
            self.config_dirty_since = Some(now);
        }
    }

    /// Reconciles the config dirty flag with `config` after an update:
    /// divergent from the last saved config marks dirty (starting the
    /// quiet period once), reverting to the saved values clears it.
    pub(super) fn sync_config_dirty(&mut self, config: &AppConfig, now: Instant) {
        if *config != self.last_saved_config {
            self.mark_config_dirty(now);
        } else {
            self.config_dirty = false;
            self.config_dirty_since = None;
        }
    }

    pub(super) fn mark_draft_index_refresh_pending(&mut self) {
        self.draft_index_refresh_pending = true;
    }

    pub(super) fn clear_draft_index_refresh_pending(&mut self) {
        self.draft_index_refresh_pending = false;
    }

    pub(super) fn draft_index_refresh_pending(&self) -> bool {
        self.draft_index_refresh_pending
    }

    /// Test-only: drop the flush-retry backoff deadline so the next
    /// autosave tick is not suppressed.
    #[cfg(test)]
    pub(super) fn clear_flush_retry_after(&mut self) {
        self.flush_retry_after = None;
    }

    pub(super) fn save_config(&mut self, config: &AppConfig) -> bool {
        if !self.config_dirty {
            return true;
        }
        match config.save_file(&self.config_path) {
            Ok(()) => {
                self.config_dirty = false;
                self.config_dirty_since = None;
                self.last_saved_config = config.clone();
                true
            }
            Err(err) => {
                eprintln!(
                    "[config] Failed to save {}: {}",
                    self.config_path.display(),
                    err
                );
                false
            }
        }
    }

    /// Enables background autosave and lazily spawns the save worker thread.
    pub(super) fn enable_async_autosave(&mut self) {
        self.async_autosave = true;
        if self.save_worker.is_none() {
            self.save_worker = Some(BackgroundSaveWorker::spawn());
        }
    }

    pub(super) fn worker_is_busy(&self) -> bool {
        self.save_worker.as_ref().is_some_and(|w| w.is_busy())
    }

    pub(super) fn try_recv_done(&mut self) -> Option<SaveJobDone> {
        let was_busy = self.worker_is_busy();
        let done = match &mut self.save_worker {
            Some(worker) => worker.try_recv_done(),
            None => None,
        };
        if was_busy && done.is_none() && !self.worker_is_busy() {
            // Worker thread died without reporting: never keep its
            // in-flight config snapshot around as a stale save point.
            self.in_flight_saved_config = None;
        }
        done
    }

    pub(super) fn wait_done(&mut self) -> Option<SaveJobDone> {
        let was_busy = self.worker_is_busy();
        let done = match &mut self.save_worker {
            Some(worker) => worker.wait_done(),
            None => None,
        };
        if was_busy && done.is_none() && !self.worker_is_busy() {
            self.in_flight_saved_config = None;
        }
        done
    }

    pub(super) fn shutdown_worker(&mut self) {
        self.in_flight_saved_config = None;
        if let Some(worker) = &mut self.save_worker {
            worker.shutdown();
        }
    }
}

impl WriterApp {
    pub fn config_path(&self) -> &std::path::Path {
        &self.persistence.config_path
    }

    pub fn config_dirty(&self) -> bool {
        self.persistence.config_dirty
    }

    pub fn mark_config_dirty(&mut self) {
        let now = self.now();
        self.persistence.mark_config_dirty(now);
    }

    pub fn save_config(&mut self) -> bool {
        // Field-level borrow stays disjoint from `&mut self.persistence`.
        let config = &self.config;
        self.persistence.save_config(config)
    }

    /// Enables background autosave and lazily spawns the save worker thread.
    /// `WriterApp::new` leaves this off so unit/integration tests stay
    /// deterministic; `main` enables it for the real device loop.
    pub fn enable_async_autosave(&mut self) {
        self.persistence.enable_async_autosave();
    }

    pub fn async_autosave_enabled(&self) -> bool {
        self.persistence.async_autosave
    }

    pub(super) fn save_worker_is_busy(&self) -> bool {
        self.persistence.worker_is_busy()
    }

    /// Synchronization fence: blocks until any in-flight background save
    /// finishes and applies its completion. Every synchronous save / draft
    /// switch entry point drains first so disk writes never race.
    pub fn drain_in_flight_save(&mut self) {
        if !crate::sys_util::perf_debug_enabled() {
            if let Some(done) = self.persistence.wait_done() {
                self.apply_async_save_done(done);
            }
            return;
        }
        let was_busy = self.persistence.worker_is_busy();
        let t_total = Instant::now();
        let t_wait = Instant::now();
        let done = self.persistence.wait_done();
        let wait_us = crate::sys_util::duration_us(t_wait.elapsed());
        let had_done = done.is_some();
        let mut apply_us = 0u64;
        if let Some(done) = done {
            let t_apply = Instant::now();
            self.apply_async_save_done(done);
            apply_us = crate::sys_util::duration_us(t_apply.elapsed());
        }
        eprintln!(
            "[perf][save] op=drain_in_flight_save total={} wait={} apply={} was_busy={} had_done={}",
            crate::sys_util::PerfMs(t_total.elapsed()),
            crate::sys_util::perf_us_display(wait_us),
            crate::sys_util::perf_us_display(apply_us),
            was_busy,
            had_done,
        );
    }

    pub fn shutdown_save_worker(&mut self) {
        self.drain_in_flight_save();
        self.persistence.shutdown_worker();
    }

    /// Next dirty, writable, non-saved document for the background worker,
    /// rotating after the last submitted document.
    pub(super) fn next_background_save_document(&self) -> Option<DocumentId> {
        if self.workspace.documents.is_empty() {
            return None;
        }
        let start = self
            .persistence
            .last_background_save_doc
            .and_then(|id| self.workspace.documents.iter().position(|d| d.id == id))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let now = self.now();
        for offset in 0..self.workspace.documents.len() {
            let doc = &self.workspace.documents[(start + offset) % self.workspace.documents.len()];
            if doc.is_dirty()
                && !doc.is_read_only()
                && !doc.is_saved_state()
                && is_doc_autosave_due(doc, now)
            {
                return Some(doc.id);
            }
        }
        None
    }

    pub fn has_dirty_since(&self) -> bool {
        self.effective_dirty_since().is_some()
    }

    /// Earliest quiet-period start across dirty documents, config and IME
    /// learning — the shared 30-second silent flush trigger.
    pub(super) fn effective_dirty_since(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        let mut consider = |candidate: Option<Instant>| {
            if let Some(c) = candidate {
                earliest = Some(earliest.map_or(c, |e| e.min(c)));
            }
        };
        for doc in &self.workspace.documents {
            if doc.is_dirty() && !doc.is_read_only() {
                consider(doc.dirty_since());
            }
        }
        if self.persistence.config_dirty {
            consider(self.persistence.config_dirty_since);
        }
        consider(self.learning_dirty_since_adjusted());
        earliest
    }

    /// Maps a real-clock instant (user-store timestamps are recorded
    /// with `Instant::now`) into `now()` coordinates. Unfrozen this is
    /// `real + sim_time_offset` (unchanged legacy behavior). With a
    /// frozen clock base the real elapsed since `real` is subtracted
    /// from the frozen now, so the result never lands ahead of the
    /// frozen clock (which would break `duration_since` gates).
    pub(super) fn adjust_real_instant(&self, real: Instant) -> Instant {
        match self.sim_frozen_base {
            Some(base) => {
                let frozen_now = base + self.sim_time_offset;
                let real_now = Instant::now();
                let elapsed = if real_now >= real {
                    real_now.duration_since(real)
                } else {
                    Duration::ZERO
                };
                frozen_now.checked_sub(elapsed).unwrap_or(frozen_now)
            }
            None => real + self.sim_time_offset,
        }
    }

    /// Learning dirty-since in `now()` coordinates (virtual-time frozen
    /// cache aware), shared by `effective_dirty_since` and the timer's
    /// learning-due check so `advance_virtual_time` semantics agree.
    pub(super) fn learning_dirty_since_adjusted(&self) -> Option<Instant> {
        let learning_since = self.ime.kkc_engine.user_store.learning_dirty_since()?;
        Some(match self.persistence.learning_dirty_cache {
            Some((source, adjusted)) if source == learning_since => adjusted,
            _ => self.adjust_real_instant(learning_since),
        })
    }

    /// Freezes the user-store learning instant into sim-time coordinates
    /// the first time it is observed dirty (called from
    /// `advance_virtual_time` before the offset moves, preserving the
    /// original shared dirty-since semantics under virtual time).
    pub(super) fn sync_learning_dirty(&mut self) {
        match self.ime.kkc_engine.user_store.learning_dirty_since() {
            None => self.persistence.learning_dirty_cache = None,
            Some(source) => {
                let stale = self
                    .persistence
                    .learning_dirty_cache
                    .is_none_or(|(cached_source, _)| cached_source != source);
                if stale {
                    let adjusted = self.adjust_real_instant(source);
                    self.persistence.learning_dirty_cache = Some((source, adjusted));
                }
            }
        }
    }

    pub(super) fn clear_dirty_since_if_clean(&mut self) {
        if !self.any_document_dirty()
            && !self.persistence.config_dirty
            && !self.ime.kkc_engine.user_store.is_learning_dirty()
        {
            self.persistence.config_dirty_since = None;
            self.persistence.flush_retry_after = None;
            for doc in &mut self.workspace.documents {
                if !doc.is_dirty() {
                    doc.clear_dirty_timers();
                }
            }
        }
    }

    pub(super) fn apply_async_save_done(&mut self, done: SaveJobDone) -> RefreshMode {
        let prev_dirty = self.any_document_dirty();
        let prev_error: Vec<Option<String>> = self
            .workspace
            .documents
            .iter()
            .map(|d| d.save_error_notice().map(str::to_string))
            .collect();
        let now = self.now();
        let mut any_failed = false;

        if let Some(draft_done) = done.draft {
            any_failed |= self.apply_async_draft_done(draft_done, now);
        }
        if let Some(learning_done) = done.learning {
            any_failed |= self.apply_async_learning_done(learning_done);
        }
        if let Some(config_done) = done.config {
            any_failed |= self.apply_async_config_done(config_done, now);
        }

        if any_failed {
            self.persistence.flush_retry_after = Some(now + FLUSH_RETRY_BACKOFF);
        }
        self.sync_learning_dirty();
        self.clear_dirty_since_if_clean();

        let next_error: Vec<Option<String>> = self
            .workspace
            .documents
            .iter()
            .map(|d| d.save_error_notice().map(str::to_string))
            .collect();
        let mut refresh = if (self.any_document_dirty() != prev_dirty || next_error != prev_error)
            && !self.menu.open
        {
            RefreshMode::QualityGc16
        } else {
            RefreshMode::None
        };

        if self.persistence.draft_index_refresh_pending() {
            self.persistence.clear_draft_index_refresh_pending();
            if self.menu.open && self.menu.active_tab == MenuTab::Draft {
                // The in-flight save has landed, so the cached summaries
                // are coherent again: refresh the deferred Draft tab.
                self.drafts.refresh_index();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }
        refresh
    }

    /// Applies a completed background draft write. Returns whether the
    /// write failed.
    fn apply_async_draft_done(&mut self, draft_done: DraftSaveDone, now: Instant) -> bool {
        match draft_done.result {
            Ok(write_outcome) => {
                if let DraftWriteOutcome::Compacted { outcome, .. } = &write_outcome {
                    self.drafts.commit_streaming_write_result(
                        &draft_done.draft_id,
                        draft_done.metrics,
                        draft_done.title_preview.clone(),
                        outcome,
                    );
                }
                let doc_id = self
                    .workspace
                    .documents
                    .iter()
                    .find(|d| d.draft_id == draft_done.draft_id)
                    .map(|d| d.id);
                let mut should_clear_exit_latch = false;
                if let Some(doc_id) = doc_id {
                    if let Some(doc) = self.document_mut(doc_id) {
                        if doc.buffer.doc_generation() == draft_done.doc_generation {
                            let state_matches =
                                doc.buffer.content_state_id() == draft_done.content_state_id;
                            doc.record_saved_state(
                                draft_done.doc_generation,
                                draft_done.content_state_id,
                            );
                            match &write_outcome {
                                DraftWriteOutcome::Compacted { slab_state, .. } => {
                                    // Typed-during-flight: the disk now holds
                                    // the done snapshot, but the buffer has
                                    // moved on — `sync_save_point` stays off so
                                    // the save point never syncs to the newer
                                    // state.
                                    doc.record_compacted_snapshot(
                                        draft_done.snapshot.clone(),
                                        *slab_state,
                                        state_matches,
                                    );
                                }
                                DraftWriteOutcome::WalAppended {
                                    wal_epoch,
                                    new_lsn,
                                    new_write_offset,
                                    slab_capacity,
                                } => {
                                    doc.record_wal_append(
                                        draft_done.snapshot.clone(),
                                        *wal_epoch,
                                        *new_lsn,
                                        *new_write_offset,
                                        *slab_capacity,
                                    );
                                }
                                DraftWriteOutcome::ClearedToBase => {
                                    doc.clear_wal_to_base(draft_done.snapshot.clone());
                                }
                                DraftWriteOutcome::NoChange => {
                                    doc.record_persisted_snapshot(draft_done.snapshot.clone());
                                }
                            }
                            if state_matches {
                                doc.buffer.mark_save_point();
                                doc.buffer.clear_pending_swaps();
                                doc.mark_clean_and_clear_error();
                                should_clear_exit_latch = true;
                            } else {
                                // The user kept typing while the snapshot was
                                // being written: stay dirty and restart this
                                // document's quiet period (other documents'
                                // timers are unaffected, so rotation proceeds).
                                // Swaps recorded during flight have later
                                // state ids and must survive.
                                doc.buffer
                                    .retain_swaps_after_state(draft_done.content_state_id);
                                doc.restart_dirty_timer(now);
                            }
                        }
                    }
                }
                if should_clear_exit_latch {
                    self.clear_exit_save_failure_if_no_errors();
                }
                false
            }
            Err(err) => {
                eprintln!(
                    "[save] Background save failed for {}: {}",
                    draft_done.draft_id, err
                );
                let msg = format!("保存失敗(未保存): {}", err);
                let doc_id = self
                    .workspace
                    .documents
                    .iter()
                    .find(|d| d.draft_id == draft_done.draft_id)
                    .map(|d| d.id);
                if let Some(doc_id) = doc_id {
                    if let Some(doc) = self.document_mut(doc_id) {
                        doc.record_save_error(msg.clone());
                    }
                }
                self.set_notice(msg);
                true
            }
        }
    }

    /// Applies a completed background learning-dict flush. Returns
    /// whether the flush failed.
    fn apply_async_learning_done(&mut self, learning_done: LearningSaveDone) -> bool {
        match learning_done.result {
            Ok(()) => {
                self.ime
                    .kkc_engine
                    .user_store
                    .complete_learning_save(learning_done.revision);
                false
            }
            Err(err) => {
                eprintln!(
                    "[user_dict] Failed to flush {}: {}",
                    learning_done.path.display(),
                    err
                );
                true
            }
        }
    }

    /// Applies a completed background config write. Returns whether
    /// the write failed.
    fn apply_async_config_done(&mut self, config_done: ConfigSaveDone, now: Instant) -> bool {
        // Consume the submitted snapshot up front (also on failure, where
        // it is simply discarded): only a successful write promotes it to
        // the last-saved config.
        let saved_config = self.persistence.in_flight_saved_config.take();
        match config_done.result {
            Ok(()) => {
                if let Some(saved_config) = saved_config {
                    self.persistence.last_saved_config = saved_config;
                }
                if *self.config() == self.persistence.last_saved_config {
                    self.persistence.config_dirty = false;
                    self.persistence.config_dirty_since = None;
                } else {
                    // Config changed again while the write was in
                    // flight: stay dirty and restart its quiet period.
                    self.persistence.config_dirty = true;
                    self.persistence.config_dirty_since = Some(now);
                }
                false
            }
            Err(err) => {
                eprintln!(
                    "[config] Failed to save {}: {}",
                    config_done.path.display(),
                    err
                );
                true
            }
        }
    }

    pub(super) fn flush_all_dirty(&mut self, options: FlushOptions) -> bool {
        self.flush_all_dirty_detailed(options).all_saved()
    }

    pub fn flush_and_save_draft_result(&mut self, show_notice: bool) -> FlushResult {
        self.flush_all_dirty_detailed(FlushOptions::forced(show_notice))
    }

    pub(super) fn ensure_manuscript_save_failure_notice(&mut self, result: &FlushResult) {
        match &result.manuscript {
            PersistenceOutcome::Failed(msg) if self.status_notice.is_none() => {
                self.set_notice(msg.clone());
            }
            _ => {}
        }
    }

    pub(super) fn log_auxiliary_flush_failure(&self, action: &str, result: &FlushResult) {
        if result.auxiliary_failure_label().is_some() {
            eprintln!(
                "[save] Manuscript saved during {}, but auxiliary persistence failed: configuration={:?}, ime_learning={:?}",
                action, result.configuration, result.ime_learning
            );
        }
    }

    /// Forced pre-transition flush shared by manuscript-switch routes:
    /// saves every dirty document, shows the save-failure notice and
    /// returns `None` to abort the transition when the manuscript was
    /// not saved, otherwise logs any auxiliary failure under `action`
    /// and returns the result (for its auxiliary-failure notice).
    pub(super) fn flush_before_transition(&mut self, action: &str) -> Option<FlushResult> {
        let t0 = crate::sys_util::perf_debug_enabled().then(Instant::now);
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            if let Some(t) = t0 {
                eprintln!(
                    "[perf][save] op=flush_before_transition action={} total={} ok=false",
                    action,
                    crate::sys_util::PerfMs(t.elapsed()),
                );
            }
            return None;
        }
        self.log_auxiliary_flush_failure(action, &flush);
        if let Some(t) = t0 {
            eprintln!(
                "[perf][save] op=flush_before_transition action={} total={} ok=true",
                action,
                crate::sys_util::PerfMs(t.elapsed()),
            );
        }
        Some(flush)
    }

    pub(super) fn flush_all_dirty_detailed(&mut self, options: FlushOptions) -> FlushResult {
        let perf = crate::sys_util::perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let t_drain = perf.then(Instant::now);
        // Fence first: never run a synchronous save alongside a background one.
        self.drain_in_flight_save();
        let drain_us = t_drain
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let now = self.now();
        if options.respect_backoff
            && self
                .persistence
                .flush_retry_after
                .is_some_and(|retry_after| now < retry_after)
        {
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_all total={} drain={} backoff=true",
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(drain_us),
                );
            }
            return FlushResult {
                manuscript: PersistenceOutcome::Failed("保存再試行のバックオフ中".to_string()),
                configuration: PersistenceOutcome::Failed("保存再試行のバックオフ中".to_string()),
                ime_learning: PersistenceOutcome::Saved,
            };
        }

        if options.commit_ime {
            self.commit_ime_into_active_document_with(super::keyboard::CommitImeOptions {
                show_read_only_notice: false,
                sync_inactive_pane: true,
                clear_phantom_gap: false,
                reset_viewport: false,
            });
        }
        self.sync_learning_dirty();

        let mut manuscript = PersistenceOutcome::Saved;
        let mut configuration = PersistenceOutcome::Saved;
        let mut ime_learning = PersistenceOutcome::Saved;
        // Phase 4A: flush every writable dirty open document; one
        // document's failure does not stop the others from being saved.
        let document_ids: Vec<DocumentId> = self.workspace.documents.iter().map(|d| d.id).collect();
        let docs_count = document_ids.len();
        let t_docs = perf.then(Instant::now);
        for document_id in document_ids {
            self.flush_single_document(document_id, &mut manuscript);
        }
        let docs_us = t_docs
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);

        self.update_last_draft_config();

        let t_learning = perf.then(Instant::now);
        if self.ime.kkc_engine.user_store.is_learning_dirty() {
            if let Err(err) = self.ime.kkc_engine.user_store.flush_learning_now() {
                eprintln!("[user_dict] Failed to flush learned_freq.tsv: {}", err);
                ime_learning = PersistenceOutcome::Failed(err.to_string());
            }
        }
        let learning_us = t_learning
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let t_config = perf.then(Instant::now);
        if !self.save_config() {
            configuration = PersistenceOutcome::Failed(
                self.persistence.config_path.to_string_lossy().to_string(),
            );
        }
        let config_us = t_config
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);

        self.sync_learning_dirty();
        self.clear_dirty_since_if_clean();
        let result = FlushResult {
            manuscript,
            configuration,
            ime_learning,
        };
        if let Some(t) = t_total {
            eprintln!(
                "[perf][save] op=flush_all total={} drain={} docs={} learning={} config={} docs_count={} all_saved={}",
                crate::sys_util::PerfMs(t.elapsed()),
                crate::sys_util::perf_us_display(drain_us),
                crate::sys_util::perf_us_display(docs_us),
                crate::sys_util::perf_us_display(learning_us),
                crate::sys_util::perf_us_display(config_us),
                docs_count,
                result.all_saved(),
            );
        }
        if result.all_saved() {
            if options.show_notice {
                self.set_notice(format!("保存しました: {}", self.current_draft_id()));
            }
        } else {
            self.persistence.flush_retry_after = Some(self.now() + FLUSH_RETRY_BACKOFF);
            if options.show_notice && result.manuscript_saved() {
                if let Some(aux_label) = result.auxiliary_failure_label() {
                    self.set_notice(format!(
                        "保存しました: {}（{}）",
                        self.current_draft_id(),
                        aux_label
                    ));
                }
            } else if options.show_notice && self.save_error_notice().is_none() {
                self.set_notice("保存に失敗しました。次回の再試行まで変更を保持します");
            }
        }
        result
    }

    /// Flushes one open document synchronously, recording a manuscript
    /// failure into `manuscript` (only the first failure is kept).
    /// Every clean path routes through the unified error-clearing
    /// transition and then re-evaluates the exit-save-failure latch.
    fn flush_single_document(
        &mut self,
        document_id: DocumentId,
        manuscript: &mut PersistenceOutcome,
    ) {
        let Some(doc_idx) = self.workspace.document_index(document_id) else {
            return;
        };
        let (draft_id, dirty, read_only, has_uncompacted_wal, base_fingerprint) = {
            let doc = &self.workspace.documents[doc_idx];
            (
                doc.draft_id.clone(),
                doc.is_dirty(),
                doc.is_read_only(),
                doc.has_uncompacted_wal(),
                doc.base_disk_fingerprint(),
            )
        };
        if read_only || (!dirty && !has_uncompacted_wal) {
            return;
        }
        let perf = crate::sys_util::perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let t_snap = perf.then(Instant::now);
        let snapshot = self.workspace.documents[doc_idx].buffer.snapshot();
        let metrics = self.workspace.documents[doc_idx].buffer.text_metrics();
        let snap_us = t_snap
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let byte_len = snapshot.byte_len();
        let current_fingerprint = (
            u64::try_from(byte_len).unwrap_or(u64::MAX),
            snapshot.doc_hash(),
        );
        if base_fingerprint == Some(current_fingerprint) {
            // Content already equals the compacted disk base: any
            // WAL is obsolete and the main file needs no rewrite.
            let t_disk = perf.then(Instant::now);
            if has_uncompacted_wal {
                let _ = self.drafts.remove_wal_file_for(&draft_id);
            }
            let disk_us = t_disk
                .map(|t| crate::sys_util::duration_us(t.elapsed()))
                .unwrap_or(0);
            {
                let doc = &mut self.workspace.documents[doc_idx];
                doc.mark_compacted(snapshot.clone());
                doc.buffer.clear_pending_swaps();
                doc.mark_clean_and_clear_error();
            }
            self.clear_exit_save_failure_if_no_errors();
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=unchanged_base total={} snap={} disk={}",
                    draft_id,
                    byte_len,
                    dirty,
                    has_uncompacted_wal,
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(snap_us),
                    crate::sys_util::perf_us_display(disk_us),
                );
            }
            return;
        }
        if !has_uncompacted_wal && self.workspace.documents[doc_idx].is_saved_state() {
            self.workspace.documents[doc_idx].clear_dirty_if_saved();
            self.clear_exit_save_failure_if_no_errors();
            if let Some(t) = t_total {
                eprintln!(
                    "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=already_saved total={} snap={} disk=0.000ms",
                    draft_id,
                    byte_len,
                    dirty,
                    has_uncompacted_wal,
                    crate::sys_util::PerfMs(t.elapsed()),
                    crate::sys_util::perf_us_display(snap_us),
                );
            }
            return;
        }
        let t_disk = perf.then(Instant::now);
        let save_res = self.drafts.save_snapshot(&draft_id, &snapshot, metrics);
        let disk_us = t_disk
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        match save_res {
            Ok(_) => {
                {
                    let doc = &mut self.workspace.documents[doc_idx];
                    doc.mark_compacted(snapshot);
                    doc.buffer.clear_pending_swaps();
                    doc.mark_clean_and_clear_error();
                }
                self.clear_exit_save_failure_if_no_errors();
                eprintln!("[save] Persisted {}", draft_id);
                if let Some(t) = t_total {
                    eprintln!(
                        "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=saved total={} snap={} disk={}",
                        draft_id,
                        byte_len,
                        dirty,
                        has_uncompacted_wal,
                        crate::sys_util::PerfMs(t.elapsed()),
                        crate::sys_util::perf_us_display(snap_us),
                        crate::sys_util::perf_us_display(disk_us),
                    );
                }
            }
            Err(err) => {
                eprintln!("[save] Failed to save {}: {}", draft_id, err);
                let msg = format!("保存失敗(未保存): {}", err);
                // Best-effort emergency WAL append so the latest
                // edits survive even though compaction failed. The
                // manuscript outcome below STILL reports failure,
                // preserving the abort-suspend-before-save guard.
                self.try_emergency_wal_append(doc_idx, &draft_id, &snapshot, metrics);
                self.workspace.documents[doc_idx].record_save_error(msg.clone());
                self.set_notice(msg.clone());
                if *manuscript == PersistenceOutcome::Saved {
                    *manuscript = PersistenceOutcome::Failed(msg);
                }
                if let Some(t) = t_total {
                    eprintln!(
                        "[perf][save] op=flush_single_document id={} bytes={} dirty={} had_wal={} outcome=failed total={} snap={} disk={}",
                        draft_id,
                        byte_len,
                        dirty,
                        has_uncompacted_wal,
                        crate::sys_util::PerfMs(t.elapsed()),
                        crate::sys_util::perf_us_display(snap_us),
                        crate::sys_util::perf_us_display(disk_us),
                    );
                }
            }
        }
    }

    /// Best-effort emergency WAL append after a failed compaction:
    /// preserves the latest edits in the slab when the document is
    /// WAL-eligible. Failures are only logged (the caller still
    /// reports the manuscript save as failed).
    fn try_emergency_wal_append(
        &mut self,
        doc_idx: usize,
        draft_id: &str,
        snapshot: &crate::writer::DocumentSnapshot,
        metrics: crate::writer::TextMetrics,
    ) {
        let Some(ctx) = self.workspace.documents[doc_idx].emergency_wal_context() else {
            return;
        };
        let pending_swaps = self.workspace.documents[doc_idx]
            .buffer
            .pending_swaps_snapshot();
        let next_lsn = ctx.next_lsn;
        match self.drafts.append_snapshot_to_wal(
            draft_id,
            &ctx.prev_snapshot,
            snapshot,
            ctx.base_len,
            ctx.base_hash,
            ctx.next_lsn,
            metrics,
            ctx.wal_epoch,
            ctx.write_offset,
            ctx.slab_capacity,
            &pending_swaps,
        ) {
            Ok(Some((active_epoch, new_write_offset, slab_capacity_used))) => {
                let doc = &mut self.workspace.documents[doc_idx];
                doc.record_wal_append(
                    snapshot.clone(),
                    active_epoch,
                    next_lsn,
                    new_write_offset,
                    slab_capacity_used,
                );
                let persisted_state = doc.buffer.content_state_id();
                doc.buffer.retain_swaps_after_state(persisted_state);
                eprintln!(
                    "[wal] Emergency WAL append preserved {} at LSN {}",
                    draft_id, next_lsn
                );
            }
            Ok(None) => {
                eprintln!(
                    "[wal] Emergency WAL append for {} needs no frame (already persisted)",
                    draft_id
                );
            }
            Err(append_err) => {
                eprintln!(
                    "[wal] Emergency WAL append failed for {}: {}",
                    draft_id, append_err
                );
            }
        }
    }

    /// Assembles the background draft-save part for `document_id`,
    /// choosing the WAL-append route while the slab still has frame
    /// slots and the full-compaction route otherwise.
    fn build_async_draft_save_part(&mut self, document_id: DocumentId) -> DraftSavePart {
        let doc_idx = self
            .workspace
            .document_index(document_id)
            .expect("background document must be open");
        let doc = &self.workspace.documents[doc_idx];
        let draft_id = doc.draft_id.clone();
        let snapshot = doc.buffer.snapshot();
        let metrics = doc.buffer.text_metrics();
        let doc_generation = doc.buffer.doc_generation();
        let content_state_id = doc.buffer.content_state_id();
        let title_preview = snapshot.first_title_preview(&draft_id);
        let request = self
            .drafts
            .prepare_streaming_write(&draft_id, snapshot.clone(), true);
        // WAL route while the slab still has frame slots;
        // at the frame ceiling the background compaction
        // below still keeps (and epoch-flips) the slab.
        let wal_route = doc.base_disk_fingerprint().filter(|_| {
            doc.buffer.byte_len() > WAL_MIN_FILE_BYTES
                && doc.last_persisted_snapshot().is_some()
                && doc.wal_lsn() < WAL_COMPACT_MAX_FRAMES
        });
        let mode = if let Some((base_byte_len, base_doc_hash)) = wal_route {
            let slab_capacity = if doc.wal_slab_capacity() > 0 {
                doc.wal_slab_capacity()
            } else {
                wal_slab_capacity_for_base(base_byte_len)
            };
            DraftWriteMode::WalOrCompact {
                prev_snapshot: doc
                    .last_persisted_snapshot()
                    .cloned()
                    .expect("checked by wal_route filter"),
                base_byte_len,
                base_doc_hash,
                next_lsn: doc.wal_lsn() + 1,
                wal_epoch: doc.wal_epoch(),
                write_offset: doc.wal_write_offset(),
                slab_capacity,
                pending_swaps: doc.buffer.pending_swaps_snapshot(),
                keep_slab_on_compact: true,
                fallback_request: request,
            }
        } else {
            DraftWriteMode::FullCompact {
                request,
                keep_slab_on_compact: doc.wal_epoch() >= 1,
                wal_epoch: doc.wal_epoch(),
                slab_capacity: doc.wal_slab_capacity(),
            }
        };
        DraftSavePart {
            draft_id,
            doc_generation,
            content_state_id,
            metrics,
            title_preview,
            snapshot,
            mode,
        }
    }

    pub(super) fn tick_autosave(&mut self, now: Instant) -> RefreshMode {
        let mut refresh = RefreshMode::None;
        // All persistent state shares a quiet period measured from its first dirty change.
        self.sync_learning_dirty();
        let retry_ready = self
            .persistence
            .flush_retry_after
            .is_none_or(|retry_after| now >= retry_after);
        if retry_ready
            && self
                .effective_dirty_since()
                .is_some_and(|dirty_since| now.duration_since(dirty_since) >= AUTOSAVE_INTERVAL)
            && !self.save_worker_is_busy()
        {
            // Documents undone back to their saved content need no disk
            // write at all: clear them in place first so they never force
            // a genuinely edited document onto the synchronous path.
            let mut cleared_saved = false;
            for doc in &mut self.workspace.documents {
                if doc.is_dirty() && !doc.is_read_only() && doc.clear_dirty_if_saved() {
                    cleared_saved = true;
                }
            }
            if cleared_saved {
                self.clear_exit_save_failure_if_no_errors();
            }
            if self.persistence.async_autosave {
                // Background mode never falls back to the synchronous
                // main-thread flush: any due part (draft / config /
                // learning) is handed to the worker in a single job,
                // together with any other currently-dirty auxiliary
                // state, and the tick returns immediately.
                let background_doc = self.next_background_save_document();
                let config_due = self.persistence.config_dirty
                    && self
                        .persistence
                        .config_dirty_since
                        .is_some_and(|since| now.duration_since(since) >= AUTOSAVE_INTERVAL);
                let learning_interval =
                    if self.ime.kkc_engine.user_store.learned_count() > LARGE_LEARNING_THRESHOLD {
                        LARGE_LEARNING_AUTOSAVE_INTERVAL
                    } else {
                        AUTOSAVE_INTERVAL
                    };
                let learning_due = self.ime.kkc_engine.user_store.is_learning_dirty()
                    && self
                        .learning_dirty_since_adjusted()
                        .is_some_and(|since| now.duration_since(since) >= learning_interval);
                // Small stores keep the original hitchhike behaviour
                // (any due background job also flushes learning); large
                // stores only write learning when it is actually due.
                let should_save_learning = learning_due
                    || (self.ime.kkc_engine.user_store.is_learning_dirty()
                        && self.ime.kkc_engine.user_store.learned_count()
                            <= LARGE_LEARNING_THRESHOLD);
                if background_doc.is_some() || config_due || learning_due {
                    let draft_part = background_doc
                        .map(|document_id| self.build_async_draft_save_part(document_id));
                    let learning_snapshot = if should_save_learning {
                        self.ime.kkc_engine.user_store.snapshot_learning_for_save()
                    } else {
                        LearningSaveSnapshot::Clean
                    };
                    let learning_part = match learning_snapshot {
                        LearningSaveSnapshot::Ready {
                            path,
                            revision,
                            bytes,
                            bigram,
                        } => Some(LearningSavePart {
                            path,
                            revision,
                            bytes,
                            bigram,
                        }),
                        LearningSaveSnapshot::NoBackingFile => {
                            self.ime
                                .kkc_engine
                                .user_store
                                .clear_learning_dirty_without_file();
                            self.sync_learning_dirty();
                            None
                        }
                        LearningSaveSnapshot::Clean => None,
                    };
                    let config_part = if self.persistence.config_dirty {
                        Some(ConfigSavePart {
                            path: self.persistence.config_path.clone(),
                            bytes: self.config().to_conf_string().into_bytes(),
                        })
                    } else {
                        None
                    };
                    let config_saved_snapshot = config_part.as_ref().map(|_| self.config().clone());
                    if draft_part.is_some() || learning_part.is_some() || config_part.is_some() {
                        let job = SaveJob {
                            draft: draft_part,
                            learning: learning_part,
                            config: config_part,
                        };
                        if let Some(worker) = &mut self.persistence.save_worker {
                            let sent = worker.submit(job);
                            if sent {
                                if let Some(saved_config) = config_saved_snapshot {
                                    self.persistence.in_flight_saved_config = Some(saved_config);
                                }
                            }
                            if let Some(document_id) = background_doc {
                                if let Some(doc_idx) = self.workspace.document_index(document_id) {
                                    self.workspace.documents[doc_idx].buffer.mark_save_point();
                                }
                                self.persistence.last_background_save_doc = Some(document_id);
                            }
                        }
                    }
                }
            } else {
                let had_error = self.save_error_notice().is_some();
                if !self.flush_all_dirty(FlushOptions {
                    commit_ime: false,
                    show_notice: false,
                    respect_backoff: true,
                }) {
                    if !self.menu.open {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                } else if had_error && !self.menu.open {
                    self.active_document_mut().clear_save_error();
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }
        refresh
    }
}
