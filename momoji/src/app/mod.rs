mod display;
mod keyboard;
mod menu;
mod timers;

use crate::bluetooth::{BluetoothService, BtCommand};
use crate::config::AppConfig;
use crate::hardware::DeviceState;
use crate::ime::JapaneseImeController;
use crate::input::KeyboardLifecycle;
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::ui::{CandidateBarLayout, MenuTab, WriterViewport};
use crate::writer::save_worker::{BackgroundSaveWorker, SaveJobDone};
use crate::writer::{
    DraftRepository, PaneLayoutCache, PhantomDeletionGap, RecoveryCandidate, RecoveryKind,
    WriterDocumentBuffer,
};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const DISPLAY_RETRY_BACKOFFS_MS: &[u64] = &[100, 250, 500];
const FLUSH_RETRY_BACKOFF: Duration = Duration::from_secs(10);
const DELETE_REFLOW_DELAY: Duration = Duration::from_millis(400);
const NOTICE_DURATION: Duration = Duration::from_secs(3);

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshMode {
    None,
    FastDu,
    QualityGc16,
    ForceFull,
}

impl RefreshMode {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::ForceFull, _) | (_, Self::ForceFull) => Self::ForceFull,
            (Self::QualityGc16, _) | (_, Self::QualityGc16) => Self::QualityGc16,
            (Self::FastDu, _) | (_, Self::FastDu) => Self::FastDu,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    ReturnToKobo,
    LowBattery,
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

pub struct WriterApp {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub doc_buffer: WriterDocumentBuffer,
    pub ime: JapaneseImeController,
    pub drafts: DraftRepository,
    pub current_draft_id: String,
    pub doc_dirty: bool,
    pub config_dirty: bool,
    /// `(doc_generation, content_state_id)` of the last persisted manuscript
    /// state; `(0, 0)` means nothing was ever persisted for this buffer.
    last_saved_state: (u64, u64),
    last_saved_config: AppConfig,
    async_autosave: bool,
    save_worker: Option<BackgroundSaveWorker>,
    pub viewport: WriterViewport,
    pub(super) layout_cache: PaneLayoutCache,
    pub fonts: SwashFontEngine,
    pub bt: BluetoothService,
    pub clipboard: String,
    pub menu_open: bool,
    pub active_tab: MenuTab,
    pub exit_confirm_armed: bool,
    pub(super) exit_save_failure_confirmed: bool,
    pub draft_page: usize,
    pub bt_page: usize,
    pub active_keyboard_name: Option<String>,
    pub device_state: DeviceState,
    pub exit_requested: bool,
    pub exit_reason: Option<ExitReason>,
    pub(super) last_candidate_bar: Option<CandidateBarLayout>,
    pub(super) phantom_gap: Option<PhantomDeletionGap>,
    pub(super) phantom_deadline: Option<Instant>,
    pub(super) status_notice: Option<(String, Instant)>,
    pub(super) save_error_notice: Option<String>,
    pub(super) pending_recoveries: Vec<RecoveryCandidate>,
    pub(super) last_rendered_pairing_prompt_id: Option<u64>,
    pub(super) dirty_since: Option<Instant>,
    pub(super) flush_retry_after: Option<Instant>,
    pub(super) logical_canvas: GrayCanvas,
    pub(super) submitted_native_gray: Vec<u8>,
    pub(super) rendered_native_gray: Vec<u8>,
    pub(super) native_w: usize,
    pub(super) native_h: usize,
    pub(super) needs_full_refresh: bool,
    pub(super) pending_retry_mode: RefreshMode,
    pub(super) display_retry_at: Option<Instant>,
    pub(super) display_retry_attempts: usize,
    pub(super) sim_time_offset: Duration,
}

impl WriterApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: AppConfig,
        config_path: PathBuf,
        ime: JapaneseImeController,
        mut drafts: DraftRepository,
        fonts: SwashFontEngine,
        bt: BluetoothService,
        device_state: DeviceState,
        native_w: usize,
        native_h: usize,
    ) -> Self {
        let pending_recoveries = drafts.scan_recovery_candidates();
        if !pending_recoveries.is_empty() {
            eprintln!(
                "[recovery] Found {} recovery candidate(s): {:?}",
                pending_recoveries.len(),
                pending_recoveries
                    .iter()
                    .map(|c| (&c.draft_id, c.kind))
                    .collect::<Vec<_>>()
            );
        }

        let (initial_id, initial_content, initial_dirty, initial_save_err) =
            match drafts.load_or_create_initial(config.last_draft_id.as_deref()) {
                Ok(rec) => (rec.summary.id, rec.content, false, None),
                Err(err) => {
                    eprintln!("[app] Failed to load or create initial draft: {}", err);
                    let now_secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (
                        format!("draft_{}_01.txt", now_secs),
                        String::new(),
                        true,
                        Some(format!("原稿作成失敗(未保存): {}", err)),
                    )
                }
            };

        let mut doc_buffer = WriterDocumentBuffer::new(initial_content);
        let (lw, lh) = config.orientation.logical_size(native_w, native_h);
        let last_saved_state = if initial_dirty {
            (0, 0)
        } else {
            (doc_buffer.doc_generation(), doc_buffer.content_state_id())
        };
        doc_buffer.mark_save_point();
        let last_saved_config = config.clone();

        Self {
            config,
            config_path,
            doc_buffer,
            ime,
            drafts,
            current_draft_id: initial_id,
            doc_dirty: initial_dirty,
            config_dirty: false,
            last_saved_state,
            last_saved_config,
            async_autosave: false,
            save_worker: None,
            viewport: WriterViewport::default(),
            layout_cache: PaneLayoutCache::new(),
            fonts,
            bt,
            clipboard: String::new(),
            menu_open: false,
            active_tab: MenuTab::Basic,
            exit_confirm_armed: false,
            exit_save_failure_confirmed: false,
            draft_page: 0,
            bt_page: 0,
            active_keyboard_name: None,
            device_state,
            exit_requested: false,
            exit_reason: None,
            last_candidate_bar: None,
            phantom_gap: None,
            phantom_deadline: None,
            status_notice: None,
            save_error_notice: initial_save_err,
            pending_recoveries,
            last_rendered_pairing_prompt_id: None,
            dirty_since: initial_dirty.then(Instant::now),
            flush_retry_after: None,
            logical_canvas: GrayCanvas::new(lw, lh),
            submitted_native_gray: vec![0xFFu8; native_w * native_h],
            rendered_native_gray: vec![0xFFu8; native_w * native_h],
            native_w,
            native_h,
            needs_full_refresh: true,
            pending_retry_mode: RefreshMode::None,
            display_retry_at: None,
            display_retry_attempts: 0,
            sim_time_offset: Duration::ZERO,
        }
    }

    pub fn invalidate_display_state(&mut self) {
        self.needs_full_refresh = true;
        self.pending_retry_mode = RefreshMode::None;
        self.display_retry_at = None;
        self.display_retry_attempts = 0;
    }

    pub fn has_active_pairing_prompt(&self) -> bool {
        self.bt.active_pairing_prompt().is_some()
    }

    pub fn needs_full_refresh(&self) -> bool {
        self.needs_full_refresh
    }

    pub fn pending_retry_mode(&self) -> RefreshMode {
        self.pending_retry_mode
    }

    pub fn has_display_retry_scheduled(&self) -> bool {
        self.display_retry_at.is_some()
    }

    pub fn display_retry_attempts(&self) -> usize {
        self.display_retry_attempts
    }

    pub fn submitted_native_gray(&self) -> &[u8] {
        &self.submitted_native_gray
    }

    pub fn rendered_native_gray(&self) -> &[u8] {
        &self.rendered_native_gray
    }

    pub fn last_rendered_pairing_prompt_id(&self) -> Option<u64> {
        self.last_rendered_pairing_prompt_id
    }

    pub fn config_dirty(&self) -> bool {
        self.config_dirty
    }

    pub fn has_dirty_since(&self) -> bool {
        self.dirty_since.is_some()
    }

    pub fn exit_save_failure_confirmed(&self) -> bool {
        self.exit_save_failure_confirmed
    }

    pub fn reset_pairing_modal_state(&mut self) {
        self.last_rendered_pairing_prompt_id = None;
    }

    pub fn clear_transient_notice(&mut self) {
        self.status_notice = None;
    }

    pub fn request_exit(&mut self, reason: ExitReason) {
        self.exit_requested = true;
        self.exit_reason = Some(reason);
    }

    pub fn mark_config_dirty(&mut self) {
        self.config_dirty = true;
        self.ensure_dirty_since();
    }

    pub fn mark_doc_dirty(&mut self) {
        self.doc_dirty = true;
        self.ensure_dirty_since();
    }

    pub(super) fn update_config(&mut self, update: impl FnOnce(&mut AppConfig)) {
        update(&mut self.config);
        if self.config != self.last_saved_config {
            self.mark_config_dirty();
        } else {
            self.config_dirty = false;
            self.clear_dirty_since_if_clean();
        }
    }

    pub(super) fn now(&self) -> Instant {
        Instant::now() + self.sim_time_offset
    }

    pub fn advance_virtual_time(&mut self, delta: Duration) {
        self.sync_learning_dirty();
        self.sim_time_offset += delta;
    }

    pub fn has_phantom_gap(&self) -> bool {
        self.phantom_gap.is_some()
    }

    pub fn last_candidate_bar(&self) -> Option<&CandidateBarLayout> {
        self.last_candidate_bar.as_ref()
    }

    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_ref().map(|(s, _)| s.as_str())
    }

    pub fn save_error_notice(&self) -> Option<&str> {
        self.save_error_notice.as_deref()
    }

    pub fn native_size(&self) -> (usize, usize) {
        (self.native_w, self.native_h)
    }

    fn ensure_dirty_since(&mut self) {
        if self.dirty_since.is_none() {
            self.dirty_since = Some(self.now());
        }
    }

    fn sync_learning_dirty(&mut self) {
        if let Some(learning_since) = self.ime.kkc_engine.user_store.learning_dirty_since() {
            let adjusted = learning_since + self.sim_time_offset;
            self.dirty_since = Some(
                self.dirty_since
                    .map_or(adjusted, |dirty_since| dirty_since.min(adjusted)),
            );
        }
    }

    fn clear_dirty_since_if_clean(&mut self) {
        if !self.doc_dirty
            && !self.config_dirty
            && !self.ime.kkc_engine.user_store.is_learning_dirty()
        {
            self.dirty_since = None;
            self.flush_retry_after = None;
        }
    }

    pub fn save_config(&mut self) -> bool {
        if !self.config_dirty {
            return true;
        }
        match self.config.save_file(&self.config_path) {
            Ok(()) => {
                self.config_dirty = false;
                self.last_saved_config = self.config.clone();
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
    /// `WriterApp::new` leaves this off so unit/integration tests stay
    /// deterministic; `main` enables it for the real device loop.
    pub fn enable_async_autosave(&mut self) {
        self.async_autosave = true;
        if self.save_worker.is_none() {
            self.save_worker = Some(BackgroundSaveWorker::spawn());
        }
    }

    pub fn async_autosave_enabled(&self) -> bool {
        self.async_autosave
    }

    pub(super) fn save_worker_is_busy(&self) -> bool {
        self.save_worker.as_ref().is_some_and(|w| w.is_busy())
    }

    /// O(1) "current content == last persisted content" check.
    pub(super) fn is_saved_state(&self) -> bool {
        self.doc_buffer.doc_generation() == self.last_saved_state.0
            && self.doc_buffer.content_state_id() == self.last_saved_state.1
    }

    /// Records the current buffer state as the persisted save point.
    pub(super) fn sync_last_saved_state(&mut self) {
        self.last_saved_state = (
            self.doc_buffer.doc_generation(),
            self.doc_buffer.content_state_id(),
        );
        self.doc_buffer.mark_save_point();
    }

    /// Synchronization fence: blocks until any in-flight background save
    /// finishes and applies its completion. Every synchronous save / draft
    /// switch entry point drains first so disk writes never race.
    pub fn drain_in_flight_save(&mut self) {
        let done = match &mut self.save_worker {
            Some(worker) => worker.wait_done(),
            None => None,
        };
        if let Some(done) = done {
            self.apply_async_save_done(done);
        }
    }

    pub fn shutdown_save_worker(&mut self) {
        self.drain_in_flight_save();
        if let Some(worker) = &mut self.save_worker {
            worker.shutdown();
        }
    }

    pub(super) fn apply_async_save_done(&mut self, done: SaveJobDone) -> RefreshMode {
        let prev_dirty = self.doc_dirty;
        let prev_error = self.save_error_notice.clone();
        match done.result {
            Ok(outcome) => {
                self.drafts.commit_streaming_write_result(
                    &done.draft_id,
                    done.metrics,
                    done.title_preview,
                    &outcome,
                );
                if self.current_draft_id == done.draft_id
                    && self.doc_buffer.doc_generation() == done.doc_generation
                {
                    self.last_saved_state = (done.doc_generation, done.content_state_id);
                    if self.doc_buffer.content_state_id() == done.content_state_id {
                        self.doc_buffer.mark_save_point();
                        self.doc_dirty = false;
                        self.save_error_notice = None;
                        self.exit_save_failure_confirmed = false;
                    } else {
                        // The user kept typing while the snapshot was being
                        // written: stay dirty and restart the quiet period.
                        self.doc_dirty = true;
                        self.dirty_since = Some(self.now());
                    }
                }
                if self.ime.kkc_engine.user_store.is_learning_dirty() {
                    if let Err(err) = self.ime.kkc_engine.user_store.flush_learning_now() {
                        eprintln!("[user_dict] Failed to flush learned_freq.tsv: {}", err);
                    }
                }
                let _ = self.save_config();
                self.sync_learning_dirty();
                self.clear_dirty_since_if_clean();
            }
            Err(err) => {
                eprintln!(
                    "[save] Background save failed for {}: {}",
                    done.draft_id, err
                );
                self.doc_dirty = true;
                self.flush_retry_after = Some(self.now() + FLUSH_RETRY_BACKOFF);
                let msg = format!("保存失敗(未保存): {}", err);
                self.save_error_notice = Some(msg.clone());
                self.set_notice(msg);
            }
        }
        if (self.doc_dirty != prev_dirty || self.save_error_notice != prev_error) && !self.menu_open
        {
            RefreshMode::QualityGc16
        } else {
            RefreshMode::None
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

    fn flush_all_dirty_detailed(&mut self, options: FlushOptions) -> FlushResult {
        // Fence first: never run a synchronous save alongside a background one.
        self.drain_in_flight_save();
        let now = self.now();
        if options.respect_backoff
            && self
                .flush_retry_after
                .is_some_and(|retry_after| now < retry_after)
        {
            return FlushResult {
                manuscript: PersistenceOutcome::Failed("保存再試行のバックオフ中".to_string()),
                configuration: PersistenceOutcome::Failed("保存再試行のバックオフ中".to_string()),
                ime_learning: PersistenceOutcome::Saved,
            };
        }

        if options.commit_ime {
            let flushed = self.ime.flush_and_commit_all();
            if !flushed.is_empty() {
                self.doc_buffer.insert(&flushed);
                self.mark_doc_dirty();
            }
        }
        self.sync_learning_dirty();

        let mut manuscript = PersistenceOutcome::Saved;
        let mut configuration = PersistenceOutcome::Saved;
        let mut ime_learning = PersistenceOutcome::Saved;
        if self.doc_dirty {
            if self.is_saved_state() {
                self.doc_dirty = false;
            } else {
                let snapshot = self.doc_buffer.snapshot();
                let metrics = self.doc_buffer.text_metrics();
                match self
                    .drafts
                    .save_snapshot(&self.current_draft_id, &snapshot, metrics)
                {
                    Ok(_) => {
                        self.sync_last_saved_state();
                        self.doc_dirty = false;
                        self.save_error_notice = None;
                        self.exit_save_failure_confirmed = false;
                        eprintln!("[save] Persisted {}", self.current_draft_id);
                    }
                    Err(err) => {
                        eprintln!("[save] Failed to save {}: {}", self.current_draft_id, err);
                        self.doc_dirty = true;
                        let msg = format!("保存失敗(未保存): {}", err);
                        self.save_error_notice = Some(msg.clone());
                        self.set_notice(msg.clone());
                        manuscript = PersistenceOutcome::Failed(msg);
                    }
                }
            }
        }

        if self.is_saved_state() {
            self.doc_dirty = false;
        }
        let current_draft_id = self.current_draft_id.clone();
        self.update_config(|config| config.last_draft_id = Some(current_draft_id));

        if self.ime.kkc_engine.user_store.is_learning_dirty() {
            if let Err(err) = self.ime.kkc_engine.user_store.flush_learning_now() {
                eprintln!("[user_dict] Failed to flush learned_freq.tsv: {}", err);
                ime_learning = PersistenceOutcome::Failed(err.to_string());
            }
        }
        if !self.save_config() {
            configuration =
                PersistenceOutcome::Failed(self.config_path.to_string_lossy().to_string());
        }

        self.sync_learning_dirty();
        self.clear_dirty_since_if_clean();
        let result = FlushResult {
            manuscript,
            configuration,
            ime_learning,
        };
        if result.all_saved() {
            if options.show_notice {
                self.set_notice(format!("保存しました: {}", self.current_draft_id));
            }
        } else {
            self.flush_retry_after = Some(self.now() + FLUSH_RETRY_BACKOFF);
            if options.show_notice && result.manuscript_saved() {
                if let Some(aux_label) = result.auxiliary_failure_label() {
                    self.set_notice(format!(
                        "保存しました: {}（{}）",
                        self.current_draft_id, aux_label
                    ));
                }
            } else if options.show_notice && self.save_error_notice.is_none() {
                self.set_notice("保存に失敗しました。次回の再試行まで変更を保持します");
            }
        }
        result
    }

    pub(super) fn create_and_switch_new_draft(&mut self) -> bool {
        self.clear_phantom_gap();
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        self.log_auxiliary_flush_failure("CreateNewDraft", &flush);
        match self.drafts.create_new_draft() {
            Ok(rec) => {
                self.current_draft_id = rec.summary.id;
                self.doc_buffer.set_text("", Some(0), true);
                self.sync_last_saved_state();
                self.doc_dirty = false;
                self.save_error_notice = None;
                self.viewport.reset_to_cursor();
                let current_draft_id = self.current_draft_id.clone();
                self.update_config(|config| config.last_draft_id = Some(current_draft_id));
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => {
                        format!("新規原稿: {}（{}）", self.current_draft_id, aux_label)
                    }
                    None => format!("新規原稿: {}", self.current_draft_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[draft] Failed to create new draft: {}", err);
                let msg = format!("新規原稿の作成失敗: {}", err);
                self.save_error_notice = Some(msg.clone());
                self.set_notice(msg);
                false
            }
        }
    }

    pub fn has_pending_recovery(&self) -> bool {
        !self.pending_recoveries.is_empty()
    }

    pub fn current_recovery(&self) -> Option<&RecoveryCandidate> {
        self.pending_recoveries.first()
    }

    pub fn accept_current_recovery(&mut self) -> bool {
        let Some(candidate) = self.pending_recoveries.first().cloned() else {
            return false;
        };
        self.clear_phantom_gap();
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        self.log_auxiliary_flush_failure("AcceptRecovery", &flush);
        match self.drafts.apply_recovery(&candidate) {
            Ok(rec) => {
                self.pending_recoveries.remove(0);
                // 正式ファイル復旧済みとなった同原稿の BackupForMissingMain 候補は重複させない
                self.pending_recoveries.retain(|c| {
                    !(c.draft_id == candidate.draft_id
                        && c.kind == RecoveryKind::BackupForMissingMain)
                });
                self.current_draft_id = rec.summary.id;
                self.doc_buffer.set_text(rec.content, None, true);
                self.sync_last_saved_state();
                self.doc_dirty = false;
                self.save_error_notice = None;
                self.viewport.reset_to_cursor();
                let current_draft_id = self.current_draft_id.clone();
                self.update_config(|config| config.last_draft_id = Some(current_draft_id));
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => {
                        format!("復旧しました: {}（{}）", self.current_draft_id, aux_label)
                    }
                    None => format!("復旧しました: {}", self.current_draft_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[recovery] Failed to apply {}: {}", candidate.draft_id, err);
                let msg = format!("復旧失敗: {}", err);
                self.save_error_notice = Some(msg.clone());
                self.set_notice(msg);
                false
            }
        }
    }

    pub fn discard_current_recovery(&mut self) -> bool {
        self.drain_in_flight_save();
        let Some(candidate) = self.pending_recoveries.first().cloned() else {
            return false;
        };
        match self.drafts.discard_recovery(&candidate) {
            Ok(()) => {
                self.pending_recoveries.remove(0);
                self.set_notice(format!("復旧候補を破棄: {}", candidate.draft_id));
                true
            }
            Err(err) => {
                eprintln!(
                    "[recovery] Failed to discard {}: {}",
                    candidate.draft_id, err
                );
                self.set_notice(format!("破棄失敗: {}", err));
                false
            }
        }
    }

    pub fn defer_current_recovery(&mut self) {
        self.drain_in_flight_save();
        if !self.pending_recoveries.is_empty() {
            let candidate = self.pending_recoveries.remove(0);
            if candidate.kind == RecoveryKind::TempFile {
                self.drafts.mark_temp_recovery_deferred(&candidate.draft_id);
            }
            self.set_notice("復旧を保留しました（次回起動時に再確認）");
        }
    }

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), self.now() + NOTICE_DURATION));
    }

    pub fn handle_keyboard_lifecycle_changed(
        &mut self,
        active_name: Option<String>,
        lifecycle: KeyboardLifecycle,
    ) -> RefreshMode {
        let mut requested_live_adoption = false;
        match lifecycle {
            KeyboardLifecycle::ReaderAttached | KeyboardLifecycle::InputObserved => {
                if let Some(name) = active_name.as_ref() {
                    eprintln!("[app] Keyboard {:?}: {}", lifecycle, name);
                    if matches!(lifecycle, KeyboardLifecycle::ReaderAttached) {
                        let preferred_name = Some(name.clone())
                            .filter(|live| !live.trim().is_empty())
                            .or_else(|| self.config.bt_last_name.clone());
                        self.bt.send(BtCommand::SetReconnectTarget {
                            mac: self.config.bt_last_mac.clone(),
                            name: preferred_name,
                            prefer_live_adoption: true,
                        });
                        requested_live_adoption = true;
                    }
                }
            }
            KeyboardLifecycle::Disconnected => {
                eprintln!("[app] Keyboard reader disconnected");
            }
        }
        if self.active_keyboard_name == active_name {
            if requested_live_adoption {
                self.bt
                    .send(BtCommand::NotifyEvdevState { connected: true });
                self.bt.send(BtCommand::Refresh);
            }
            return RefreshMode::None;
        }
        eprintln!("[app] Active keyboard changed -> {:?}", active_name);
        let connected = active_name.is_some();
        self.active_keyboard_name = active_name.clone();
        match active_name {
            Some(name) => self.set_notice(format!("キーボード接続: {}", name)),
            None => self.set_notice("キーボード切断"),
        }
        // Inform BT worker so host-side backoff reconnect can kick in after unexpected disconnect
        // (and cancel pending retries as soon as the keyboard comes back on its own).
        self.bt.send(BtCommand::NotifyEvdevState { connected });
        // Refresh D-Bus state whenever live adoption was requested (even if the Bluetooth tab is
        // closed) or while the Bluetooth tab is open to keep its device list in sync.
        if requested_live_adoption || (self.menu_open && self.active_tab == MenuTab::Bluetooth) {
            self.bt.send(BtCommand::Refresh);
        }
        RefreshMode::QualityGc16
    }

    pub(super) fn record_phantom_delete(
        &mut self,
        anchor_byte: usize,
        deleted: &str,
        forward: bool,
    ) {
        if deleted.contains('\n') {
            self.clear_phantom_gap();
            return;
        }
        match self.phantom_gap.as_mut() {
            Some(existing) if !forward && existing.anchor_byte == anchor_byte + deleted.len() => {
                existing.anchor_byte = anchor_byte;
                existing.hidden_text.insert_str(0, deleted);
                existing.cursor_at_gap_end = false;
            }
            Some(existing) if forward && existing.anchor_byte == anchor_byte => {
                existing.hidden_text.push_str(deleted);
                existing.cursor_at_gap_end = true;
            }
            _ => {
                self.phantom_gap = Some(PhantomDeletionGap {
                    anchor_byte,
                    hidden_text: deleted.to_string(),
                    cursor_at_gap_end: forward,
                });
            }
        }
        self.phantom_deadline = Some(self.now() + DELETE_REFLOW_DELAY);
    }

    pub(super) fn clear_phantom_gap(&mut self) {
        self.phantom_gap = None;
        self.phantom_deadline = None;
    }
}

impl Drop for WriterApp {
    fn drop(&mut self) {
        self.drain_in_flight_save();
        if let Some(worker) = &mut self.save_worker {
            worker.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::{BluetoothBackend, BtStatusSnapshot, ConnectOutcome};
    use crate::ime::{EmptyKkcDictionary, UserDictionaryStore, ViterbiKkcEngine};
    use crate::render::SwashFontEngine;
    use momoji_test_support::TestSandbox;
    use std::fs;

    struct TestBluetoothBackend;

    impl BluetoothBackend for TestBluetoothBackend {
        fn refresh_status(&mut self) -> BtStatusSnapshot {
            BtStatusSnapshot::default()
        }

        fn set_powered(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_scanning(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }

        fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
            Ok(ConnectOutcome {
                mac: mac.to_string(),
                name: None,
                paired: false,
            })
        }

        fn disconnect_device(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    pub(super) fn test_app(tag: &str) -> (WriterApp, TestSandbox) {
        test_app_with_config(tag, AppConfig::default())
    }

    pub(super) fn test_app_with_config(tag: &str, config: AppConfig) -> (WriterApp, TestSandbox) {
        let sandbox = TestSandbox::new(&format!("app_{tag}"));
        let root = sandbox.root();
        let user_store = UserDictionaryStore::open(&root.join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let app = WriterApp::new(
            config,
            root.join("momoji.conf"),
            ime,
            DraftRepository::open(root.join("drafts")),
            SwashFontEngine::empty(),
            BluetoothService::spawn(Box::new(TestBluetoothBackend)),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );
        (app, sandbox)
    }

    pub(super) fn stop_test_app(mut app: WriterApp, sandbox: TestSandbox) {
        app.bt.shutdown(Duration::from_secs(2));
        drop(app);
        drop(sandbox);
    }

    #[test]
    fn status_screen_renders_multiline_blank_lines_and_empty_messages() {
        let (mut app, root) = test_app("status_screen");
        let expected_len = app.native_w * app.native_h;

        for message in [
            "First line\nSecond line",
            "Returning to Kobo...\n\nRebooting cleanly...",
            "",
        ] {
            assert_eq!(app.render_status_screen(message).len(), expected_len);
        }

        stop_test_app(app, root);
    }

    #[test]
    fn config_changes_are_deferred_and_reverting_to_saved_values_clears_dirty() {
        let (mut app, root) = test_app("config_dirty");
        let saved_font_size = app.config.font_size_px;

        app.update_config(|config| {
            config.brightness = Some(60);
            config.font_size_px = saved_font_size + 2;
            config.ime.japanese_mode = false;
        });
        assert!(app.config_dirty);
        assert!(!app.config_path.exists());

        app.update_config(|config| {
            config.brightness = None;
            config.font_size_px = saved_font_size;
            config.ime.japanese_mode = true;
        });
        assert!(!app.config_dirty);
        assert!(app.dirty_since.is_none());

        app.update_config(|config| config.font_size_px = saved_font_size);
        assert!(!app.config_dirty);
        assert!(!app.config_path.exists());
        stop_test_app(app, root);
    }

    #[test]
    fn first_edit_after_idle_waits_for_a_full_autosave_period() {
        let (mut app, root) = test_app("autosave_period");
        let draft_path = root.root().join("drafts").join(&app.current_draft_id);
        app.dirty_since = None;
        app.doc_buffer.insert("first");
        app.mark_doc_dirty();

        app.tick_timers();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");
        assert!(app.doc_dirty);

        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "first");
        assert!(!app.doc_dirty);
        stop_test_app(app, root);
    }

    #[test]
    fn flushing_an_edit_undone_to_the_saved_content_skips_disk_write() {
        let (mut app, root) = test_app("undo_to_saved");
        let draft_path = root.root().join("drafts").join(&app.current_draft_id);
        let modified = fs::metadata(&draft_path).unwrap().modified().unwrap();
        app.doc_buffer.insert("temporary");
        app.mark_doc_dirty();
        assert!(app.doc_buffer.undo());
        app.mark_doc_dirty();

        assert!(app.flush_all_dirty(FlushOptions::forced(false)));
        assert!(!app.doc_dirty);
        assert_eq!(
            fs::metadata(&draft_path).unwrap().modified().unwrap(),
            modified
        );
        assert!(!draft_path.with_extension("txt.bak").exists());
        stop_test_app(app, root);
    }

    #[test]
    fn async_autosave_preserves_dirty_when_user_edits_during_inflight_save() {
        let (mut app, root) = test_app("async_inflight_edit");
        app.enable_async_autosave();
        let draft_path = root.root().join("drafts").join(&app.current_draft_id);

        app.doc_buffer.insert("version1");
        app.mark_doc_dirty();
        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers(); // submits snapshot "version1" to the worker

        // Type while the background write is (or may be) in flight.
        app.doc_buffer.insert("X");
        app.mark_doc_dirty();
        app.drain_in_flight_save();

        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1");
        assert!(app.doc_dirty, "in-flight edit must not be swallowed");

        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1X");
        assert!(!app.doc_dirty);
        stop_test_app(app, root);
    }

    #[test]
    fn sync_save_and_draft_switch_drain_inflight_async_save_safely() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("async_drain_switch");
        app.enable_async_autosave();
        let first_id = app.current_draft_id.clone();
        let first_path = root.root().join("drafts").join(&first_id);
        app.drafts.save_draft("other.txt", "other-content").unwrap();

        app.doc_buffer.insert("draft-one");
        app.mark_doc_dirty();
        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers(); // background job in flight for draft-one

        // Ctrl+S-style synchronous flush must fence the background writer.
        let flush = app.flush_and_save_draft_result(false);
        assert!(flush.manuscript_saved());
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one");

        // SelectDraft must also drain before switching buffers.
        app.doc_buffer.insert("-more");
        app.mark_doc_dirty();
        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        let mut hw = KoboHardware::detect();
        app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(app.current_draft_id, "other.txt");
        assert_eq!(app.doc_buffer.text().as_ref(), "other-content");
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one-more");
        stop_test_app(app, root);
    }

    #[test]
    fn async_autosave_failure_sets_error_notice_and_recovers_on_retry() {
        let (mut app, root) = test_app("async_failure_retry");
        app.enable_async_autosave();
        let draft_path = root.root().join("drafts").join(&app.current_draft_id);
        let staging_blocker = root
            .root()
            .join("drafts")
            .join(format!("{}.tmp.save", app.current_draft_id));
        fs::create_dir(&staging_blocker).unwrap();

        app.doc_buffer.insert("will fail");
        app.mark_doc_dirty();
        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert!(app.doc_dirty);
        assert!(app.save_error_notice.is_some());
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");

        fs::remove_dir(&staging_blocker).unwrap();
        app.flush_retry_after = None;
        app.dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "will fail");
        assert!(!app.doc_dirty);
        assert!(app.save_error_notice.is_none());
        stop_test_app(app, root);
    }

    #[test]
    fn unified_flush_persists_draft_learning_and_config_then_clears_dirty() {
        let (mut app, root) = test_app("flush_all");
        app.doc_buffer.insert("manuscript");
        app.mark_doc_dirty();
        app.update_config(|config| config.font_size_px += 2);
        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");

        assert!(app.flush_all_dirty(FlushOptions::forced(false)));
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&app.current_draft_id)).unwrap(),
            "manuscript"
        );
        assert!(
            fs::read_to_string(root.root().join("dict").join("learned_freq.tsv"))
                .unwrap()
                .contains("かな\t仮名")
        );
        assert!(fs::read_to_string(&app.config_path)
            .unwrap()
            .contains(&format!("font_size_px={}", app.config.font_size_px)));
        assert!(!app.doc_dirty);
        assert!(!app.config_dirty);
        assert!(!app.ime.kkc_engine.user_store.is_learning_dirty());
        assert!(app.dirty_since.is_none());
        stop_test_app(app, root);
    }

    #[test]
    fn advance_virtual_time_shifts_learning_dirty_since_without_premature_autosave() {
        let (mut app, root) = test_app("virtual_time_learning");
        app.advance_virtual_time(Duration::from_secs(100));

        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");
        assert_eq!(app.tick_timers(), RefreshMode::None);
        assert!(
            app.ime.kkc_engine.user_store.is_learning_dirty(),
            "learning made after advancing 100s must not flush prematurely"
        );
        assert!(!root.root().join("dict/learned_freq.tsv").exists());

        app.advance_virtual_time(AUTOSAVE_INTERVAL + Duration::from_secs(1));
        app.tick_timers();
        assert!(!app.ime.kkc_engine.user_store.is_learning_dirty());
        assert!(
            fs::read_to_string(root.root().join("dict/learned_freq.tsv"))
                .unwrap()
                .contains("かな\t仮名")
        );
        stop_test_app(app, root);
    }

    #[test]
    fn unified_flush_retains_only_the_failed_config_dirty_flag() {
        let (mut app, root) = test_app("flush_failure");
        fs::create_dir(&app.config_path).unwrap();
        app.doc_buffer.insert("saved despite config error");
        app.mark_doc_dirty();
        app.update_config(|config| config.font_size_px += 2);

        assert!(!app.flush_all_dirty(FlushOptions::forced(false)));
        assert!(!app.doc_dirty);
        assert!(app.config_dirty);
        assert!(app.dirty_since.is_some());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&app.current_draft_id)).unwrap(),
            "saved despite config error"
        );
        stop_test_app(app, root);
    }

    #[test]
    fn unified_flush_keeps_learning_dirty_when_learning_file_cannot_be_replaced() {
        let (mut app, root) = test_app("learning_failure");
        let learning_path = root.root().join("dict").join("learned_freq.tsv");
        fs::create_dir(&learning_path).unwrap();
        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");

        assert!(!app.flush_all_dirty(FlushOptions::forced(false)));
        assert!(app.ime.kkc_engine.user_store.is_learning_dirty());
        assert!(app.dirty_since.is_some());

        fs::remove_dir(&learning_path).unwrap();
        assert!(app.ime.kkc_engine.user_store.flush_learning_now().is_ok());
        stop_test_app(app, root);
    }

    #[test]
    fn exit_requests_record_manual_and_low_battery_reasons() {
        let (mut manual_app, manual_root) = test_app("manual_exit_reason");
        manual_app.request_exit(ExitReason::ReturnToKobo);
        assert!(manual_app.exit_requested);
        assert_eq!(manual_app.exit_reason, Some(ExitReason::ReturnToKobo));
        stop_test_app(manual_app, manual_root);

        let (mut low_battery_app, low_battery_root) = test_app("low_battery_exit_reason");
        low_battery_app.request_exit(ExitReason::LowBattery);
        assert!(low_battery_app.exit_requested);
        assert_eq!(low_battery_app.exit_reason, Some(ExitReason::LowBattery));
        stop_test_app(low_battery_app, low_battery_root);
    }

    fn logical_to_native_tap(
        orientation: crate::config::ScreenOrientation,
        native_w: usize,
        native_h: usize,
        lx: f32,
        ly: f32,
    ) -> (u16, u16) {
        use crate::config::ScreenOrientation;
        let lx = lx.round() as usize;
        let ly = ly.round() as usize;
        let (nx, ny) = match orientation {
            ScreenOrientation::Portrait0 => (lx, ly),
            ScreenOrientation::Landscape90 => (native_w.saturating_sub(1).saturating_sub(ly), lx),
            ScreenOrientation::Portrait180 => (
                native_w.saturating_sub(1).saturating_sub(lx),
                native_h.saturating_sub(1).saturating_sub(ly),
            ),
            ScreenOrientation::Landscape270 => (ly, native_h.saturating_sub(1).saturating_sub(lx)),
        };
        (nx as u16, ny as u16)
    }

    #[test]
    fn pairing_modal_renders_when_menu_closed_and_sends_rendered_ack_once() {
        use crate::bluetooth::{PairingPrompt, PairingPromptKind, PairingUiAction};
        use crate::display::EinkDisplay;
        use crate::ime::{HardwareKeyStroke, KeyCode};
        use std::sync::{Arc, Mutex};

        let (mut app, root) = test_app("pairing_modal_ack");
        let fb = EinkDisplay::open().unwrap();
        let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
        let actions_cb = Arc::clone(&actions);
        let sink = app.bt.pairing_sink();
        sink.set_responder(Arc::new(move |action| {
            actions_cb.lock().unwrap().push(action);
        }));

        let prompt_id = sink.next_prompt_id();
        let fixture = momoji_test_support::pairing_prompt("hhkb_enter_839201");
        sink.show(PairingPrompt {
            id: prompt_id,
            kind: PairingPromptKind::EnterOnKeyboard,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: false,
        });

        assert!(!app.menu_open);
        let refresh = app.tick_timers();
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert!(app.has_active_pairing_prompt());

        app.render_and_flush(&fb, refresh);
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[PairingUiAction::Rendered { prompt_id }]
        );

        let escape_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape));
        assert_eq!(escape_mode, RefreshMode::ForceFull);
        assert!(!app.has_active_pairing_prompt());
        assert_eq!(app.doc_buffer.text(), "");
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[
                PairingUiAction::Rendered { prompt_id },
                PairingUiAction::Cancel { prompt_id },
            ]
        );

        stop_test_app(app, root);
    }

    #[test]
    fn pairing_modal_intercepts_touch_and_keys_above_open_menu() {
        use crate::bluetooth::{PairingPrompt, PairingPromptKind, PairingUiAction};
        use crate::hardware::KoboHardware;
        use crate::ime::{HardwareKeyStroke, KeyCode};
        use crate::ui::{hit_test_pairing_dialog, PairingDialogAction};
        use std::sync::{Arc, Mutex};

        let (mut app, root) = test_app("pairing_modal_overlay");
        let mut hw = KoboHardware::detect();
        app.menu_open = true;
        app.active_tab = MenuTab::Bluetooth;

        let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
        let actions_cb = Arc::clone(&actions);
        let sink = app.bt.pairing_sink();
        sink.set_responder(Arc::new(move |action| {
            actions_cb.lock().unwrap().push(action);
        }));

        let prompt_id = sink.next_prompt_id();
        let fixture = momoji_test_support::pairing_prompt("android_confirm_042815");
        let prompt = PairingPrompt {
            id: prompt_id,
            kind: PairingPromptKind::ConfirmPasskey,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: false,
        };
        sink.show(prompt.clone());
        assert_eq!(app.tick_timers(), RefreshMode::QualityGc16);

        // Non-Escape typing must not close the menu or insert into the manuscript.
        let key_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        assert_eq!(key_mode, RefreshMode::None);
        assert!(app.menu_open);
        assert_eq!(app.doc_buffer.text(), "");

        // Tapping outside the modal must NOT close the underlying overlay menu.
        let (out_nx, out_ny) =
            logical_to_native_tap(app.config.orientation, app.native_w, app.native_h, 4.0, 4.0);
        assert_eq!(
            app.handle_touch_tap(out_nx, out_ny, &mut hw),
            RefreshMode::None
        );
        assert!(app.menu_open);
        assert!(app.has_active_pairing_prompt());

        // Tap the Confirm button using logical coordinates verified against hit_test_pairing_dialog.
        let (lw, lh) = app
            .config
            .orientation
            .logical_size(app.native_w, app.native_h);
        assert_eq!(
            hit_test_pairing_dialog(lw, lh, &prompt, 226.0, 483.0),
            PairingDialogAction::Confirm
        );
        let (conf_nx, conf_ny) = logical_to_native_tap(
            app.config.orientation,
            app.native_w,
            app.native_h,
            226.0,
            483.0,
        );
        assert_eq!(
            app.handle_touch_tap(conf_nx, conf_ny, &mut hw),
            RefreshMode::QualityGc16
        );
        let updated = app.bt.active_pairing_prompt().unwrap().clone();
        assert!(updated.confirmed_by_user);
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[PairingUiAction::Confirm { prompt_id }]
        );

        // Now Cancel button spans the bottom row; tapping it cancels while keeping menu_open.
        assert_eq!(
            hit_test_pairing_dialog(lw, lh, &updated, 574.0, 483.0),
            PairingDialogAction::Cancel
        );
        let (cancel_nx, cancel_ny) = logical_to_native_tap(
            app.config.orientation,
            app.native_w,
            app.native_h,
            574.0,
            483.0,
        );
        assert_eq!(
            app.handle_touch_tap(cancel_nx, cancel_ny, &mut hw),
            RefreshMode::ForceFull
        );
        assert!(app.menu_open);
        assert!(!app.has_active_pairing_prompt());
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[
                PairingUiAction::Confirm { prompt_id },
                PairingUiAction::Cancel { prompt_id },
            ]
        );

        stop_test_app(app, root);
    }

    #[test]
    fn non_default_ime_prefs_take_effect_on_startup_without_manual_sync() {
        use crate::ime::{
            HardwareKeyStroke, ImePrefs, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
        };

        let config = AppConfig {
            ime: ImePrefs {
                japanese_mode: false,
                keyboard_layout: PhysicalKeyboardLayout::Jis,
                space_width_mode: SpaceWidthMode::MarkdownHalfWidth,
                ..ImePrefs::default()
            },
            ..AppConfig::default()
        };

        let (mut app, root) = test_app_with_config("non_default_ime_startup", config);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::LeftBracket));
        assert_eq!(app.doc_buffer.text(), "@");

        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Kana));
        assert!(app.config.ime.japanese_mode);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        assert_eq!(app.doc_buffer.text(), "@ ");

        stop_test_app(app, root);
    }

    #[test]
    fn keyboard_mode_toggle_updates_config_ime_and_dirty_state() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        let (mut app, root) = test_app("keyboard_toggle_dirty");
        assert!(app.config.ime.japanese_mode);
        assert!(!app.config_dirty);

        app.handle_key_stroke(HardwareKeyStroke::with_mods(
            KeyCode::Space,
            false,
            true,
            false,
        ));
        assert!(!app.config.ime.japanese_mode);
        assert_eq!(app.config.ime.mode_badge(), "A");
        assert!(app.config_dirty);
        assert!(app.dirty_since.is_some());

        app.handle_key_stroke(HardwareKeyStroke::with_mods(
            KeyCode::Space,
            false,
            true,
            false,
        ));
        assert!(app.config.ime.japanese_mode);
        assert_eq!(app.config.ime.mode_badge(), "あ");
        assert!(!app.config_dirty);
        assert!(app.dirty_since.is_none());

        stop_test_app(app, root);
    }

    #[test]
    fn menu_ime_actions_update_single_source_and_flush_preedit_on_english_switch() {
        use crate::hardware::KoboHardware;
        use crate::ime::{
            HardwareKeyStroke, ImePhase, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
            VerticalImeArrowMode,
        };
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("menu_ime_single_source");
        let mut hw = KoboHardware::detect();

        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::K));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        assert_eq!(app.ime.phase(), ImePhase::PreEdit);
        assert_eq!(app.doc_buffer.text(), "");
        assert!(!app.doc_dirty);

        let refresh = app.apply_menu_action(MenuTouchAction::SetJapaneseMode(false), &mut hw);
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert_eq!(app.ime.phase(), ImePhase::Idle);
        assert_eq!(app.doc_buffer.text(), "か");
        assert!(app.doc_dirty);
        assert!(!app.config.ime.japanese_mode);
        assert!(!app.build_menu_state().ime.japanese_mode);

        app.apply_menu_action(
            MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
            &mut hw,
        );
        assert_eq!(app.config.ime.keyboard_layout, PhysicalKeyboardLayout::Jis);
        assert_eq!(
            app.build_menu_state().ime.keyboard_layout,
            PhysicalKeyboardLayout::Jis
        );
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::LeftBracket));
        assert_eq!(app.doc_buffer.text(), "か@");

        app.apply_menu_action(MenuTouchAction::SetJapaneseMode(true), &mut hw);
        app.apply_menu_action(
            MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
            &mut hw,
        );
        assert_eq!(
            app.config.ime.space_width_mode,
            SpaceWidthMode::MarkdownHalfWidth
        );
        assert_eq!(
            app.build_menu_state().ime.space_width_mode,
            SpaceWidthMode::MarkdownHalfWidth
        );
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        assert_eq!(app.doc_buffer.text(), "か@ ");

        app.apply_menu_action(
            MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
            &mut hw,
        );
        assert_eq!(
            app.config.ime.vertical_arrow_mode,
            VerticalImeArrowMode::VisualDirection
        );
        assert_eq!(
            app.build_menu_state().ime.vertical_arrow_mode,
            VerticalImeArrowMode::VisualDirection
        );

        stop_test_app(app, root);
    }

    #[test]
    fn keyboard_lifecycle_events_update_active_name_notices_and_deduplicate_refresh() {
        let (mut app, root) = test_app("keyboard_lifecycle_notices");

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("WriterDeck KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_keyboard_name.as_deref(), Some("WriterDeck KB"));
        assert_eq!(
            app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
            Some("キーボード接続: WriterDeck KB")
        );

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("WriterDeck KB".into()),
                KeyboardLifecycle::InputObserved,
            ),
            RefreshMode::None
        );
        assert_eq!(app.active_keyboard_name.as_deref(), Some("WriterDeck KB"));

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("WriterDeck KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::None
        );

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("Backup KB".into()),
                KeyboardLifecycle::Disconnected,
            ),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_keyboard_name.as_deref(), Some("Backup KB"));
        assert_eq!(
            app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
            Some("キーボード接続: Backup KB")
        );

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_keyboard_name, None);
        assert_eq!(
            app.status_notice.as_ref().map(|(msg, _)| msg.as_str()),
            Some("キーボード切断")
        );

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
            RefreshMode::None
        );

        stop_test_app(app, root);
    }

    #[test]
    fn keyboard_lifecycle_change_refreshes_bluetooth_tab_when_open() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        struct CountingBluetoothBackend {
            refresh_calls: Arc<AtomicUsize>,
        }

        impl BluetoothBackend for CountingBluetoothBackend {
            fn refresh_status(&mut self) -> BtStatusSnapshot {
                self.refresh_calls.fetch_add(1, Ordering::SeqCst);
                BtStatusSnapshot::default()
            }

            fn set_powered(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }

            fn set_scanning(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }

            fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
                Ok(ConnectOutcome {
                    mac: mac.to_string(),
                    name: None,
                    paired: false,
                })
            }

            fn disconnect_device(&mut self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let root = TestSandbox::new("keyboard_lifecycle_bt_refresh");
        let user_store = UserDictionaryStore::open(&root.root().join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let mut app = WriterApp::new(
            AppConfig::default(),
            root.root().join("momoji.conf"),
            ime,
            DraftRepository::open(root.root().join("drafts")),
            SwashFontEngine::empty(),
            BluetoothService::spawn(Box::new(CountingBluetoothBackend {
                refresh_calls: Arc::clone(&refresh_calls),
            })),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );

        app.menu_open = false;
        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::QualityGc16
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 1 {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
            RefreshMode::QualityGc16
        );
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

        app.menu_open = true;
        app.active_tab = MenuTab::Bluetooth;
        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::QualityGc16
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 2 {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 2);

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("KB".into()),
                KeyboardLifecycle::InputObserved,
            ),
            RefreshMode::None
        );
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 2);

        assert_eq!(
            app.handle_keyboard_lifecycle_changed(None, KeyboardLifecycle::Disconnected),
            RefreshMode::QualityGc16
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && refresh_calls.load(Ordering::SeqCst) < 3 {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 3);

        app.bt.shutdown(Duration::from_secs(2));
        stop_test_app(app, root);
    }

    #[test]
    fn reader_attached_prefers_live_name_and_completes_adoption_with_menu_closed() {
        use crate::input::SysfsKeyboardNode;
        use crate::ui::BtDeviceRow;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        struct LiveAdoptionBackend {
            refresh_calls: Arc<AtomicUsize>,
            devices: Arc<Mutex<Vec<BtDeviceRow>>>,
        }

        impl BluetoothBackend for LiveAdoptionBackend {
            fn refresh_status(&mut self) -> BtStatusSnapshot {
                self.refresh_calls.fetch_add(1, Ordering::SeqCst);
                BtStatusSnapshot {
                    powered: true,
                    devices: self.devices.lock().unwrap().clone(),
                    ..BtStatusSnapshot::default()
                }
            }

            fn set_powered(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }

            fn set_scanning(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }

            fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
                Ok(ConnectOutcome {
                    mac: mac.to_string(),
                    name: None,
                    paired: false,
                })
            }

            fn disconnect_device(&mut self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let devices = Arc::new(Mutex::new(vec![
            BtDeviceRow {
                mac: "AA:AA:AA:AA:AA:AA".into(),
                name: "Stale KB".into(),
                paired: true,
                connected: true,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "Live KB".into(),
                paired: true,
                connected: true,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
        ]));
        let nodes = Arc::new(Mutex::new(vec![
            SysfsKeyboardNode {
                name: "Stale KB".into(),
                uniq: Some("AA:AA:AA:AA:AA:AA".into()),
                phys: None,
                sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
            },
            SysfsKeyboardNode {
                name: "Live KB".into(),
                uniq: Some("11:22:33:44:55:66".into()),
                phys: None,
                sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input4/event4"),
            },
        ]));
        let nodes_provider = Arc::clone(&nodes);

        let root = TestSandbox::new("reader_attached_live_adoption");
        let user_store = UserDictionaryStore::open(&root.root().join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let config = AppConfig {
            bt_last_mac: Some("AA:AA:AA:AA:AA:AA".into()),
            bt_last_name: Some("Stale KB".into()),
            ..AppConfig::default()
        };
        let mut app = WriterApp::new(
            config,
            root.root().join("momoji.conf"),
            ime,
            DraftRepository::open(root.root().join("drafts")),
            SwashFontEngine::empty(),
            BluetoothService::spawn_with_keyboard_nodes(
                Box::new(LiveAdoptionBackend {
                    refresh_calls: Arc::clone(&refresh_calls),
                    devices: Arc::clone(&devices),
                }),
                move || nodes_provider.lock().unwrap().clone(),
            ),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );

        app.menu_open = false;
        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("Live KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::QualityGc16
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && app.config.bt_last_mac.as_deref() != Some("11:22:33:44:55:66")
        {
            let _ = app.tick_timers();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.config.bt_last_mac.as_deref(), Some("11:22:33:44:55:66"));
        assert_eq!(app.config.bt_last_name.as_deref(), Some("Live KB"));
        assert!(refresh_calls.load(Ordering::SeqCst) >= 1);

        // Same-name reader replacement must also trigger Refresh and adopt the updated MAC.
        *devices.lock().unwrap() = vec![BtDeviceRow {
            mac: "22:33:44:55:66:77".into(),
            name: "Live KB".into(),
            paired: true,
            connected: true,
            is_hid_candidate: true,
            is_keyboard_hint: true,
        }];
        *nodes.lock().unwrap() = vec![SysfsKeyboardNode {
            name: "Live KB".into(),
            uniq: Some("22:33:44:55:66:77".into()),
            phys: None,
            sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input5/event5"),
        }];
        assert_eq!(
            app.handle_keyboard_lifecycle_changed(
                Some("Live KB".into()),
                KeyboardLifecycle::ReaderAttached,
            ),
            RefreshMode::None
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && app.config.bt_last_mac.as_deref() != Some("22:33:44:55:66:77")
        {
            let _ = app.tick_timers();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.config.bt_last_mac.as_deref(), Some("22:33:44:55:66:77"));
        assert_eq!(app.config.bt_last_name.as_deref(), Some("Live KB"));

        app.bt.shutdown(Duration::from_secs(2));
        stop_test_app(app, root);
    }

    #[test]
    fn auxiliary_persistence_failure_does_not_block_draft_switch_new_draft_recovery_or_exit() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        // 1. momoji.conf 書き込み不能時: 原稿保存は成功扱いとなり、切替・新規・手動保存・終了を阻まない
        let (mut app, root) = test_app("aux_failure_config");
        let mut hw = KoboHardware::detect();
        let original_id = app.current_draft_id.clone();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();
        fs::create_dir(&app.config_path).unwrap();

        app.doc_buffer.insert("第一原稿の本文");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert_eq!(app.current_draft_id, "other.txt");
        assert_eq!(app.doc_buffer.text(), "別原稿");
        assert!(!app.doc_dirty);
        assert!(app.save_error_notice.is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&original_id)).unwrap(),
            "第一原稿の本文"
        );
        let select_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(select_notice.contains("設定の保存失敗"));
        assert!(select_notice.contains("原稿は保存済"));

        app.doc_buffer.insert("追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::SaveCurrentDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert!(!app.doc_dirty);
        assert!(app.save_error_notice.is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
            "別原稿追記"
        );
        let save_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(save_notice.contains("保存しました"));
        assert!(save_notice.contains("設定の保存失敗"));
        assert!(!save_notice.contains("保存に失敗しました"));

        app.doc_buffer.insert("さらに追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        let prev_id = app.current_draft_id.clone();
        let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert_ne!(app.current_draft_id, prev_id);
        assert_eq!(app.doc_buffer.text(), "");
        assert!(!app.doc_dirty);
        assert!(app.save_error_notice.is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&prev_id)).unwrap(),
            "別原稿追記さらに追記"
        );
        let new_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(new_notice.starts_with("新規原稿:"));
        assert!(new_notice.contains("設定の保存失敗"));

        app.doc_buffer.insert("終了前保存");
        app.mark_doc_dirty();
        app.menu_open = true;
        let new_id = app.current_draft_id.clone();
        let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
        assert_eq!(refresh, RefreshMode::None);
        assert!(app.exit_requested);
        assert_eq!(app.exit_reason, Some(ExitReason::ReturnToKobo));
        assert!(!app.exit_save_failure_confirmed);
        assert!(app.save_error_notice.is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&new_id)).unwrap(),
            "終了前保存"
        );
        stop_test_app(app, root);

        // 2. learned_freq.tsv 書き込み不能時: 同様に原稿切替・新規作成・終了を阻まない
        let (mut app, root) = test_app("aux_failure_learning");
        let mut hw = KoboHardware::detect();
        let first_id = app.current_draft_id.clone();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();
        fs::create_dir(root.root().join("dict").join("learned_freq.tsv")).unwrap();

        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");
        app.doc_buffer.insert("学習失敗時保存");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert_eq!(app.current_draft_id, "other.txt");
        assert!(app.save_error_notice.is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&first_id)).unwrap(),
            "学習失敗時保存"
        );
        let notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(notice.contains("学習辞書の保存失敗"));
        assert!(notice.contains("原稿は保存済"));

        app.doc_buffer.insert("追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw),
            RefreshMode::ForceFull
        );
        assert_ne!(app.current_draft_id, "other.txt");
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
            "別原稿追記"
        );

        app.doc_buffer.insert("終了");
        app.mark_doc_dirty();
        let third_id = app.current_draft_id.clone();
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw),
            RefreshMode::None
        );
        assert!(app.exit_requested);
        assert!(!app.exit_save_failure_confirmed);
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&third_id)).unwrap(),
            "終了"
        );
        stop_test_app(app, root);

        // 3. momoji.conf 書き込み不能時でも accept_current_recovery は適用できる
        let rec_root = TestSandbox::new("aux_failure_recovery");
        let drafts_dir = rec_root.root().join("drafts");
        fs::create_dir_all(&drafts_dir).unwrap();
        fs::write(drafts_dir.join("current.txt"), "現原稿").unwrap();
        fs::write(drafts_dir.join("note.txt"), "旧正式").unwrap();
        fs::write(drafts_dir.join("note.txt.tmp"), "復旧版").unwrap();
        fs::create_dir(rec_root.root().join("momoji.conf")).unwrap();
        let user_store = UserDictionaryStore::open(&rec_root.root().join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let mut rec_app = WriterApp::new(
            AppConfig {
                last_draft_id: Some("current.txt".to_string()),
                ..AppConfig::default()
            },
            rec_root.root().join("momoji.conf"),
            ime,
            DraftRepository::open(&drafts_dir),
            SwashFontEngine::empty(),
            BluetoothService::spawn(Box::new(TestBluetoothBackend)),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );
        rec_app.doc_buffer.insert("追記");
        rec_app.mark_doc_dirty();
        rec_app.update_config(|config| config.font_size_px += 2);
        assert!(rec_app.has_pending_recovery());
        assert!(rec_app.accept_current_recovery());
        assert!(!rec_app.has_pending_recovery());
        assert_eq!(rec_app.current_draft_id, "note.txt");
        assert_eq!(rec_app.doc_buffer.text(), "復旧版");
        assert_eq!(
            fs::read_to_string(drafts_dir.join("current.txt")).unwrap(),
            "現原稿追記"
        );
        assert!(rec_app.save_error_notice.is_none());
        let rec_notice = rec_app
            .status_notice
            .as_ref()
            .map(|(s, _)| s.as_str())
            .unwrap();
        assert!(rec_notice.starts_with("復旧しました:"));
        assert!(rec_notice.contains("設定の保存失敗"));
        stop_test_app(rec_app, rec_root);
    }

    #[test]
    fn manuscript_persistence_failure_blocks_draft_switch_new_draft_recovery_and_exit() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("manuscript_failure_blocks");
        let mut hw = KoboHardware::detect();
        let original_id = app.current_draft_id.clone();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();

        app.doc_buffer.insert("unsaved work");
        app.mark_doc_dirty();
        fs::create_dir(
            root.root()
                .join("drafts")
                .join(format!("{}.tmp.save", original_id)),
        )
        .unwrap();

        app.menu_open = true;
        let refresh = app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert!(!app.menu_open);
        assert_eq!(app.current_draft_id, original_id);
        assert_eq!(app.doc_buffer.text(), "unsaved work");
        assert!(app.doc_dirty);
        assert!(app
            .save_error_notice
            .as_deref()
            .is_some_and(|s| s.contains("保存失敗(未保存)")));
        assert!(app
            .status_notice
            .as_ref()
            .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));

        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert!(!app.menu_open);
        assert_eq!(app.current_draft_id, original_id);
        assert_eq!(app.doc_buffer.text(), "unsaved work");
        assert!(app.doc_dirty);
        assert!(app
            .status_notice
            .as_ref()
            .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));

        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert!(!app.exit_requested);
        assert!(app.exit_save_failure_confirmed);
        assert_eq!(
            app.status_notice.as_ref().map(|(s, _)| s.as_str()),
            Some("保存失敗！再度終了すると未保存のまま終了します")
        );

        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
        assert_eq!(refresh, RefreshMode::None);
        assert!(app.exit_requested);
        assert_eq!(app.exit_reason, Some(ExitReason::ReturnToKobo));
        stop_test_app(app, root);

        // accept_current_recovery も現在原稿の保存に失敗した場合はブロックする
        let rec_root = TestSandbox::new("manuscript_failure_recovery");
        let drafts_dir = rec_root.root().join("drafts");
        fs::create_dir_all(&drafts_dir).unwrap();
        fs::write(drafts_dir.join("current.txt"), "元原稿").unwrap();
        fs::write(drafts_dir.join("other.txt"), "別原稿").unwrap();
        fs::write(drafts_dir.join("other.txt.tmp"), "復旧候補").unwrap();
        let user_store = UserDictionaryStore::open(&rec_root.root().join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let mut rec_app = WriterApp::new(
            AppConfig {
                last_draft_id: Some("current.txt".to_string()),
                ..AppConfig::default()
            },
            rec_root.root().join("momoji.conf"),
            ime,
            DraftRepository::open(&drafts_dir),
            SwashFontEngine::empty(),
            BluetoothService::spawn(Box::new(TestBluetoothBackend)),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );
        assert!(rec_app.has_pending_recovery());
        rec_app.doc_buffer.insert("未保存編集");
        rec_app.mark_doc_dirty();
        fs::create_dir(drafts_dir.join("current.txt.tmp.save")).unwrap();

        assert!(!rec_app.accept_current_recovery());
        assert!(rec_app.has_pending_recovery());
        assert_eq!(rec_app.current_draft_id, "current.txt");
        assert_eq!(rec_app.doc_buffer.text(), "元原稿未保存編集");
        assert!(rec_app.doc_dirty);
        assert!(rec_app
            .status_notice
            .as_ref()
            .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));
        stop_test_app(rec_app, rec_root);
    }

    #[test]
    fn defer_current_recovery_protects_deferred_tmp_when_editing_and_saving_same_draft() {
        let root = TestSandbox::new("defer_recovery_protects_tmp");
        let drafts_dir = root.root().join("drafts");
        fs::create_dir_all(&drafts_dir).unwrap();
        fs::write(drafts_dir.join("note.txt"), "正式版").unwrap();
        fs::write(drafts_dir.join("note.txt.tmp"), "保留された暫定版").unwrap();

        let user_store = UserDictionaryStore::open(&root.root().join("dict"));
        let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
            Box::new(EmptyKkcDictionary),
            user_store,
        ));
        let mut app = WriterApp::new(
            AppConfig {
                last_draft_id: Some("note.txt".to_string()),
                ..AppConfig::default()
            },
            root.root().join("momoji.conf"),
            ime,
            DraftRepository::open(&drafts_dir),
            SwashFontEngine::empty(),
            BluetoothService::spawn(Box::new(TestBluetoothBackend)),
            DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
            600,
            800,
        );

        assert!(app.has_pending_recovery());
        assert_eq!(app.current_draft_id, "note.txt");

        app.defer_current_recovery();
        assert!(!app.has_pending_recovery());

        app.doc_buffer.insert("追記");
        app.mark_doc_dirty();
        let res1 = app.flush_and_save_draft_result(false);
        assert!(res1.manuscript_saved());
        assert_eq!(
            fs::read_to_string(drafts_dir.join("note.txt")).unwrap(),
            "正式版追記"
        );
        assert_eq!(
            fs::read_to_string(drafts_dir.join("note.txt.tmp")).unwrap(),
            "保留された暫定版"
        );

        app.doc_buffer.insert("さらに追記");
        app.mark_doc_dirty();
        let res2 = app.flush_and_save_draft_result(false);
        assert!(res2.manuscript_saved());
        assert_eq!(
            fs::read_to_string(drafts_dir.join("note.txt")).unwrap(),
            "正式版追記さらに追記"
        );
        assert_eq!(
            fs::read_to_string(drafts_dir.join("note.txt.tmp")).unwrap(),
            "保留された暫定版"
        );

        let reopened = DraftRepository::open(&drafts_dir);
        let candidates = reopened.scan_recovery_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].draft_id, "note.txt");
        assert_eq!(candidates[0].kind, RecoveryKind::TempFile);

        stop_test_app(app, root);
    }
}
