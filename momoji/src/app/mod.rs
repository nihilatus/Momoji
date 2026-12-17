mod diff_mode;
mod display;
mod keyboard;
mod menu;
mod outline;
mod persistence;
mod recovery;
mod timers;
mod workspace;

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use display::DisplayState;
use menu::MenuOverlayState;
use persistence::PersistenceState;

pub use persistence::{FlushResult, PersistenceOutcome};

use crate::bluetooth::BluetoothService;
use crate::config::AppConfig;
use crate::hardware::DeviceState;
use crate::ime::JapaneseImeController;
use crate::render::SwashFontEngine;
use crate::ui::CandidateBarLayout;
use crate::writer::{
    DraftRepository, ParagraphTree, RecoveryCandidate, RecoveryKind, WalReconcileEvent,
    WriterDocumentBuffer,
};

pub use workspace::{
    DiffCache, DocumentId, DocumentState, OutlineCache, PaneDrawStamp, PaneId, PaneState,
    SplitDiffState, Workspace, WorkspaceMode,
};

/// Short status-bar notice shown when an edit is blocked on a read-only
/// document (Phase 4A).
pub(super) const READ_ONLY_NOTICE: &str = "読み取り専用のため編集できません";

pub(super) const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const DISPLAY_RETRY_BACKOFFS_MS: &[u64] = &[100, 250, 500];
const NOTICE_DURATION: Duration = Duration::from_secs(3);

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

pub struct WriterApp {
    pub config: AppConfig,
    pub ime: JapaneseImeController,
    pub drafts: DraftRepository,
    pub fonts: SwashFontEngine,
    pub bt: BluetoothService,
    pub clipboard: String,
    pub active_keyboard_name: Option<String>,
    pub device_state: DeviceState,
    pub exit_requested: bool,
    pub exit_reason: Option<ExitReason>,
    pub(super) last_candidate_bar: Option<CandidateBarLayout>,
    pub(super) status_notice: Option<(String, Instant)>,
    pub(super) pending_recoveries: Vec<RecoveryCandidate>,
    pub(super) sim_time_offset: Duration,
    /// Optional frozen real-time base for `now()` (test mode only, via
    /// `freeze_sim_clock`): when set, `now()` is `base + offset` and
    /// advances only through `advance_virtual_time`, so virtual-time
    /// boundary checks (e.g. the 100 ms display-retry backoff against
    /// a 99 ms advance) are deterministic under machine load.
    pub(super) sim_frozen_base: Option<Instant>,
    display: DisplayState,
    persistence: PersistenceState,
    workspace: Workspace,
    menu: MenuOverlayState,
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
        let wal_events = drafts.take_wal_reconcile_events();
        for event in &wal_events {
            eprintln!("[wal] {:?}", event);
        }
        let wal_notice = recovery::wal_reconcile_notice(&wal_events);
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

        let (initial_id, initial_tree, initial_dirty, initial_save_err) =
            match drafts.load_or_create_initial_tree(config.last_draft_id.as_deref()) {
                Ok(rec) => (rec.summary.id, rec.tree, false, None),
                Err(err) => {
                    eprintln!("[app] Failed to load or create initial draft: {}", err);
                    let now_secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (
                        format!("draft_{}_01.txt", now_secs),
                        ParagraphTree::from_str(""),
                        true,
                        Some(format!("原稿作成失敗(未保存): {}", err)),
                    )
                }
            };

        let mut doc_buffer = WriterDocumentBuffer::from_tree(initial_tree);
        let (lw, lh) = config.orientation.logical_size(native_w, native_h);
        doc_buffer.mark_save_point();
        let last_saved_config = config.clone();
        let initial_dirty_since = initial_dirty.then(Instant::now);
        let document = DocumentState::new(
            1,
            initial_id,
            doc_buffer,
            initial_dirty,
            false,
            initial_save_err,
            initial_dirty_since,
        );
        let primary_pane = PaneState::new(1, &document.buffer);
        let secondary_pane = PaneState::new(1, &document.buffer);
        let documents = vec![document];

        Self {
            config,
            ime,
            drafts,
            fonts,
            bt,
            clipboard: String::new(),
            active_keyboard_name: None,
            device_state,
            exit_requested: false,
            exit_reason: None,
            last_candidate_bar: None,
            status_notice: wal_notice.map(|msg| (msg, Instant::now() + NOTICE_DURATION)),
            pending_recoveries,
            sim_time_offset: Duration::ZERO,
            sim_frozen_base: None,
            display: DisplayState::new(lw, lh, native_w, native_h),
            persistence: PersistenceState::new(config_path, last_saved_config),
            workspace: Workspace::new(documents, [primary_pane, secondary_pane]),
            menu: MenuOverlayState::new(),
        }
    }

    // ---- Phase 4A workspace accessors (active pane/document views) ----

    /// Flags a document read-only (or clears the flag). Turning read-only
    /// on discards any IME composition and phantom gap in the active pane
    /// when the document is the active one.
    pub fn set_document_read_only(&mut self, document_id: DocumentId, read_only: bool) {
        if read_only && document_id == self.active_document_id() {
            let _ = self.ime.flush_and_commit_all();
            self.last_candidate_bar = None;
            self.clear_phantom_gap();
        }
        if let Some(doc) = self.document_mut(document_id) {
            doc.read_only = read_only;
        }
    }

    pub fn set_active_document_read_only(&mut self, read_only: bool) {
        let id = self.active_document_id();
        self.set_document_read_only(id, read_only);
    }

    pub fn has_active_pairing_prompt(&self) -> bool {
        self.bt.active_pairing_prompt().is_some()
    }

    pub fn clear_transient_notice(&mut self) {
        self.status_notice = None;
    }

    pub fn request_exit(&mut self, reason: ExitReason) {
        self.exit_requested = true;
        self.exit_reason = Some(reason);
    }

    pub fn mark_doc_dirty(&mut self) {
        let id = self.active_document_id();
        self.set_document_dirty(id, true);
    }

    pub(super) fn update_config(&mut self, update: impl FnOnce(&mut AppConfig)) {
        let before = self.config.clone();
        update(&mut self.config);
        if self.config != before {
            self.display.bump_config_epoch();
        }
        if self.config != self.persistence.last_saved_config {
            self.mark_config_dirty();
        } else {
            self.persistence.config_dirty = false;
            self.persistence.config_dirty_since = None;
            self.clear_dirty_since_if_clean();
        }
    }

    pub(super) fn now(&self) -> Instant {
        match self.sim_frozen_base {
            Some(base) => base + self.sim_time_offset,
            None => Instant::now() + self.sim_time_offset,
        }
    }

    /// Freezes the real-time base of `now()` at the current instant
    /// (test mode only; production never calls this). Afterwards
    /// `now()` advances exclusively through `advance_virtual_time`,
    /// making virtual-time boundary checks deterministic regardless
    /// of how much real time passes between test steps. Call once,
    /// right after construction.
    pub fn freeze_sim_clock(&mut self) {
        self.sim_frozen_base = Some(Instant::now());
    }

    pub fn advance_virtual_time(&mut self, delta: Duration) {
        self.sync_learning_dirty();
        self.sim_time_offset += delta;
    }

    pub fn has_phantom_gap(&self) -> bool {
        self.active_pane().phantom_gap.is_some()
    }

    pub fn last_candidate_bar(&self) -> Option<&CandidateBarLayout> {
        self.last_candidate_bar.as_ref()
    }

    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_ref().map(|(s, _)| s.as_str())
    }

    pub fn save_error_notice(&self) -> Option<&str> {
        if let Some(notice) = self.active_document().save_error_notice.as_deref() {
            return Some(notice);
        }
        // Fall back to any other open document's error so a failure in the
        // inactive pane stays visible in the shared status bar.
        self.workspace
            .documents
            .iter()
            .find_map(|doc| doc.save_error_notice.as_deref())
    }

    /// Clears the exit-save-failure latch only once no open document
    /// carries a save error any more (review P1-6).
    pub(super) fn clear_exit_save_failure_if_no_errors(&mut self) {
        if self
            .workspace
            .documents
            .iter()
            .all(|doc| doc.save_error_notice.is_none())
        {
            self.menu.exit_save_failure_confirmed = false;
        }
    }

    /// O(1) "current content == last persisted content" check (active doc).
    pub fn is_saved_state(&self) -> bool {
        self.active_document().is_saved_state()
    }

    /// Records the active document's current state as its save point.
    pub fn sync_last_saved_state(&mut self) {
        self.active_document_mut().sync_last_saved_state();
    }

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), self.now() + NOTICE_DURATION));
    }
}

impl Drop for WriterApp {
    fn drop(&mut self) {
        self.drain_in_flight_save();
        self.persistence.shutdown_worker();
    }
}

#[cfg(test)]
mod tests;
