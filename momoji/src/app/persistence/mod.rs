//! Persistence state, result types, and background-worker coordination.

mod async_done;
mod flush;
mod scheduler;

use crate::app::{DocumentId, WriterApp};
use crate::config::AppConfig;
use crate::writer::save_worker::{BackgroundSaveWorker, SaveJob, SaveJobDone};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const FLUSH_RETRY_BACKOFF: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub(in crate::app) struct FlushOptions {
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
            (true, true) => Some(crate::locale::active::AUX_FAIL_CONFIG_AND_LEARNING),
            (true, false) => Some(crate::locale::active::AUX_FAIL_CONFIG),
            (false, true) => Some(crate::locale::active::AUX_FAIL_LEARNING),
            (false, false) => None,
        }
    }
}

/// Persistence-side state: config dirty tracking, the background
/// save worker, and the shared 30-second silent-flush bookkeeping
/// (per-document dirty-since lives on `DocumentState`; learning
/// dirty-since is tracked here via `app.now()`).
pub(in crate::app) struct PersistenceState {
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
    learning_dirty_since: Option<Instant>,
    last_observed_learning_rev: u64,
}

impl PersistenceState {
    pub(in crate::app) fn new(config_path: PathBuf, last_saved_config: AppConfig) -> Self {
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
            learning_dirty_since: None,
            last_observed_learning_rev: 0,
        }
    }

    pub(in crate::app) fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub(in crate::app) fn config_dirty(&self) -> bool {
        self.config_dirty
    }

    pub(in crate::app) fn config_dirty_since(&self) -> Option<Instant> {
        self.config_dirty_since
    }

    pub(in crate::app) fn is_config_due(&self, now: Instant, interval: Duration) -> bool {
        self.config_dirty
            && self
                .config_dirty_since
                .is_some_and(|since| now.duration_since(since) >= interval)
    }

    pub(in crate::app) fn mark_config_dirty(&mut self, now: Instant) {
        self.config_dirty = true;
        if self.config_dirty_since.is_none() {
            self.config_dirty_since = Some(now);
        }
    }

    /// Reconciles the config dirty flag with `config` after an update:
    /// divergent from the last saved config marks dirty (starting the
    /// quiet period once), reverting to the saved values clears it.
    pub(in crate::app) fn sync_config_dirty(&mut self, config: &AppConfig, now: Instant) {
        if *config != self.last_saved_config {
            self.mark_config_dirty(now);
        } else {
            self.config_dirty = false;
            self.config_dirty_since = None;
        }
    }

    pub(in crate::app) fn mark_draft_index_refresh_pending(&mut self) {
        self.draft_index_refresh_pending = true;
    }

    pub(in crate::app) fn clear_draft_index_refresh_pending(&mut self) {
        self.draft_index_refresh_pending = false;
    }

    pub(in crate::app) fn draft_index_refresh_pending(&self) -> bool {
        self.draft_index_refresh_pending
    }

    pub(in crate::app) fn set_flush_retry_after(&mut self, retry_after: Instant) {
        self.flush_retry_after = Some(retry_after);
    }

    pub(in crate::app) fn is_retry_ready(&self, now: Instant) -> bool {
        self.flush_retry_after
            .is_none_or(|retry_after| now >= retry_after)
    }

    pub(in crate::app) fn is_in_backoff(&self, now: Instant) -> bool {
        self.flush_retry_after
            .is_some_and(|retry_after| now < retry_after)
    }

    pub(in crate::app) fn clear_clean_timers(&mut self) {
        self.config_dirty_since = None;
        self.learning_dirty_since = None;
        self.flush_retry_after = None;
    }

    /// Test-only: drop the flush-retry backoff deadline so the next
    /// autosave tick is not suppressed.
    #[cfg(test)]
    pub(in crate::app) fn clear_flush_retry_after(&mut self) {
        self.flush_retry_after = None;
    }

    pub(in crate::app) fn save_config(&mut self, config: &AppConfig) -> bool {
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
    pub(in crate::app) fn enable_async_autosave(&mut self) {
        self.async_autosave = true;
        if self.save_worker.is_none() {
            self.save_worker = Some(BackgroundSaveWorker::spawn());
        }
    }

    pub(in crate::app) fn async_autosave_enabled(&self) -> bool {
        self.async_autosave
    }

    pub(in crate::app) fn worker_is_busy(&self) -> bool {
        self.save_worker.as_ref().is_some_and(|w| w.is_busy())
    }

    pub(in crate::app) fn submit_job(
        &mut self,
        job: SaveJob,
        config_saved_snapshot: Option<AppConfig>,
    ) -> bool {
        let Some(worker) = &mut self.save_worker else {
            return false;
        };
        let sent = worker.submit(job);
        if sent {
            if let Some(saved_config) = config_saved_snapshot {
                self.in_flight_saved_config = Some(saved_config);
            }
        }
        sent
    }

    pub(in crate::app) fn has_worker(&self) -> bool {
        self.save_worker.is_some()
    }

    pub(in crate::app) fn last_background_save_doc(&self) -> Option<DocumentId> {
        self.last_background_save_doc
    }

    pub(in crate::app) fn record_background_save_doc(&mut self, document_id: DocumentId) {
        self.last_background_save_doc = Some(document_id);
    }

    /// Applies the outcome of a completed background config write:
    /// consumes the in-flight snapshot, promoting it to
    /// `last_saved_config` only on success, and keeps `config_dirty`
    /// set if `current_config` diverged again while the job was flying.
    /// Returns whether the write failed.
    pub(in crate::app) fn finish_config_save(
        &mut self,
        result: Result<(), std::io::Error>,
        path: &Path,
        current_config: &AppConfig,
        now: Instant,
    ) -> bool {
        let saved_config = self.in_flight_saved_config.take();
        match result {
            Ok(()) => {
                if let Some(saved_config) = saved_config {
                    self.last_saved_config = saved_config;
                }
                if *current_config == self.last_saved_config {
                    self.config_dirty = false;
                    self.config_dirty_since = None;
                } else {
                    self.config_dirty = true;
                    self.config_dirty_since = Some(now);
                }
                false
            }
            Err(err) => {
                eprintln!("[config] Failed to save {}: {}", path.display(), err);
                true
            }
        }
    }

    pub(in crate::app) fn learning_dirty_since(&self) -> Option<Instant> {
        self.learning_dirty_since
    }

    pub(in crate::app) fn sync_learning_state(
        &mut self,
        is_dirty: bool,
        revision: u64,
        now: Instant,
    ) {
        if !is_dirty {
            self.learning_dirty_since = None;
            self.last_observed_learning_rev = revision;
        } else if self.learning_dirty_since.is_none() || self.last_observed_learning_rev != revision
        {
            // Keep the first dirty timestamp while already dirty so repeated
            // selections cannot starve autosave.
            if self.learning_dirty_since.is_none() {
                self.learning_dirty_since = Some(now);
            }
            self.last_observed_learning_rev = revision;
        }
    }

    pub(in crate::app) fn finish_learning_save(
        &mut self,
        is_dirty: bool,
        revision: u64,
        now: Instant,
    ) {
        if !is_dirty {
            self.learning_dirty_since = None;
        } else {
            // New learning arrived while the background write was in flight:
            // restart the quiet period from completion time.
            self.learning_dirty_since = Some(now);
        }
        self.last_observed_learning_rev = revision;
    }

    pub(in crate::app) fn try_recv_done(&mut self) -> Option<SaveJobDone> {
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

    pub(in crate::app) fn wait_done(&mut self) -> Option<SaveJobDone> {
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

    pub(in crate::app) fn shutdown_worker(&mut self) {
        self.in_flight_saved_config = None;
        if let Some(worker) = &mut self.save_worker {
            worker.shutdown();
        }
    }
}

impl WriterApp {
    pub fn config_path(&self) -> &Path {
        self.persistence.config_path()
    }

    pub fn config_dirty(&self) -> bool {
        self.persistence.config_dirty()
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
        self.persistence.async_autosave_enabled()
    }

    pub(in crate::app) fn save_worker_is_busy(&self) -> bool {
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
}
